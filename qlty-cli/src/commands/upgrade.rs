use crate::QltyRelease;
use crate::{Arguments, CommandError, CommandSuccess};
use anyhow::Result;
use clap::{Args, Subcommand};
use console::style;
use qlty_config::sources::SourceUpgrade;
use qlty_config::version::{qlty_semver, QLTY_VERSION};
use semver::Version;
use std::cmp::Ordering;
use std::time::Instant;

#[derive(Args, Debug)]
pub struct Upgrade {
    /// The version to upgrade to. Defaults to the latest version.
    #[arg(long)]
    version: Option<String>,

    /// Run the upgrade even if the latest version is already installed.
    #[arg(long)]
    force: bool,

    /// Whether to perform a dry run.
    #[arg(long)]
    dry_run: bool,

    /// Verify SLSA provenance attestation before installing.
    ///
    /// Downloads the release archive and checks its attestation with the GitHub CLI
    /// (`gh` 2.67.0 or later, signed in) before installing it. The upgrade stops if
    /// the attestation can't be verified. Not supported on Windows.
    #[arg(long, env = "QLTY_VERIFY_ATTESTATIONS")]
    verify_attestations: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Upgrades the source.
    Source(Source),
}

#[derive(Args, Debug, Default)]
pub struct Source {}

impl Upgrade {
    pub fn execute(&self, _args: &Arguments) -> Result<CommandSuccess, CommandError> {
        let timer = Instant::now();

        if let Some(Commands::Source(_)) = &self.command {
            SourceUpgrade::new().run()?;
            return CommandSuccess::ok();
        }

        let release = QltyRelease::load(&self.version)?;

        if !self.force {
            self.print_version_status(&release, &self.version);
        }

        if self.dry_run {
            println!(
                "{}",
                style("Dry run complete. Would have installed to:").yellow()
            );
            println!();
            println!("    {}", std::env::current_exe()?.display());
            println!();
            return CommandSuccess::ok();
        }

        release.run_upgrade_command(self.verify_attestations)?;

        SourceUpgrade::new().run().ok();

        self.install_completions().ok();
        self.print_result(&timer, &release);
        CommandSuccess::ok()
    }

    fn install_completions(&self) -> Result<()> {
        let mut command = std::process::Command::new(std::env::current_exe()?);
        command.arg("completions").arg("--install");
        // Swallow outputs and ignore failures.
        command.output().ok();
        Ok(())
    }

    fn print_version_status(&self, release: &QltyRelease, version_flag: &Option<String>) {
        let target_version = match release.semver() {
            Ok(v) => v,
            Err(_) => {
                eprintln!(
                    "{} Unable to parse target version: v{}",
                    style("Error:").red().bold(),
                    release.version
                );
                std::process::exit(1);
            }
        };

        let ordering = compare_with_build(&target_version, &qlty_semver());

        if ordering == Ordering::Equal {
            println!(
                "{} You're already on the latest version of qlty (which is v{})",
                style("Congrats!").green().bold(),
                release.version
            );

            std::process::exit(0);
        }

        if ordering == Ordering::Less {
            let is_auto_downgrade = version_flag.is_none();

            if is_auto_downgrade {
                eprintln!(
                    "{} Cannot auto-downgrade from v{} to v{}",
                    style("Error:").red().bold(),
                    QLTY_VERSION,
                    release.version
                );
                eprintln!();
                eprintln!(
                    "The manifest at DEFAULT_MANIFEST_LOCATION_URL points to an older version."
                );
                eprintln!("This is a fatal error. Auto-downgrades are not allowed.");
                std::process::exit(1);
            } else {
                println!(
                    "{} Downgrading from v{} to v{}",
                    style("Warning:").yellow().bold(),
                    QLTY_VERSION,
                    release.version
                );
                println!();
            }
        }

        println!(
            "{} {} is out! You're on v{}.",
            style("qlty").bold(),
            style(format!("v{}", release.version)).bold().cyan(),
            QLTY_VERSION
        );
    }

    fn print_result(&self, start_time: &Instant, release: &QltyRelease) {
        println!("Upgraded in {}s.", start_time.elapsed().as_secs());
        println!();
        println!(
            "{}",
            style(format!("Welcome to qlty v{}!", release.version))
                .green()
                .bold()
        );
        println!();
        println!("Join the Qlty community:");
        println!();
        println!(
            "    {}",
            style("https://qlty.sh/discord".to_string()).cyan().bold()
        );
        println!();
    }
}

// A build past a release tag, such as 0.680.0+4.gd47a378e, counts as that release
fn compare_with_build(release: &Version, build: &Version) -> Ordering {
    release.cmp_precedence(build)
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn build_past_the_release_is_on_it() {
        let release = Version::parse("0.680.0").unwrap();
        let build = Version::parse("0.680.0+4.gd47a378e").unwrap();
        assert_eq!(compare_with_build(&release, &build), Ordering::Equal);
    }

    #[test]
    fn newer_release() {
        let release = Version::parse("0.681.0").unwrap();
        let build = Version::parse("0.680.0+4.gd47a378e").unwrap();
        assert_eq!(compare_with_build(&release, &build), Ordering::Greater);
    }

    #[test]
    fn older_release() {
        let release = Version::parse("0.679.0").unwrap();
        let build = Version::parse("0.680.0+4.gd47a378e").unwrap();
        assert_eq!(compare_with_build(&release, &build), Ordering::Less);
    }
}
