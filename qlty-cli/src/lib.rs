pub mod allocator;
mod arguments;
mod attestation;
pub mod auth;
mod commands;
mod connected_mode;
pub mod docs_export;
mod errors;
pub mod exe_name;
pub mod export;
pub mod format;
mod git_hook;
mod initializer;
mod logging;
pub mod shell;
mod success;
mod telemetry;
mod ui;
mod upgrade;

pub use arguments::Arguments;
pub use errors::CommandError;
pub use exe_name::get_exe_name;
pub use initializer::Initializer;
pub use success::{CommandSuccess, Trigger};
pub use telemetry::Telemetry;
pub use upgrade::QltyRelease;

use crate::logging::init_logs;
use clap::Parser;
use console::style;
use qlty_config::Workspace;
use qlty_coverage::token::redact_command;
use std::panic;
use std::time::Instant;
use tracing::{debug, error, info, trace};

const DEBUG_DOC_URL: &str = "https://qlty.sh/d/lint-error";

pub fn run_command_line() {
    // Initialize the default crypto provider for rustls
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .expect("Failed to install default crypto provider");

    let start_time = Instant::now();
    let current = std::env::current_dir().expect("current dir");
    let repository_path = Workspace::closest_git_repository_path(&current);

    // WARNING: Do NOT refactor this logging code! It is critical that the _guards variable
    // be loaded into the main() function scope, otherwise the logs will not be flushed to disk.
    let _guards = init_logs(repository_path.clone());
    trace!("Repository path: {:?}", repository_path);

    let command = redact_command(std::env::args_os());
    info!("Executing command: {}", command);

    let arguments = Arguments::parse();

    let telemetry = Telemetry::new(
        &command,
        start_time,
        repository_path.clone(),
        arguments.trigger(),
    );
    setup_panic_hook(telemetry.clone());
    if arguments.uses_connected_mode() {
        connected_mode::install();
    }

    let result = arguments.execute();
    debug!("Command result: {:?}", result);
    if result.is_ok() && arguments.writes_or_checks_local_config() {
        connected_mode::print_local_file_unused_note();
    }
    handle_result(&telemetry, &command, result);
}

fn handle_result(
    telemetry: &Telemetry,
    command: &str,
    result: Result<CommandSuccess, CommandError>,
) {
    match result {
        Ok(command_success) => {
            info!(
                "Command executed successfully in {:.2}s: {}",
                telemetry.start_time.elapsed().as_secs_f32(),
                command,
            );
            telemetry.track_command_success(&command_success).ok();

            if let Some(count) = command_success.issues_count {
                let fixed_count = command_success.fixed_count;
                if count == 0 {
                    eprintln!("{}", style("✔ No issues").green().bold());
                } else if fixed_count > 0 {
                    let remaining = count - fixed_count;

                    if remaining > 0 {
                        eprintln!(
                            "{}",
                            style(format!(
                                "✖ {}/{} fixed {}",
                                fixed_count,
                                count,
                                if count == 1 { "issue" } else { "issues" }
                            ))
                            .red()
                            .bold()
                        );
                    } else {
                        eprintln!(
                            "{}",
                            style(format!(
                                "✔ {} fixed {}",
                                count,
                                if count == 1 { "issue" } else { "issues" }
                            ))
                            .green()
                            .bold()
                        );
                    }
                } else {
                    eprintln!(
                        "{}",
                        style(format!(
                            "✖ {} {}",
                            count,
                            if count == 1 { "issue" } else { "issues" }
                        ))
                        .red()
                        .bold()
                    );
                }

                if let Some(count) = command_success.security_issues_count {
                    if count > 0 {
                        eprintln!(
                            "{}",
                            style(format!(
                                "✖ {} security {}",
                                count,
                                if count == 1 { "issue" } else { "issues" }
                            ))
                            .red()
                            .bold()
                        );
                    }
                }

                if let Some(count) = command_success.unformatted_count {
                    if count > 0 {
                        eprintln!(
                            "{}",
                            style(format!(
                                "✖ {} unformatted {}",
                                count,
                                if count == 1 { "file" } else { "files" }
                            ))
                            .red()
                            .bold()
                        );
                    }
                }
            }

            connected_mode::print_closing_note();
            std::process::exit(command_success.exit_code());
        }
        Err(command_error) => {
            match command_error {
                CommandError::InvalidOptions { ref message } => {
                    error!("Invalid options: {}", message);
                    eprintln!("{} {}", style("error:").red().bold(), message);
                    eprintln!();
                    eprintln!("For more information, try {}.", style("'--help'").bold());
                }
                CommandError::Explained {
                    ref title,
                    ref detail,
                } => {
                    error!("{}", title);
                    eprintln!();
                    eprintln!("{} {}", style("✖").red().bold(), style(title).bold());
                    eprintln!();
                    for line in detail {
                        eprintln!("  {line}");
                    }
                    eprintln!();
                }
                CommandError::Config => {
                    error!("Config error");
                    eprintln!("❌ Config error");
                }
                CommandError::Lint => {
                    error!("Lint error");
                    error!(
                        "Some common debugging steps can be found at: {}",
                        DEBUG_DOC_URL
                    );
                    eprintln!("❌ Lint error");
                    eprintln!("Some common debugging steps can be found at: {DEBUG_DOC_URL}");
                }
                CommandError::Unknown { ref source } => {
                    error!("Command failed: {}", command);
                    error!("{:?}", source);
                    eprintln!();
                    eprintln!("{}", style("   ERROR   ").red().bold().reverse());
                    eprintln!();

                    let error_message = format!("{:?}", source);
                    let error_message = error_message
                        .lines()
                        .map(|line| format!(" {} {}", style(">").red().bold(), line))
                        .collect::<Vec<_>>()
                        .join("\n");
                    eprintln!("{}", error_message);
                }
            }

            connected_mode::print_closing_note();
            telemetry.track_command_error(&command_error).ok();
            std::process::exit(command_error.exit_code());
        }
    }
}

fn setup_panic_hook(telemetry: Telemetry) {
    trace!("Setting up panic hook");
    let telemetry = telemetry.clone();

    let next = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        telemetry.panic(info).ok();
        next(info);
    }));
}
