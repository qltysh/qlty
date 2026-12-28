use crate::commands::*;
use crate::commands::{auth, cache, config, plugins, sources};
use crate::{CommandError, CommandSuccess, Trigger};
use anyhow::Result;
use clap::{Parser, Subcommand};
use console::style;
use qlty_config::version::LONG_VERSION;

#[derive(Parser, Debug)]
#[command(author, version, about = "This is qlty, the Qlty command line interface.", long_version = LONG_VERSION.as_str(), long_about = None)]
pub struct Arguments {
    #[command(subcommand)]
    pub command: Option<Commands>,

    /// Log with more information
    #[clap(long, global = true)]
    pub debug: bool,

    /// Do not check for updates
    #[clap(long, global = true)]
    pub no_upgrade_check: bool,

    /// Use .qlty/qlty.toml instead of the project's analysis config from Qlty Cloud
    #[clap(
        long,
        global = true,
        env = "QLTY_NO_CLOUD_CONFIG",
        value_parser = clap::builder::FalseyValueParser::new()
    )]
    pub no_cloud_config: bool,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Manage authentication
    Auth(auth::Arguments),

    /// Run an analysis build
    #[command(hide = true)]
    Build(Build),

    /// Manage cache
    Cache(cache::Arguments),

    /// Run linters
    Check(Check),

    /// Print the command tree as JSON for the CLI reference docs
    #[command(hide = true)]
    CliReference(CliReference),

    /// Generate or install Qlty CLI shell completions
    Completions(Completions),

    /// Show, validate, and migrate configuration
    Config(config::Arguments),

    /// View, transform, and publish code coverage
    Coverage(coverage::Arguments),

    /// Open the Qlty Cloud dashboard in the browser
    Dashboard(Dashboard),

    /// Remove Qlty from the current repository
    Deinit(Deinit),

    /// Join our Discord server (opens in the browser)
    Discord(Discord),

    /// Open the docs website in the browser
    Docs(Docs),

    /// Auto-format files by rewriting them
    Fmt(Fmt),

    /// Manage Git hooks
    #[command(hide = true)]
    Githooks(githooks::Arguments),

    /// Set up Qlty in the current repository
    Init(Init),

    /// Install linters and their dependencies
    Install(Install),

    /// Compute code quality metrics
    Metrics(Metrics),

    /// Intentionally panic to test crash handling
    #[command(hide = true)]
    Panic(Panic),

    #[command(hide = true)]
    /// Parse source code
    Parse(Parse),

    #[command(hide = true)]
    /// Apply patches from check
    Patch(Patch),

    /// Manage plugins
    Plugins(plugins::Arguments),

    /// Find code smells like duplication and complexity
    Smells(Smells),

    /// Manage plugin sources
    Sources(sources::Arguments),

    /// Send telemetry
    #[command(hide = true)]
    Telemetry(Telemetry),

    /// Upgrade the Qlty CLI
    Upgrade(Upgrade),

    #[command(hide = true)]
    /// Validate the project
    Validate(Validate),

    /// Build the SlopOne code quality trends report, or score source files
    SlopOne(SlopOne),

    /// Print the current Qlty CLI version
    Version(Version),
}

impl Arguments {
    // Only commands that run or show what Qlty Cloud analyzes use its config; the rest read .qlty/qlty.toml.
    pub fn uses_connected_mode(&self) -> bool {
        if self.no_cloud_config {
            return false;
        }

        matches!(
            &self.command,
            Some(
                Commands::Check(_)
                    | Commands::Fmt(_)
                    | Commands::Install(_)
                    | Commands::Smells(_)
                    | Commands::Metrics(_)
                    | Commands::Config(config::Arguments {
                        command: config::Commands::Show(_),
                    })
                    | Commands::Plugins(plugins::Arguments {
                        command: plugins::Commands::List(_),
                    })
                    | Commands::Sources(sources::Arguments {
                        command: sources::Commands::Fetch(_),
                    })
            )
        )
    }

    pub fn writes_or_checks_local_config(&self) -> bool {
        if self.no_cloud_config {
            return false;
        }

        matches!(
            &self.command,
            Some(
                Commands::Init(_)
                    | Commands::Config(config::Arguments {
                        command: config::Commands::Validate(_) | config::Commands::Migrate(_),
                    })
                    | Commands::Plugins(plugins::Arguments {
                        command: plugins::Commands::Enable(_)
                            | plugins::Commands::Disable(_)
                            | plugins::Commands::Upgrade(_),
                    })
            )
        )
    }

    pub fn trigger(&self) -> Option<Trigger> {
        match &self.command {
            Some(Commands::Check(check)) => Some(check.trigger),
            Some(Commands::Fmt(fmt)) => Some(fmt.trigger),
            Some(Commands::SlopOne(slop_one)) => Some(slop_one.trigger),
            _ => None,
        }
    }

    pub fn execute(&self) -> Result<CommandSuccess, CommandError> {
        if self.command.is_none() {
            self.print_default_output();
            return CommandSuccess::ok();
        }

        match &self.command.as_ref().unwrap() {
            Commands::Auth(command) => command.execute(self),
            Commands::Build(command) => command.execute(self),
            Commands::Cache(command) => command.execute(self),
            Commands::Check(command) => command.execute(self),
            Commands::CliReference(command) => command.execute(self),
            Commands::Completions(command) => command.execute(self),
            Commands::Config(command) => command.execute(self),
            Commands::Coverage(command) => command.execute(self),
            Commands::Dashboard(command) => command.execute(self),
            Commands::Deinit(command) => command.execute(self),
            Commands::Discord(command) => command.execute(self),
            Commands::Docs(command) => command.execute(self),
            Commands::Fmt(command) => command.execute(self),
            Commands::Githooks(command) => command.execute(self),
            Commands::Install(command) => command.execute(self),
            Commands::Init(command) => command.execute(self),
            Commands::Metrics(command) => command.execute(self),
            Commands::Panic(command) => command.execute(self),
            Commands::Parse(command) => command.execute(self),
            Commands::Patch(command) => command.execute(self),
            Commands::Plugins(command) => command.execute(self),
            Commands::SlopOne(command) => command.execute(self),
            Commands::Smells(command) => command.execute(self),
            Commands::Sources(command) => command.execute(self),
            Commands::Telemetry(command) => command.execute(self),
            Commands::Upgrade(command) => command.execute(self),
            Commands::Validate(command) => command.execute(self),
            Commands::Version(command) => command.execute(self),
        }
    }

    fn print_default_output(&self) {
        eprintln!("This is qlty, the Qlty CLI.");
        eprintln!();
        eprintln!(
            "{} {} [COMMAND]",
            style("Usage:").bold().underlined(),
            style("qlty").bold()
        );
        eprintln!();

        // This is nice from a UX standpoint. However, we store access tokens in the keychain
        // and when the CLI tries to access them it can cause an auth challenge. Therefore
        // I am disabling this for now until we can figure out a better way to handle this.
        //
        // if !self.has_access_token() {
        //     eprintln!(
        //         "It doesn't look like you're logged in. Try \"qlty auth signup\" to create an"
        //     );
        //     eprintln!("account, or \"qlty auth login\" to log in to an existing account.");
        //     eprintln!();
        // }

        eprintln!(
            "{}",
            style("Here's a few commands to get you started:").bold()
        );
        eprintln!();
        eprintln!(
            "  {}       {}",
            style("qlty init").cyan().bold(),
            style("Setup up your repository for Qlty").dim()
        );
        eprintln!(
            "  {}    {}",
            style("qlty metrics").cyan().bold(),
            style("Calculate code quality metrics").dim()
        );
        eprintln!(
            "  {}      {}",
            style("qlty check").cyan().bold(),
            style("Run linters and analyzers").dim()
        );
        eprintln!(
            "  {}       {}",
            style("qlty docs").cyan().bold(),
            style("Open Qlty docs in a browser").dim()
        );
        eprintln!(
            "  {}     {}",
            style("qlty smells").cyan().bold(),
            style("Find code smells like duplication").dim()
        );
        eprintln!(
            "  {}        {}",
            style("qlty fmt").cyan().bold(),
            style("Auto-format your code").dim()
        );
        eprintln!();
        eprintln!("{}", style("Qlty CLI works best with Qlty Cloud.").bold());
        eprintln!();
        eprintln!("  {}", style("https://qlty.sh/dashboard").cyan().bold());
        eprintln!("  Qlty Cloud integrates with GitHub to fully automate code quality.");
        eprintln!();
        eprintln!("{}", style("If you need help along the way:").bold());
        eprintln!();
        eprintln!("  Use `qlty [command] --help` for more information about a command.");
        eprintln!(
            "  Join our Discord at https://qlty.sh/discord to get help from the Qlty community."
        );
        eprintln!();
        eprintln!(
            "{}{}{}",
            style("For a full list of commands, run `").dim(),
            style("qlty help").cyan().bold(),
            style("`.").dim()
        );
    }
}

pub fn is_subcommand(subcommand: &str) -> bool {
    // Don't track telemetry commands, otherwise it will create an infinite loop
    std::env::args_os().any(|arg| arg == subcommand)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn uses_connected_mode(args: &[&str]) -> bool {
        Arguments::try_parse_from(args)
            .unwrap()
            .uses_connected_mode()
    }

    fn writes_or_checks_local_config(args: &[&str]) -> bool {
        Arguments::try_parse_from(args)
            .unwrap()
            .writes_or_checks_local_config()
    }

    fn trigger(args: &[&str]) -> Option<Trigger> {
        Arguments::try_parse_from(args).unwrap().trigger()
    }

    #[test]
    fn test_check_trigger() {
        assert_eq!(
            trigger(&["qlty", "check", "--trigger", "agent"]),
            Some(Trigger::Agent)
        );
    }

    #[test]
    fn test_fmt_trigger() {
        assert_eq!(
            trigger(&["qlty", "fmt", "--trigger", "pre-commit"]),
            Some(Trigger::PreCommit)
        );
    }

    #[test]
    fn test_slop_one_trigger() {
        assert_eq!(
            trigger(&["qlty", "slop-one", "--trigger", "pre-push"]),
            Some(Trigger::PrePush)
        );
    }

    #[test]
    fn test_command_without_a_trigger() {
        assert_eq!(trigger(&["qlty", "init"]), None);
    }

    #[test]
    fn test_init_writes_local_config() {
        assert!(writes_or_checks_local_config(&["qlty", "init"]));
    }

    #[test]
    fn test_config_validate_checks_local_config() {
        assert!(writes_or_checks_local_config(&[
            "qlty", "config", "validate"
        ]));
    }

    #[test]
    fn test_config_migrate_writes_local_config() {
        assert!(writes_or_checks_local_config(&[
            "qlty", "config", "migrate"
        ]));
    }

    #[test]
    fn test_plugins_enable_writes_local_config() {
        assert!(writes_or_checks_local_config(&[
            "qlty", "plugins", "enable", "eslint"
        ]));
    }

    #[test]
    fn test_plugins_disable_writes_local_config() {
        assert!(writes_or_checks_local_config(&[
            "qlty", "plugins", "disable", "eslint"
        ]));
    }

    #[test]
    fn test_plugins_upgrade_writes_local_config() {
        assert!(writes_or_checks_local_config(&[
            "qlty", "plugins", "upgrade", "eslint"
        ]));
    }

    #[test]
    fn test_check_does_not_write_or_check_local_config() {
        assert!(!writes_or_checks_local_config(&["qlty", "check"]));
    }

    #[test]
    fn test_plugins_list_does_not_write_or_check_local_config() {
        assert!(!writes_or_checks_local_config(&["qlty", "plugins", "list"]));
    }

    #[test]
    fn test_no_cloud_config_skips_the_local_config_note() {
        assert!(!writes_or_checks_local_config(&[
            "qlty",
            "plugins",
            "enable",
            "eslint",
            "--no-cloud-config"
        ]));
    }

    #[test]
    fn test_check_uses_connected_mode() {
        assert!(uses_connected_mode(&["qlty", "check"]));
    }

    #[test]
    fn test_fmt_uses_connected_mode() {
        assert!(uses_connected_mode(&["qlty", "fmt"]));
    }

    #[test]
    fn test_install_uses_connected_mode() {
        assert!(uses_connected_mode(&["qlty", "install"]));
    }

    #[test]
    fn test_smells_uses_connected_mode() {
        assert!(uses_connected_mode(&["qlty", "smells"]));
    }

    #[test]
    fn test_metrics_uses_connected_mode() {
        assert!(uses_connected_mode(&["qlty", "metrics"]));
    }

    #[test]
    fn test_config_show_uses_connected_mode() {
        assert!(uses_connected_mode(&["qlty", "config", "show"]));
    }

    #[test]
    fn test_plugins_list_uses_connected_mode() {
        assert!(uses_connected_mode(&["qlty", "plugins", "list"]));
    }

    #[test]
    fn test_sources_fetch_uses_connected_mode() {
        assert!(uses_connected_mode(&["qlty", "sources", "fetch"]));
    }

    #[test]
    fn test_no_cloud_config_turns_off_connected_mode() {
        assert!(!uses_connected_mode(&[
            "qlty",
            "check",
            "--no-cloud-config"
        ]));
    }

    #[test]
    fn test_no_cloud_config_before_the_command_turns_off_connected_mode() {
        assert!(!uses_connected_mode(&[
            "qlty",
            "--no-cloud-config",
            "check"
        ]));
    }

    #[test]
    fn test_no_cloud_config_reads_its_environment_variable() {
        assert_eq!(
            Arguments::command()
                .get_arguments()
                .find(|arg| arg.get_id() == "no_cloud_config")
                .and_then(|arg| arg.get_env()),
            Some(std::ffi::OsStr::new("QLTY_NO_CLOUD_CONFIG"))
        );
    }

    #[test]
    fn test_config_validate_does_not_use_connected_mode() {
        assert!(!uses_connected_mode(&["qlty", "config", "validate"]));
    }

    #[test]
    fn test_init_does_not_use_connected_mode() {
        assert!(!uses_connected_mode(&["qlty", "init"]));
    }

    #[test]
    fn test_plugins_enable_does_not_use_connected_mode() {
        assert!(!uses_connected_mode(&[
            "qlty", "plugins", "enable", "eslint"
        ]));
    }

    #[test]
    fn test_coverage_does_not_use_connected_mode() {
        assert!(!uses_connected_mode(&[
            "qlty",
            "coverage",
            "publish",
            "lcov.info"
        ]));
    }

    #[test]
    fn test_build_does_not_use_connected_mode() {
        assert!(!uses_connected_mode(&["qlty", "build"]));
    }
}
