mod driver;
mod install_error;
mod invocation_result;
mod invocation_script;
mod plugin_results;
pub mod staging_area;

use self::staging_area::{load_config_file_from_qlty_dir, load_config_file_from_repository};
use crate::llm::Fixer;
use crate::planner::config_files::{config_globset, exported_config_destination};
use crate::planner::source_extractor::SourceExtractor;
use crate::Tool;
use crate::{
    cache::IssueCache,
    planner::InvocationPlan,
    ui::{Progress, ProgressBar},
};
use crate::{cache::IssuesCacheHit, planner::Plan, results::FormattedFile, Results};
use anyhow::{bail, Context, Result};
pub use driver::Driver;
use ignore::{DirEntry, WalkBuilder, WalkState};
use install_error::install_error_message;
pub use invocation_result::{InvocationResult, InvocationStatus};
use invocation_script::compute_prepare_script;
pub use invocation_script::{compute_invocation_script, plan_target_list};
use itertools::Itertools;
pub use plugin_results::PluginResult;
use plugin_results::PluginResults;
use qlty_analysis::utils::fs::path_to_string;
use qlty_config::config::DriverType;
use qlty_config::issue_transformer::IssueTransformer;
use qlty_types::analysis::v1::{Issue, Message, MessageLevel};
use rand::seq::SliceRandom;
use rand::thread_rng;
use rayon::prelude::*;
use staging_area::load_config_file_from_source;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Instant,
};
use tracing::{debug, error, info, warn};

const MAX_ISSUES: usize = 50_000;
const MAX_ISSUES_PER_FILE: usize = 500;

#[derive(Default)]
struct ConfigFileCleanup(Vec<String>);

impl Drop for ConfigFileCleanup {
    fn drop(&mut self) {
        for path in &self.0 {
            std::fs::remove_file(path).ok();
        }
    }
}

#[derive(Debug, Clone)]
pub struct Executor {
    plan: Plan,
    progress: Progress,
    total_issues: Arc<AtomicUsize>,
    plugin_results: Arc<Mutex<PluginResults>>,
}

impl Executor {
    pub fn new(plan: &Plan) -> Self {
        let progress = Progress::new(plan.progress_enabled, plan.progress_increments());
        Self {
            plan: plan.clone(),
            progress,
            total_issues: Arc::new(AtomicUsize::new(0)),
            plugin_results: Arc::new(Mutex::new(PluginResults::new(plan))),
        }
    }

    /// What each plugin did, including in a run that ended in an error.
    pub fn plugin_results(&self) -> Vec<PluginResult> {
        self.lock_plugin_results().to_vec()
    }

    fn lock_plugin_results(&self) -> MutexGuard<'_, PluginResults> {
        self.plugin_results
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn install_and_invoke(&self) -> Result<Results> {
        let install_messages = self.install()?;
        if self.plan.install_only {
            return Ok(Results::new(install_messages, vec![], vec![], vec![]));
        }

        let mut result = self.invoke()?;

        result.messages.extend(install_messages);

        Ok(result)
    }

    fn install(&self) -> Result<Vec<Message>> {
        let mut install_messages = vec![];
        let installation_results =
            Self::install_tools(self.plan.tools(), self.plan.jobs, self.progress.clone());

        for (label, result) in &installation_results {
            if result.is_err() {
                self.lock_plugin_results()
                    .add_failed_install(label, &self.plan.invocations);
            }
        }

        for installation_result in installation_results {
            let (name, result) = installation_result;
            if self.plan.skip_errored_plugins {
                if let Err(err) = result {
                    error!("Error installing tool {}: {:?}", name, err);
                    install_messages.push(install_error_message(&name, &err));
                }
            } else {
                result?;
            }
        }

        Ok(install_messages)
    }

    pub fn install_tools(
        tools: Vec<(String, Box<dyn Tool>)>,
        jobs: usize,
        progress: Progress,
    ) -> Vec<(String, Result<()>)> {
        let timer = Instant::now();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(jobs)
            .build()
            .unwrap();
        let tasks_count = tools.len();

        let mut install_results = vec![];

        pool.install(|| {
            install_results = tools
                .into_par_iter()
                .map(|(name, tool)| {
                    (
                        name.clone(),
                        Self::install_tool(name, tool, progress.clone()),
                    )
                })
                .collect::<Vec<_>>();
        });

        info!(
            "All {} install tasks ran in {:.2}s",
            tasks_count,
            timer.elapsed().as_secs_f32()
        );

        install_results
    }

    pub fn run_prepare_scripts(&self) -> Result<()> {
        let mut prepare_scripts: HashMap<(String, String, PathBuf), &InvocationPlan> =
            HashMap::new();

        self.plan
            .invocations
            .iter()
            .filter(|invocation| {
                if self.plan.skip_errored_plugins {
                    invocation.tool.is_installed()
                } else {
                    true
                }
            })
            .for_each(|invocation: &InvocationPlan| {
                if let Some(prepare_script) = &invocation.driver.prepare_script {
                    // Prepare once per driver, expanded script, and working directory.
                    prepare_scripts.insert(
                        (
                            invocation.invocation_label(),
                            compute_prepare_script(invocation, prepare_script),
                            invocation.invocation_directory.clone(),
                        ),
                        invocation,
                    );
                }
            });

        for ((label, script, _), invocation) in prepare_scripts {
            let task = self.progress.task(&label, "Running prepare script...");
            invocation
                .driver
                .run_prepare_script(invocation, &script, &task)
                .inspect_err(|_| {
                    self.lock_plugin_results()
                        .add_failed_setup(&invocation.plugin_name)
                })?;
            task.clear();
        }

        Ok(())
    }

    pub fn invoke(&self) -> Result<Results> {
        let timer = Instant::now();
        let mut invocations = vec![];
        self.plan.workspace.library()?.create()?;

        let mut transformers: Vec<Box<dyn IssueTransformer>> =
            vec![Box::new(self.plan.check_filters.clone())];

        transformers.push(Box::new(SourceExtractor {
            staging_area: self.plan.staging_area.clone(),
        }));

        let fixer = self
            .plan
            .ai_enabled
            .then(|| Fixer::new(&self.plan, self.progress.clone()));
        if let Some(fixer) = &fixer {
            transformers.push(Box::new(fixer.clone()));
        }

        if !self.plan.invocations.is_empty() {
            // Keep configs available for preparation and linting, and clean up on errors too.
            let mut config_cleanup = ConfigFileCleanup::default();
            self.stage_workspace_entries(&mut config_cleanup.0)?;
            self.run_prepare_scripts()?;
            invocations = self.run_invocations(&transformers)?;
        } else {
            info!("No invocations to run, skipping all runtimes.");
        }

        self.progress.clear();
        let mut issues = Self::build_issue_results(
            &self.plan.hits,
            &invocations,
            self.plan.skip_errored_plugins,
        )?;
        let formatted = Self::build_formatted(&invocations);

        let messages = invocations
            .iter()
            .flat_map(|invocation| invocation.messages.clone())
            .collect::<Vec<_>>();

        info!(
            "Executed {} invocations in {:.2}s",
            invocations.len(),
            timer.elapsed().as_secs_f32()
        );

        if issues.len() >= MAX_ISSUES {
            issues.truncate(MAX_ISSUES);
            issues.shrink_to_fit();
            bail!("{}", Self::format_max_issues_error(&issues));
        }

        let mut results = Results::new(messages, invocations, issues, formatted);
        results.ai_token_rejected = fixer.is_some_and(|fixer| fixer.token_rejected());
        Ok(results)
    }

    fn install_tool(name: String, tool: Box<dyn Tool>, progress: Progress) -> Result<()> {
        let task = progress.task(&name, "Installing...");
        tool.pre_setup(&task)?;
        tool.setup(&task)?;
        progress.increment(1);
        Ok(())
    }

    fn stage_workspace_entries(&self, loaded_config_files: &mut Vec<String>) -> Result<()> {
        let timer = Instant::now();
        let sub_timer = Instant::now();

        let results = self
            .plan
            .workspace_entry_paths()
            .par_iter()
            .map(|path| self.plan.staging_area.stage(path))
            .collect::<Vec<_>>();

        for result in results {
            result?;
        }

        debug!(
            "Staged {} workspace entries in {:.2}s",
            self.plan.workspace_entry_paths().len(),
            sub_timer.elapsed().as_secs_f32()
        );

        let sub_timer = Instant::now();
        let config_file_names = self
            .plan
            .invocations
            .iter()
            .flat_map(|invocation| &invocation.plugin.config_files)
            .map(path_to_string)
            .collect::<std::collections::HashSet<_>>() // Unique
            .into_iter()
            .collect::<Vec<_>>();

        let mut repository_config_files = vec![];
        let walk_builder = self.plan.workspace.walk_builder();

        let mut config_paths = self
            .plan
            .invocations
            .iter()
            .flat_map(|invocation| invocation.plugin.config_files.clone())
            .collect::<Vec<PathBuf>>();

        for invocation in self.plan.invocations.iter() {
            for affects_cache in &invocation.plugin.affects_cache {
                config_paths.push(PathBuf::from(affects_cache))
            }
        }

        let config_globset = config_globset(&config_paths)?;

        for entry in walk_collect_entries_parallel(&walk_builder) {
            let file_name = entry.file_name().to_str().unwrap();
            let path = entry.path().to_str().unwrap();

            if config_globset.is_match(file_name)
                && !path.contains(
                    self.plan
                        .workspace
                        .library()?
                        .configs_dir()
                        .to_str()
                        .unwrap(),
                )
            {
                repository_config_files.push(entry.path().to_owned());
            }
        }

        let mut exported_config_paths = vec![];
        for invocation in self.plan.invocations.iter().unique_by(|invocation| {
            (
                &invocation.plugin.config_files,
                &invocation.plugin.exported_config_paths,
            )
        }) {
            let plugin_config_globset =
                crate::planner::config_files::config_globset(&invocation.plugin.config_files)?;
            for exported_config_path in &invocation.plugin.exported_config_paths {
                exported_config_paths.push((
                    exported_config_path.clone(),
                    exported_config_destination(exported_config_path, &plugin_config_globset)?,
                ));
            }
        }
        let exported_config_paths = exported_config_paths.into_iter().unique().collect_vec();

        debug!(
            "Walker found {} config and affects cache files in {:.2}s",
            repository_config_files.len(),
            sub_timer.elapsed().as_secs_f32()
        );

        let sub_timer = Instant::now();

        // load exported config paths before anything else
        for (config_file, destination) in &exported_config_paths {
            if self.plan.workspace.root != self.plan.staging_area.destination_directory {
                // for formatters
                if let Some(path) = load_config_file_from_source(
                    config_file,
                    self.plan
                        .staging_area
                        .destination_directory
                        .join(destination),
                )? {
                    loaded_config_files.push(path);
                }
            }

            // for linters
            if let Some(path) = load_config_file_from_source(
                config_file,
                self.plan.workspace.root.join(destination),
            )? {
                loaded_config_files.push(path);
            }
        }

        self.check_and_copy_configs_into_tool_install(loaded_config_files)?;
        self.plan_plugins_fetch(loaded_config_files)?;

        for config_file in &repository_config_files {
            if let Err(err) = load_config_file_from_repository(
                config_file,
                &self.plan.workspace,
                &self.plan.staging_area.destination_directory,
            ) {
                error!("Failed to load config file from repository: {:?}", err);
            }
        }

        for config_file in &config_file_names {
            if self.plan.workspace.root != self.plan.staging_area.destination_directory {
                // for formatters
                if let Some(path) = load_config_file_from_qlty_dir(
                    config_file,
                    &self.plan.workspace,
                    &self.plan.staging_area.destination_directory,
                )? {
                    loaded_config_files.push(path);
                }
            }

            // for linters
            if let Some(path) = load_config_file_from_qlty_dir(
                config_file,
                &self.plan.workspace,
                &self.plan.workspace.root,
            )? {
                loaded_config_files.push(path);
            }
        }

        debug!(
            "Staged {} config files in {:.2}s",
            repository_config_files.len(),
            sub_timer.elapsed().as_secs_f32()
        );

        info!(
            "Staged {} workspace entries and {} config files in {:.2}s",
            self.plan.workspace_entry_paths().len(),
            repository_config_files.len(),
            timer.elapsed().as_secs_f32()
        );

        Ok(())
    }

    fn plan_plugins_fetch(&self, loaded_config_files: &mut Vec<String>) -> Result<()> {
        let mut plugin_fetches = HashMap::new();

        for invocation in self.plan.invocations.iter() {
            if !invocation.plugin.fetch.is_empty() {
                plugin_fetches.insert(&invocation.plugin_name, &invocation.plugin.fetch);
            }
        }

        let directories = [
            self.plan.workspace.root.clone(),
            self.plan.staging_area.destination_directory.clone(),
        ];

        for (plugin_name, fetches) in plugin_fetches {
            for fetch in fetches {
                fetch
                    .download_file_to(&directories)
                    .inspect_err(|_| self.lock_plugin_results().add_failed_setup(plugin_name))
                    .with_context(|| format!("Failed to fetch file for plugin: {plugin_name}"))?;

                loaded_config_files.push(fetch.path.clone());
            }
        }

        Ok(())
    }

    fn check_and_copy_configs_into_tool_install(
        &self,
        loaded_config_files: &mut Vec<String>,
    ) -> Result<()> {
        for invocation in self.plan.invocations.iter() {
            if invocation.driver.copy_configs_into_tool_install {
                for config_file in &invocation.plugin_configs {
                    if let Some(config_file) = Self::copy_configs_into_tool_install(
                        &config_file.path,
                        &PathBuf::from(invocation.tool.directory()),
                    )? {
                        loaded_config_files.push(path_to_string(config_file));
                    }
                }
            }
        }

        Ok(())
    }

    fn copy_configs_into_tool_install(
        file_path: &PathBuf,
        tool_dir: &Path,
    ) -> Result<Option<PathBuf>> {
        // in case tool directory does not exist
        // happens for tools without downloads
        if !tool_dir.exists() {
            std::fs::create_dir_all(tool_dir).with_context(|| {
                format!("Failed to create tool directory {}", tool_dir.display())
            })?;
        }

        // This file_path comes from Walkbuilder, so it should be valid/safe to unwrap
        let file_name = file_path.file_name().unwrap().to_str().unwrap();
        let target = tool_dir.join(file_name);
        let result = std::fs::copy(file_path, &target);

        debug!("Copying {} to {}", file_path.display(), target.display());
        result.with_context(|| {
            format!(
                "Failed to copy config file {} to {}",
                file_path.display(),
                target.display()
            )
        })?;

        Ok(Some(target))
    }

    fn run_invocation_pools(
        &self,
        invocations: Vec<&InvocationPlan>,
        transformers: &[Box<dyn IssueTransformer>],
    ) -> Vec<PlanResult> {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(self.plan.jobs)
            .build()
            .unwrap();

        pool.install(|| {
            invocations
                .into_par_iter()
                .filter_map(|plan| {
                    if self.total_issues.load(Ordering::SeqCst) > MAX_ISSUES {
                        return None;
                    }

                    if self.plan.skip_errored_plugins && !plan.tool.is_installed() {
                        warn!(
                            "Skipping invocation for {} because --skip-errored-plugins is set and the tool is not installed",
                            plan.invocation_label()
                        );

                        return None;
                    }

                    let plan_result = run_invocation_with_error_capture(
                        plan.clone(),
                        self.plan.issue_cache.clone(),
                        self.progress.clone(),
                        transformers,
                    );

                    if let Ok(invocation_result) = &plan_result.result {
                        self.total_issues.fetch_add(
                            invocation_result.invocation.issues_count as usize,
                            Ordering::SeqCst,
                        );
                    }

                    Some(plan_result)
                })
                .collect::<Vec<_>>()
        })
    }

    fn run_invocations(
        &self,
        transformers: &[Box<dyn IssueTransformer>],
    ) -> Result<Vec<InvocationResult>> {
        self.progress.set_prefix("Checking");

        if self.plan.invocations.is_empty() {
            return Ok(vec![]);
        }

        let (mut linters, mut formatters): (Vec<_>, Vec<_>) = self
            .plan
            .invocations
            .iter()
            .partition(|invocation| invocation.driver.driver_type == DriverType::Linter);

        linters.shuffle(&mut thread_rng());
        formatters.shuffle(&mut thread_rng());

        let timer = Instant::now();
        info!("Running {} invocations...", linters.len());

        let mut plan_results = self.run_invocation_pools(linters, transformers);
        plan_results.extend(self.run_invocation_pools(formatters, transformers));

        debug!(
            "All {} invocation tasks complete in {:.2}s",
            self.plan.invocations.len(),
            timer.elapsed().as_secs_f32()
        );

        self.lock_plugin_results().add_runs(&plan_results);

        let mut err_count = 0;

        for plan_result in &plan_results {
            if let Err(ref err) = plan_result.result {
                error!(
                    "Invocation failed for {}: {:?}",
                    plan_result.plan.invocation_label(),
                    err
                );

                err_count += 1;
            }
        }

        if err_count > 0 {
            bail!("FATAL error occurred running {} invocations ", err_count);
        }

        let invocation_results = plan_results
            .into_iter()
            .map(|plan_result| plan_result.result)
            .collect::<Vec<_>>();

        self.process_invocation_results(invocation_results)
    }

    fn process_invocation_results(
        &self,
        invocation_results: Vec<Result<InvocationResult>>,
    ) -> Result<Vec<InvocationResult>> {
        let mut invocations = vec![];

        for result in invocation_results {
            match result {
                Ok(invocation) => {
                    invocations.push(invocation);
                }
                Err(err) => {
                    bail!("Error running task: {:?}", err);
                }
            }
        }

        Ok(invocations)
    }

    pub fn build_formatted(invocations: &[InvocationResult]) -> Vec<FormattedFile> {
        let mut results = vec![];

        for invocation in invocations {
            if let Some(formatted) = &invocation.formatted {
                results.extend(formatted.clone());
            }
        }
        results.sort_by(|a, b| a.path.cmp(&b.path));
        results
    }

    pub fn build_issue_results(
        cache_hits: &[IssuesCacheHit],
        invocations: &[InvocationResult],
        skip_errored_plugins: bool,
    ) -> Result<Vec<Issue>> {
        let mut issues = vec![];

        for cache_hit in cache_hits {
            for issue in &cache_hit.issues {
                issues.push(issue.to_owned());

                if issues.len() >= MAX_ISSUES {
                    bail!("{}", Self::format_max_issues_error(&issues));
                }
            }
        }

        let mut errored_plugins = HashSet::new();

        for invocation in invocations {
            if skip_errored_plugins && invocation.status() != InvocationStatus::Success {
                errored_plugins.insert(invocation.invocation.plugin_name.clone());
            }

            let mut issues_count = 0;
            let invocation_label = invocation.plan.invocation_label();

            for file_result in invocation.file_results.as_ref().unwrap_or(&vec![]) {
                for issue in &file_result.issues {
                    issues.push(issue.to_owned());
                    issues_count += 1;

                    if issues.len() >= MAX_ISSUES {
                        bail!("{}", Self::format_max_issues_error(&issues));
                    }
                }
            }

            debug!(
                "{}: {} issues found by {}",
                invocation.invocation.id, issues_count, invocation_label,
            );
        }

        if !errored_plugins.is_empty() {
            issues.retain(|issue| !errored_plugins.contains(&issue.tool));
        }

        Ok(issues)
    }

    fn format_number(n: usize) -> String {
        n.to_string()
            .chars()
            .rev()
            .collect::<Vec<_>>()
            .chunks(3)
            .map(|chunk| chunk.iter().rev().collect::<String>())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(",")
    }

    fn format_max_issues_error(issues: &[Issue]) -> String {
        let mut tool_counts: HashMap<String, usize> = HashMap::new();

        for issue in issues {
            *tool_counts.entry(issue.tool.clone()).or_insert(0) += 1;
        }

        let mut tool_summary: Vec<_> = tool_counts.into_iter().collect();
        tool_summary.sort_by(|a, b| b.1.cmp(&a.1));

        let tool_summary_text = tool_summary
            .iter()
            .map(|(tool, count)| format!("  {tool} ({} issues)", Self::format_number(*count)))
            .join("\n");

        format!(
            "Maximum issue count of {} reached. Execution halted.\n\nIssue count by tool:\n{}\n\nPlease adjust your configuration to reduce the number of issues generated.\nFor more information: https://qlty.sh/d/too-many-issues",
            Self::format_number(MAX_ISSUES),
            tool_summary_text
        )
    }
}

struct PlanResult {
    plan: InvocationPlan,
    result: Result<InvocationResult>,
}

fn run_invocation_with_error_capture(
    plan: InvocationPlan,
    cache: IssueCache,
    progress: Progress,
    transformers: &[Box<dyn IssueTransformer>],
) -> PlanResult {
    let result = run_invocation(plan.clone(), cache, progress, transformers);
    PlanResult { plan, result }
}

fn run_invocation(
    plan: InvocationPlan,
    cache: IssueCache,
    progress: Progress,
    transformers: &[Box<dyn IssueTransformer>],
) -> Result<InvocationResult> {
    let task = progress.task(&plan.plugin_name, &plan.description());
    let mut result = plan.driver.run(&plan, &task)?;
    let mut issue_limit_reached = HashSet::<PathBuf>::new();

    if let Some(file_results) = result.file_results.as_mut() {
        let limit_guard = Arc::new(Mutex::new(&mut issue_limit_reached));
        file_results.par_iter_mut().for_each(|file_result| {
            if file_result.issues.len() >= MAX_ISSUES_PER_FILE {
                warn!(
                    "{} on {:?} produced too many results ({} > {}), dropping all issues from file.",
                    plan.plugin_name,
                    file_result.path,
                    file_result.issues.len(),
                    MAX_ISSUES_PER_FILE
                );
                match limit_guard.lock() {
                    Ok(mut limit) => limit.insert(file_result.path.clone().into()),
                    Err(_) => { debug!("Poison error in thread"); false },
                };
                file_result.issues.truncate(MAX_ISSUES_PER_FILE);
                file_result.issues.shrink_to_fit();
                return;
            }

            let mut issues = file_result.issues.clone();
            for transformer in transformers {
                issues = transformer.transform_batch(issues);
            }
            file_result.issues = issues;
        });
    }

    if plan.driver.cache_results {
        result.cache_issues(&cache)?;
    }

    progress.increment(plan.workspace_entries.len() as u64);
    task.clear();

    if !issue_limit_reached.is_empty() {
        result.push_message(
            MessageLevel::Error,
            "invocation.limit.issue_count".to_string(),
            format!(
                "Maximum issue count of {} reached, skipping any further issues in files.",
                MAX_ISSUES_PER_FILE
            ),
            format!(
                "The following files have been skipped due to the issue limit: {}",
                issue_limit_reached.iter().map(path_to_string).join(", ")
            ),
        );
    }

    Ok(result)
}

fn walk_collect_entries_parallel(builder: &WalkBuilder) -> Vec<DirEntry> {
    let dents = Arc::new(Mutex::new(vec![]));

    builder.build_parallel().run(|| {
        let dents = dents.clone();

        Box::new(move |result| {
            if let Ok(dent) = result {
                dents.lock().unwrap().push(dent);
            }
            WalkState::Continue
        })
    });

    let dents = dents.lock().unwrap();
    dents.to_vec()
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::{
        cache::IssuesCacheKey, tool::command_builder::test::ENV_LOCK, tool::null_tool::NullTool,
        Planner, Settings,
    };
    use crate::{tool::ToolType, ui::ProgressTask};
    use indoc::{formatdoc, indoc};
    use qlty_config::config::PluginFetch;
    use qlty_types::analysis::v1::ExecutionVerb;
    use std::fs;
    use tempfile::tempdir_in;

    fn executor_with_exported_config(root: &Path) -> Executor {
        fs::create_dir(root.join("shared")).unwrap();
        fs::write(root.join("shared/config.yml"), "exported config").unwrap();
        let mut plan = executor_with_plugin(
            root,
            "cleanup",
            indoc! {r#"
                file_types = ["shell"]
                config_files = ["config.yml"]

                [plugins.definitions.cleanup.drivers.lint]
                script = "exit 0"
                success_codes = [0]
                output = "pass_fail"
            "#},
        )
        .plan;
        plan.invocations[0].plugin.exported_config_paths = vec![root.join("shared/config.yml")];
        Executor::new(&plan)
    }

    fn executor_with_plugin(root: &Path, name: &str, definition: &str) -> Executor {
        fs::create_dir_all(root.join(".qlty")).unwrap();
        fs::write(root.join("sample.sh"), "echo test\n").unwrap();
        fs::write(
            root.join(".qlty/qlty.toml"),
            formatdoc! {r#"
                config_version = "0"

                [[plugin]]
                name = "{name}"
                version = "1.0.0"

                [plugins.definitions.{name}]
                {definition}
            "#},
        )
        .unwrap();
        let _repository = qlty_test_utilities::git::init(root);
        let settings = Settings {
            root: root.to_path_buf(),
            all: true,
            cache: false,
            progress: false,
            ..Default::default()
        };
        let mut planner = Planner::new(ExecutionVerb::Check, &settings).unwrap();
        let plan = planner.compute().unwrap();
        assert_eq!(plan.invocations.len(), 1);
        Executor::new(&plan)
    }

    #[test]
    fn test_exported_config_cleanup_on_success_and_failure() {
        let _lock = ENV_LOCK.lock().unwrap();
        for (prepare_script, fail_invocation) in
            [("exit 0", false), ("exit 42", false), ("exit 0", true)]
        {
            for existing_root_config in [false, true] {
                // The planner restricts targets to the current working directory.
                let fixture = tempdir_in(std::env::current_dir().unwrap()).unwrap();
                let root = fixture.path();
                if existing_root_config {
                    fs::write(root.join("config.yml"), "repository config").unwrap();
                }
                if fail_invocation {
                    // Fail while writing invocation artifacts, after the driver runs.
                    fs::create_dir(root.join(".qlty")).unwrap();
                    fs::write(root.join(".qlty/out"), "not a directory").unwrap();
                }
                let mut executor = executor_with_exported_config(root);
                executor.plan.invocations[0].driver.prepare_script =
                    Some(prepare_script.to_owned());

                let result = executor.install_and_invoke();
                if prepare_script == "exit 42" {
                    assert!(result
                        .unwrap_err()
                        .to_string()
                        .contains("prepare_script exited with non-zero code 42"));
                } else if fail_invocation {
                    assert!(result
                        .unwrap_err()
                        .to_string()
                        .contains("FATAL error occurred running 1 invocations"));
                } else {
                    result.unwrap();
                }

                assert_eq!(
                    executor.plugin_results(),
                    [PluginResult {
                        name: "cleanup".to_string(),
                        runs: usize::from(prepare_script == "exit 0"),
                        errored: usize::from(fail_invocation),
                        setup_failed: prepare_script == "exit 42",
                        ..Default::default()
                    }]
                );

                if existing_root_config {
                    assert_eq!(
                        fs::read_to_string(root.join("config.yml")).unwrap(),
                        "repository config"
                    );
                    assert!(!fs::symlink_metadata(root.join("config.yml"))
                        .unwrap()
                        .file_type()
                        .is_symlink());
                } else {
                    assert!(fs::symlink_metadata(root.join("config.yml")).is_err());
                }
                assert_eq!(
                    fs::read_to_string(root.join("shared/config.yml")).unwrap(),
                    "exported config"
                );
                fs::remove_dir_all(
                    executor
                        .plan
                        .workspace
                        .library()
                        .unwrap()
                        .cache_directory()
                        .unwrap(),
                )
                .unwrap();
            }
        }
    }

    #[test]
    fn plugin_results_include_failed_installs() {
        let fixture = tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let executor = executor_with_exported_config(fixture.path());
        let (label, _) = executor.plan.tools().pop().unwrap();

        executor
            .lock_plugin_results()
            .add_failed_install(&label, &executor.plan.invocations);

        assert!(executor.plugin_results()[0].setup_failed);
    }

    #[test]
    fn plugin_results_leave_out_failed_installs_of_other_tools() {
        let fixture = tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let executor = executor_with_exported_config(fixture.path());

        executor
            .lock_plugin_results()
            .add_failed_install("other@1.0.0", &executor.plan.invocations);

        assert!(!executor.plugin_results()[0].setup_failed);
    }

    #[test]
    fn plugin_results_count_a_failed_pass_fail_check_as_an_issue() {
        let _lock = ENV_LOCK.lock().unwrap();
        let fixture = tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let executor = executor_with_plugin(
            fixture.path(),
            "custom",
            indoc! {r#"
                file_types = ["shell"]

                [plugins.definitions.custom.drivers.lint]
                script = "exit 1"
                success_codes = [0]
                output = "pass_fail"
            "#},
        );

        executor.install_and_invoke().unwrap();

        assert_eq!(
            executor.plugin_results(),
            [PluginResult {
                name: "custom".to_string(),
                runs: 1,
                issues: 1,
                ..Default::default()
            }]
        );
    }

    #[test]
    fn plugin_results_count_an_unexpected_exit_code_as_an_error() {
        let _lock = ENV_LOCK.lock().unwrap();
        let fixture = tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let executor = executor_with_plugin(
            fixture.path(),
            "custom",
            indoc! {r#"
                file_types = ["shell"]

                [plugins.definitions.custom.drivers.lint]
                script = "exit 3"
                success_codes = [0]
                output = "stdout"
                output_format = "sarif"
            "#},
        );

        executor.install_and_invoke().unwrap();

        assert_eq!(
            executor.plugin_results(),
            [PluginResult {
                name: "custom".to_string(),
                runs: 1,
                errored: 1,
                ..Default::default()
            }]
        );
    }

    #[test]
    fn plugin_results_include_issues_from_the_cache() {
        let fixture = tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let mut plan = executor_with_exported_config(fixture.path()).plan;
        let plugin = plan.invocations.remove(0).plugin;
        let repository = plan.issue_cache.repository();
        plan.hits = vec![IssuesCacheHit {
            plugin_name: "cleanup".to_string(),
            cache_key: IssuesCacheKey::new(
                Box::new(NullTool {
                    plugin_name: "cleanup".to_string(),
                    plugin: plugin.clone(),
                    parent_directory: fixture.path().to_path_buf(),
                }),
                Arc::new(plugin),
                "lint".to_string(),
                Default::default(),
                Default::default(),
                fixture.path(),
                repository,
            ),
            issues: vec![Issue::default(), Issue::default()],
        }];

        assert_eq!(
            Executor::new(&plan).plugin_results(),
            [PluginResult {
                name: "cleanup".to_string(),
                issues: 2,
                cache_hits: 1,
                ..Default::default()
            }]
        );
    }

    #[derive(Debug, Clone)]
    struct BrokenTool;

    impl Tool for BrokenTool {
        fn name(&self) -> String {
            "broken".to_string()
        }

        fn version(&self) -> Option<String> {
            Some("1.0.0".to_string())
        }

        fn tool_type(&self) -> ToolType {
            ToolType::RuntimePackage
        }

        fn pre_setup(&self, _task: &ProgressTask) -> Result<()> {
            bail!("no network")
        }

        fn version_command(&self) -> Option<String> {
            None
        }

        fn clone_box(&self) -> Box<dyn Tool> {
            Box::new(self.clone())
        }
    }

    fn failed_setup() -> [PluginResult; 1] {
        [PluginResult {
            name: "cleanup".to_string(),
            setup_failed: true,
            ..Default::default()
        }]
    }

    #[test]
    fn plugin_results_after_an_install_fails() {
        let fixture = tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let mut executor = executor_with_exported_config(fixture.path());
        executor.plan.invocations[0].tool = Box::new(BrokenTool);

        executor.install_and_invoke().unwrap_err();

        assert_eq!(executor.plugin_results(), failed_setup());
    }

    #[test]
    fn plugin_results_after_setup_fails_just_before_a_run() {
        let fixture = tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let mut executor = executor_with_exported_config(fixture.path());
        executor.plan.invocations[0].tool = Box::new(BrokenTool);

        executor.run_invocations(&[]).unwrap_err();

        assert_eq!(executor.plugin_results(), failed_setup());
    }

    #[test]
    fn plugin_results_after_a_fetch_fails() {
        let fixture = tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let mut executor = executor_with_exported_config(fixture.path());
        executor.plan.invocations[0].plugin.fetch = vec![PluginFetch {
            url: "http://127.0.0.1:1/config.yml".to_string(),
            path: "fetched.yml".to_string(),
        }];

        executor.plan_plugins_fetch(&mut vec![]).unwrap_err();

        assert_eq!(executor.plugin_results(), failed_setup());
    }
}
