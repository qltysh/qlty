use crate::format::SarifFormatter;
use crate::git_hook;
use crate::ui::ApplyMode;
use crate::ui::ErrorsFormatter;
use crate::ui::Steps;
use crate::ui::TextFormatter;
use crate::{Arguments, CommandError, CommandSuccess, Trigger};
use anyhow::bail;
use anyhow::Result;
use clap::Args;
use console::{style, Emoji};
use qlty_check::planner::Plan;
use qlty_check::ui::ProgressBar as _;
use qlty_check::{planner::Planner, CheckFilters, Executor, Processor, Progress, Report, Settings};
use qlty_config::Workspace;
use qlty_formats::{Formatter, JsonFormatter};
use qlty_types::analysis::v1::ExecutionVerb;
use qlty_types::analysis::v1::Level;
use std::path::PathBuf;
use tracing::debug;
use tracing::info;
use tracing::warn;

static LOOKING_GLASS: Emoji<'_, '_> = Emoji("🔍  ", "");
static THINKING: Emoji<'_, '_> = Emoji("🤔  ", "");
static FORMATTING: Emoji<'_, '_> = Emoji("📝  ", "");

/// Represents stdin input for Git hook upstream computation.
///
/// This is separate from `--trigger=pre-push` which can be used manually without stdin.
/// `--upstream-from-pre-push` specifically means "read upstream from Git hook stdin".
enum GitHookStdin {
    /// Not reading upstream from Git hook stdin
    None,
    /// Git hook stdin content (already validated as non-empty)
    Content(String),
}

#[derive(Args, Clone, Debug)]
pub struct Check {
    /// Check all files, not just changed
    #[arg(short, long, conflicts_with = "upstream")]
    pub all: bool,

    /// Apply all auto-fix suggestions
    #[arg(long, conflicts_with = "no_fix")]
    pub fix: bool,

    /// Do not apply auto-fix suggestions
    #[arg(long, conflicts_with = "fix")]
    pub no_fix: bool,

    /// Generate AI fixes (requires Qlty Cloud authentication)
    #[arg(long)]
    pub ai: bool,

    /// Allow fixes for rules that may produce incorrect results and require careful human review
    #[arg(long)]
    pub r#unsafe: bool,

    /// Disable formatter checks
    #[arg(long)]
    pub no_formatters: bool,

    /// Disable progress bar
    #[arg(long)]
    pub no_progress: bool,

    /// Exit successfully regardless of what issues are found
    #[arg(long, conflicts_with = "fail_level")]
    pub no_fail: bool,

    /// Exit successfully regardless of linter errors
    #[arg(long)]
    pub no_error: bool,

    /// Sample results from a number of files for each linter
    #[arg(long, conflicts_with = "all")]
    pub sample: Option<usize>,

    /// Minimum level of issues to show
    #[arg(long, value_enum, default_value = "note")]
    pub level: Level,

    /// Maximum number of concurrent jobs
    #[arg(short, long)]
    pub jobs: Option<u32>,

    /// Only run these plugins, or only report these rules (comma-separated)
    ///
    /// Each entry is a plugin name (`eslint`) or a plugin and rule joined by a
    /// colon (`eslint:no-unused-vars`). A plugin name runs only that plugin. A
    /// rule runs its plugin but reports only issues for that rule.
    ///
    /// Examples:
    ///   --filter eslint                       Run only eslint
    ///   --filter eslint,rubocop               Run only eslint and rubocop
    ///   --filter eslint:no-unused-vars        Report only eslint's no-unused-vars issues
    ///   --filter eslint,rubocop:Style/StringLiterals
    ///                                         Report all eslint issues and only
    ///                                         rubocop's Style/StringLiterals issues
    ///
    /// Use with --skip to remove plugins or rules from what --filter selects.
    #[arg(long, verbatim_doc_comment)]
    filter: Option<String>,

    /// Don't run these plugins, or don't report these rules (comma-separated)
    ///
    /// Each entry is a plugin name (`rubocop`) or a plugin and rule joined by a
    /// colon (`rubocop:Style/StringLiterals`). A plugin name stops that plugin
    /// from running. A rule still runs its plugin but drops issues for that rule.
    ///
    /// Examples:
    ///   --skip rubocop                        Run every plugin except rubocop
    ///   --skip rubocop,shellcheck             Run every plugin except rubocop and shellcheck
    ///   --skip rubocop:Style/StringLiterals   Run every plugin; drop that one rubocop rule
    ///
    /// With --filter, --filter picks what runs first and --skip removes from it.
    /// When both match, --skip wins:
    ///   --filter eslint,rubocop --skip rubocop
    ///                                         Run only eslint
    ///   --filter eslint --skip eslint:no-console
    ///                                         Run only eslint; drop its no-console issues
    ///
    /// Every plugin named must be enabled, and skipping every plugin is an error.
    #[arg(long, verbatim_doc_comment)]
    skip: Option<String>,

    /// Run as this trigger, so only plugins whose `triggers` include it run
    ///
    /// Each plugin's `triggers` list in qlty.toml names the triggers it runs
    /// on. A plugin with no `triggers` list runs on every trigger. Qlty's git
    /// hooks pass `pre-commit` to `qlty fmt` and `pre-push` to `qlty check`.
    ///
    /// Examples:
    ///   --trigger pre-push                    Run only plugins that run on pre-push
    #[arg(value_enum, long, verbatim_doc_comment, default_value = "manual")]
    trigger: Trigger,

    /// Print verbose output
    #[arg(short, long, action = clap::ArgAction::Count)]
    pub verbose: u8,

    /// Print a summary of issues
    #[arg(long)]
    pub summary: bool,

    /// Upstream base ref to compare against
    #[arg(long)]
    pub upstream: Option<String>,

    /// Disable caching issues
    #[arg(long)]
    pub no_cache: bool,

    /// Print errors to stderr
    #[arg(long)]
    pub print_errors: bool,

    /// Minimum level of issues to fail on
    #[arg(long, value_enum, default_value = "fmt")]
    fail_level: Level,

    /// JSON output
    #[arg(long, hide = true, conflicts_with = "sarif")]
    json: bool,

    /// SARIF output
    #[arg(long, conflicts_with = "json")]
    sarif: bool,

    /// Allow individual plugins to be skipped if they fail or crash
    #[arg(hide = true, long, conflicts_with = "fail_level")]
    skip_errored_plugins: bool,

    #[arg(long, hide = true)]
    upstream_from_pre_push: bool,

    /// Files to analyze
    pub paths: Vec<PathBuf>,

    /// Install tools only, do not run checks
    #[arg(long)]
    install_only: bool,

    /// Skip fetching sources before running checks
    #[arg(long)]
    skip_source_fetch: bool,
}

impl Check {
    pub fn execute(&self, _args: &Arguments) -> Result<CommandSuccess, CommandError> {
        self.validate_options()?;

        let workspace = Workspace::require_initialized()?;
        workspace.prepare_sources(self.skip_source_fetch)?;

        let progress = Progress::new(!self.no_progress, 1);
        let task = progress.task("Pruning", "old cache files...");
        workspace.library()?.auto_prune();
        task.clear();
        progress.clear();

        let git_hook_stdin = if self.upstream_from_pre_push {
            match git_hook::read_pre_push_stdin()? {
                Some(content) => GitHookStdin::Content(content),
                None => {
                    info!("No commits to push, skipping checks");
                    return CommandSuccess::ok();
                }
            }
        } else {
            GitHookStdin::None
        };

        let settings = self.build_settings(&workspace, git_hook_stdin)?;

        let mut counter = 0;
        let mut dirty = true;

        while dirty {
            if counter > 0 {
                eprintln!("{}", style("Changes applied. Re-checking...").bold());
                eprintln!();
            }

            counter += 1;

            let num_steps = if settings.fix { 3 } else { 1 };
            let mut steps = Steps::new(self.no_progress, num_steps);

            if self.verbose >= 1 {
                steps.start(THINKING, "Planning... ");
            }

            let plan = Planner::new(ExecutionVerb::Check, &settings)?.compute()?;

            if self.verbose >= 1 {
                steps.start(LOOKING_GLASS, format!("Analyzing{}...", plan.description()));
                eprintln!();
            }

            if self.trigger == Trigger::PreCommit || self.trigger == Trigger::PrePush {
                git_hook::exit_on_enter();
            }

            let executor = Executor::new(&plan);
            let results = executor.install_and_invoke()?;

            let mut processor = Processor::new(&plan, results);
            let report = processor.compute()?;

            if !report.fixed.is_empty() {
                if self.verbose >= 1 {
                    steps.start(FORMATTING, "Formatting...");
                }

                self.format_after_fix(&settings, &report)?;
            }

            dirty = self.write_stdout(&report, &plan, &settings)?;
            self.write_stderr(&report)?;

            if !dirty {
                if !self.no_error && !self.skip_errored_plugins && report.has_errors() {
                    return Err(CommandError::Lint);
                } else {
                    return Ok(CommandSuccess {
                        trigger: Some(self.trigger),
                        unformatted_count: if self.no_formatters {
                            None
                        } else {
                            Some(report.unformatted_count())
                        },
                        issues_count: Some(report.counts.total_issues),
                        security_issues_count: Some(report.counts.total_security_issues),
                        fixed_count: report.fixed.len(),
                        fixable_count: report.fixable.len(),
                        fail: report.is_failure(),
                    });
                }
            }
        }

        CommandSuccess::ok()
    }

    fn format_after_fix(&self, settings: &Settings, report: &Report) -> Result<Report> {
        debug!("Format after fix: {:?}", report.fixed);
        let mut settings = settings.clone();
        settings.check_filters.filters = vec![];
        settings.paths = report
            .fixed
            .iter()
            .map(|f| settings.root.join(f.location.path.clone()))
            .collect();
        let plan = Planner::new(ExecutionVerb::Fmt, &settings)?.compute()?;
        let executor = Executor::new(&plan);
        let results = executor.install_and_invoke()?;
        let mut processor = Processor::new(&plan, results);
        processor.compute()
    }

    fn validate_options(&self) -> Result<(), CommandError> {
        if self.all && !self.paths.is_empty() {
            let message = format!(
                "the argument '{}' cannot be used with specified {}",
                style("--all").yellow(),
                style("[PATHS]").yellow()
            );

            return Err(CommandError::InvalidOptions { message });
        }

        if self.sample.is_some() && !self.paths.is_empty() {
            let message = format!(
                "the argument '{}' cannot be used with specified {}",
                style("--sample").yellow(),
                style("[PATHS]").yellow()
            );

            return Err(CommandError::InvalidOptions { message });
        }

        if self.upstream.is_some() && !self.paths.is_empty() {
            let message = format!(
                "the argument '{}' cannot be used with specified {}",
                style("--upstream").yellow(),
                style("[PATHS]").yellow()
            );

            return Err(CommandError::InvalidOptions { message });
        }

        for path in &self.paths {
            if !path.exists() {
                let message = format!("path '{}' does not exist", path.display());
                return Err(CommandError::InvalidOptions { message });
            }
        }

        Ok(())
    }

    fn build_settings(
        &self,
        workspace: &Workspace,
        git_hook_stdin: GitHookStdin,
    ) -> Result<Settings> {
        let mut settings = Settings::default();
        settings.root = Workspace::assert_within_git_directory()?;
        settings.verbose = self.verbose as usize;
        settings.sample = self.sample;
        settings.all = self.all;
        settings.fix = self.fix;
        settings.ai = self.ai;
        settings.r#unsafe = self.r#unsafe;
        settings.jobs = self.jobs;
        settings.progress = !self.no_progress;
        settings.formatters = !self.no_formatters;
        settings.check_filters =
            CheckFilters::from_optional_lists(self.filter.clone(), self.skip.clone());
        settings.upstream = self.compute_upstream(workspace, git_hook_stdin)?;
        settings.level = self.level;
        settings.fail_level = if self.no_fail {
            None
        } else {
            Some(self.fail_level)
        };
        settings.cache = !self.no_cache;
        settings.paths = self.paths.clone();
        settings.trigger = self.trigger.into();
        settings.skip_errored_plugins = self.skip_errored_plugins;

        // Get auth token if AI is enabled
        if settings.ai {
            settings.auth_token = match crate::auth::load_or_retrieve_auth_token() {
                Ok(token) => Some(token),
                Err(err) => {
                    warn!("Failed to get auth token: {}", err);
                    eprintln!("Running without AI fixes: {:#}", err);
                    None
                }
            };
        }
        settings.install_only = self.install_only;

        Ok(settings)
    }

    fn compute_upstream(
        &self,
        workspace: &Workspace,
        git_hook_stdin: GitHookStdin,
    ) -> Result<Option<String>> {
        match git_hook_stdin {
            GitHookStdin::None => Ok(self.upstream.clone()),
            GitHookStdin::Content(buffer) => {
                // https://git-scm.com/docs/githooks#_pre_push
                //
                // <local-ref> SP <local-object-name> SP <remote-ref> SP <remote-object-name> LF
                let parts: Vec<&str> = buffer.split_whitespace().collect();
                let remote_commit_id = parts.get(3).unwrap_or(&"");

                if remote_commit_id.is_empty() {
                    bail!("Missing remote commit ID from Git pre-push input")
                }

                // When pushing a new branch, the remote object name is 40 zeros.
                // In this case, revert to the upstream branch.
                if remote_commit_id.chars().all(|c| c == '0') {
                    Ok(self.upstream.clone())
                } else {
                    // Check if the remote commit ID exists in the repository
                    let remote_commit_present_locally =
                        workspace.repo()?.revparse_single(remote_commit_id).is_ok();

                    // If the remote commit ID is not present locally, revert to the upstream branch.
                    if remote_commit_present_locally {
                        Ok(Some(remote_commit_id.to_string()))
                    } else {
                        warn!(
                            "Remote commit ID {} is not present locally, reverting to upstream branch",
                            remote_commit_id
                        );
                        Ok(self.upstream.clone())
                    }
                }
            }
        }
    }

    fn write_stdout(&self, report: &Report, plan: &Plan, settings: &Settings) -> Result<bool> {
        if self.json {
            let formatter = JsonFormatter::new(report.issues.clone());
            formatter.write_to(&mut std::io::stdout())?;
            Ok(false)
        } else if self.sarif {
            let formatter = SarifFormatter::boxed(
                report.messages.clone(),
                report.issues.clone(),
                !report.has_errors(),
            );
            formatter.write_to(&mut std::io::stdout())?;
            Ok(false)
        } else {
            let apply_mode = if self.fix {
                ApplyMode::All
            } else if self.no_fix {
                ApplyMode::None
            } else {
                ApplyMode::Ask
            };

            let mut formatter =
                TextFormatter::new(report, &plan.workspace, settings, self.summary, apply_mode);

            formatter.write_to(&mut std::io::stdout())
        }
    }

    fn write_stderr(&self, report: &Report) -> Result<()> {
        if self.print_errors {
            let formatter = ErrorsFormatter::new(report);
            formatter.write_to(&mut std::io::stderr())?;
        }

        Ok(())
    }
}
