use self::sanitize::sanitize_command;
use self::usage::{InitResult, Usage};
use crate::arguments::is_subcommand;
use crate::get_exe_name;
use crate::telemetry::analytics::{event_context, event_user, Track};
use crate::telemetry::coding_agent::CodingAgent;
use crate::telemetry::git::repository_identifier;
use crate::Trigger;
use crate::{errors::CommandError, success::CommandSuccess};
use anyhow::Result;
use mac_address::get_mac_address;
use qlty_check::PluginResult;
use qlty_config::config::Builder;
use qlty_config::sources::DefaultSource;
use qlty_config::Library;
use sentry::integrations::contexts::utils::os_context;
use sentry::integrations::panic::message_from_panic_info;
use sentry::protocol::map::Entry;
use sentry_backtrace::current_stacktrace;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Instant;
use time::OffsetDateTime;
use tracing::{debug, trace, warn};
use uuid::Uuid;

pub mod analytics;
mod coding_agent;
mod environment;
mod git;
mod install_id;
mod locale;
mod sanitize;
pub mod usage;

pub use analytics::AnalyticsClient;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const DETACHED_PROCESS: u32 = 0x00000008;

#[derive(Clone)]
pub struct Telemetry {
    command: String,
    pub start_time: Instant,
    repository_path: Option<PathBuf>,
    trigger: Option<Trigger>,
    level: TelemetryLevel,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TelemetryLevel {
    Off,
    Errors,
    All,
}

impl TelemetryLevel {
    fn sends_usage(&self) -> bool {
        *self == TelemetryLevel::All
    }
}

impl Telemetry {
    pub fn new(
        command: &str,
        start_time: Instant,
        repository_path: Option<PathBuf>,
        trigger: Option<Trigger>,
    ) -> Self {
        Telemetry {
            command: command.to_owned(),
            start_time,
            repository_path,
            trigger,
            level: Telemetry::current_level(),
        }
    }

    pub fn track_command_success(&self, command_success: &CommandSuccess) -> Result<()> {
        if !self.level.sends_usage() {
            return Ok(());
        }

        self.track("Command Run", self.success_properties(command_success))
    }

    fn success_properties(&self, command_success: &CommandSuccess) -> serde_json::Value {
        let mut properties = self.basic_properties();

        properties["Success"] = json!("true");
        properties["Exit Code"] = json!(command_success.exit_code());
        properties["Failed"] = json!(format!("{:?}", command_success.fail));

        if let Some(issues_count) = command_success.issues_count {
            let fixed_earlier = usage::current().fixed_in_earlier_passes;
            properties["Issues Count"] = json!(issues_count + fixed_earlier);
        }

        properties
    }

    pub fn track_command_error(&self, command_error: &CommandError) -> Result<()> {
        if !self.level.sends_usage() {
            return Ok(());
        }

        self.track("Command Error", self.error_properties(command_error))
    }

    fn error_properties(&self, command_error: &CommandError) -> serde_json::Value {
        let mut properties = self.basic_properties();

        properties["Success"] = json!("false");
        properties["Exit Code"] = json!(command_error.exit_code());
        properties["Error"] = json!(command_error.category());

        properties
    }

    pub fn panic(&self, panic_info: &std::panic::PanicHookInfo<'_>) -> Result<()> {
        if self.level == TelemetryLevel::Off {
            return Ok(());
        }

        let message = message_from_panic_info(panic_info);

        // Filter out broken pipe errors from Sentry reporting
        if message.contains("Broken pipe (os error 32)") {
            debug!("Filtered out broken pipe panic from Sentry: {}", message);
            return Ok(());
        }

        let mut event = ::sentry::protocol::Event {
            exception: vec![::sentry::protocol::Exception {
                ty: "panic".into(),
                mechanism: Some(::sentry::protocol::Mechanism {
                    ty: "panic".into(),
                    handled: Some(false),
                    ..Default::default()
                }),
                value: Some(message.to_string()),
                stacktrace: current_stacktrace(),
                ..Default::default()
            }]
            .into(),
            level: ::sentry::Level::Fatal,
            ..Default::default()
        };

        if let Entry::Vacant(entry) = event.contexts.entry("os".to_string()) {
            if let Some(os) = os_context() {
                entry.insert(os);
            }
        }

        self.background_panic(event)
    }

    fn track(&self, event: &str, mut properties: serde_json::Value) -> Result<()> {
        trace!("Tracking event (foreground): {}: {:?}", event, properties);
        let message_id = Uuid::new_v4().to_string();

        add_install_id(&mut properties, Library::global_root());

        let track = Track {
            user: event_user(None, anonymous_id()?),
            event: event.to_owned(),
            properties,
            context: Some(event_context()),
            timestamp: Some(OffsetDateTime::now_utc()),
            extra: [("messageId".to_owned(), json!(message_id))]
                .iter()
                .cloned()
                .collect(),
            integrations: None,
        };

        self.background_track(&message_id, track)
    }

    fn background_track(&self, message_id: &str, event: Track) -> Result<()> {
        const COMMAND: &str = "telemetry";
        const COMMAND_ARG: &str = "--track";

        let payload = serde_json::to_string(&event)?;
        let filename = format!("qlty-event-{}.json", message_id);
        let tempfile_path = Library::global_tmp_root()?.join(filename);

        std::fs::write(&tempfile_path, payload)?;
        debug!(
            "Tracking event: {} {} {} {}",
            get_exe_name(),
            COMMAND,
            COMMAND_ARG,
            tempfile_path.display()
        );

        #[cfg(unix)]
        {
            if let Ok(fork::Fork::Child) = fork::fork() {
                fork::setsid()
                    .and_then(|_| {
                        fork::close_fd()?;
                        if let Ok(fork::Fork::Child) = fork::fork() {
                            let _ = exec::Command::new(get_exe_name())
                                .arg(COMMAND)
                                .arg(COMMAND_ARG)
                                .arg(tempfile_path)
                                .exec();
                        }
                        Ok(())
                    })
                    .ok();
            }
        }

        #[cfg(windows)]
        {
            std::process::Command::new(get_exe_name())
                .arg(COMMAND)
                .arg(COMMAND_ARG)
                .arg(tempfile_path)
                .creation_flags(DETACHED_PROCESS)
                .spawn()?;
        }

        Ok(())
    }

    fn background_panic(&self, event: ::sentry::protocol::Event) -> Result<()> {
        const COMMAND: &str = "telemetry";
        const COMMAND_ARG: &str = "--panic";

        let payload = serde_json::to_string(&event)?;
        let filename = format!("qlty-sentry-event-{}.json", event.event_id);
        let tempfile_path = Library::global_tmp_root()?.join(filename);

        std::fs::write(&tempfile_path, payload)?;
        debug!(
            "Tracking panic: {} {} {} {}",
            get_exe_name(),
            COMMAND,
            COMMAND_ARG,
            tempfile_path.display()
        );

        #[cfg(unix)]
        {
            if let Ok(fork::Fork::Child) = fork::fork() {
                fork::setsid()
                    .and_then(|_| {
                        fork::close_fd()?;
                        if let Ok(fork::Fork::Child) = fork::fork() {
                            let _ = exec::Command::new(get_exe_name())
                                .arg(COMMAND)
                                .arg(COMMAND_ARG)
                                .arg(tempfile_path)
                                .exec();
                        }
                        Ok(())
                    })
                    .ok();
            }
        }

        #[cfg(windows)]
        {
            std::process::Command::new(get_exe_name())
                .arg(COMMAND)
                .arg(COMMAND_ARG)
                .arg(tempfile_path)
                .creation_flags(DETACHED_PROCESS)
                .spawn()?;
        }

        Ok(())
    }

    fn basic_properties(&self) -> serde_json::Value {
        let (program, subcommand, sanitized_args) = sanitize_command(&self.command);

        let mut properties = json!({
            "Subcommand": subcommand,
            "Command": format!("{} {} {}", program, subcommand, sanitized_args).trim(),
            "Duration MS": self.start_time.elapsed().as_millis(),
            "Repository": repository_identifier(self.repository_path.clone()),
            "Environment": Self::environment(),
            "CI": std::env::var("CI").is_ok().to_string(),
            "Container": environment::in_container().to_string(),
        });

        if let Some(service) = environment::ci_service() {
            properties["CI Service"] = json!(service);
        }

        if let Some(trigger) = self.trigger {
            properties["Trigger"] = json!(format!("{:?}", trigger));
        }

        if let Some(agent) = CodingAgent::detect() {
            properties["Coding Agent"] = json!(agent.name());
        }

        if let Some(source) = Builder::loaded_config_source() {
            properties["Config Source"] = json!(source.name());
        }

        if let Some(plugins) = Builder::loaded_plugins() {
            properties["Enabled Plugins"] = json!(reportable_plugins(plugins));
        }

        add_usage(&mut properties, &usage::current());

        if cfg!(debug_assertions) {
            properties["Username"] = json!(whoami::username());
        }

        properties
    }

    fn environment() -> String {
        let aws_execution_env = std::env::var("AWS_EXECUTION_ENV");

        match aws_execution_env {
            Ok(value) => format!("AWS_EXECUTION_ENV={}", value),
            Err(_) => "UNKNOWN".to_string(),
        }
    }

    pub fn current_level() -> TelemetryLevel {
        if cfg!(debug_assertions) {
            debug!("Telemetry disabled on debug builds");
            TelemetryLevel::Off
        } else {
            if is_subcommand("telemetry") {
                debug!("Telemetry disabled for telemetry subcommand to avoid infinite loop");
                return TelemetryLevel::Off;
            }

            match std::env::var("QLTY_TELEMETRY") {
                Ok(value) => match value.as_str() {
                    "off" => {
                        debug!("Telemetry disabled by QLTY_TELEMETRY=off");
                        TelemetryLevel::Off
                    }
                    "errors" => {
                        debug!("Telemetry enabled for errors");
                        TelemetryLevel::Errors
                    }
                    "all" => {
                        debug!("Telemetry enabled for all");
                        TelemetryLevel::All
                    }
                    _ => {
                        warn!("Invalid value for QLTY_TELEMETRY: {}", value);
                        TelemetryLevel::All
                    }
                },
                Err(_) => TelemetryLevel::All,
            }
        }
    }
}

// An event without an ID is still worth sending, so a failure here never stops it.
fn add_install_id(properties: &mut serde_json::Value, directory: Result<PathBuf>) {
    match directory.and_then(|directory| install_id::install_id(&directory)) {
        Ok(id) => properties["Install ID"] = json!(id.to_string()),
        Err(error) => debug!("Sending the event without an install ID: {:?}", error),
    }
}

fn add_usage(properties: &mut serde_json::Value, usage: &Usage) {
    match &usage.init_result {
        Some(InitResult::Created { plugins }) => {
            properties["Init Result"] = json!("created");
            properties["Init Plugins"] = json!(reportable_plugins(plugins));
        }
        Some(InitResult::AlreadySetUp) => {
            properties["Init Result"] = json!("already set up");
        }
        None => {}
    }

    if let Some(count) = usage.fixable_count {
        properties["Fixable Count"] = json!(count);
    }

    if let Some(count) = usage.fixed_count {
        properties["Fixed Count"] = json!(count);
    }

    if let Some(results) = &usage.plugin_results {
        properties["Plugin Results"] = plugin_results_json(results);
    }
}

fn plugin_results_json(results: &[PluginResult]) -> serde_json::Value {
    let built_in = DefaultSource::plugin_names();
    let mut by_name: BTreeMap<&str, PluginResult> = BTreeMap::new();

    for result in results {
        let total = by_name
            .entry(reportable_plugin(&result.name, &built_in))
            .or_default();
        total.runs += result.runs;
        total.errored += result.errored;
        total.issues += result.issues;
        total.setup_failed |= result.setup_failed;
        total.cache_hits += result.cache_hits;
    }

    by_name
        .into_iter()
        .map(|(name, total)| {
            json!({
                "name": name,
                "runs": total.runs,
                "errored": total.errored,
                "issues": total.issues,
                "setup_failed": total.setup_failed,
                "cache_hits": total.cache_hits,
            })
        })
        .collect()
}

// A plugin that isn't built into Qlty can have a private name, so those become "custom".
fn reportable_plugins(names: &[String]) -> BTreeSet<&str> {
    let built_in = DefaultSource::plugin_names();

    names
        .iter()
        .map(|name| reportable_plugin(name, &built_in))
        .collect()
}

fn reportable_plugin<'a>(name: &'a str, built_in: &BTreeSet<String>) -> &'a str {
    if built_in.contains(name) {
        name
    } else {
        "custom"
    }
}

fn anonymous_id() -> Result<String> {
    let mac_option = get_mac_address()?;
    match mac_option {
        Some(mac) => Ok(format!("{:x}", md5::compute(mac.bytes()))),
        None => Err(anyhow::anyhow!("MAC address not available")),
    }
}

#[cfg(test)]
mod test {
    use super::*;

    fn telemetry(trigger: Option<Trigger>) -> Telemetry {
        Telemetry::new("qlty check", Instant::now(), None, trigger)
    }

    #[test]
    fn events_say_whether_they_come_from_a_container() {
        let properties = telemetry(None).basic_properties();

        assert_eq!(
            properties["Container"],
            environment::in_container().to_string()
        );
    }

    #[test]
    fn error_event_has_the_trigger() {
        let properties = telemetry(Some(Trigger::Agent)).error_properties(&CommandError::Lint);

        assert_eq!(properties["Trigger"], "Agent");
    }

    #[test]
    fn error_event_leaves_out_the_message() {
        let error = CommandError::InvalidOptions {
            message: "path 'src/secret.rs' does not exist".to_owned(),
        };

        let properties = telemetry(None).error_properties(&error);

        assert_eq!(properties["Error"], "Invalid options");
        assert!(!properties.to_string().contains("secret"));
    }

    #[test]
    fn success_event_has_the_trigger() {
        let properties =
            telemetry(Some(Trigger::PreCommit)).success_properties(&CommandSuccess::default());

        assert_eq!(properties["Trigger"], "PreCommit");
    }

    #[test]
    fn errors_level_sends_no_usage() {
        assert!(!TelemetryLevel::Errors.sends_usage());
    }

    #[test]
    fn created_config_lists_its_plugins() {
        let mut properties = json!({});
        let usage = Usage {
            init_result: Some(InitResult::Created {
                plugins: vec!["eslint".to_owned()],
            }),
            ..Default::default()
        };

        add_usage(&mut properties, &usage);

        assert_eq!(
            properties,
            json!({ "Init Result": "created", "Init Plugins": ["eslint"] })
        );
    }

    #[test]
    fn plugin_results_combine_custom_plugins() {
        let result = |name: &str, setup_failed| PluginResult {
            name: name.to_string(),
            runs: 2,
            errored: 1,
            issues: 3,
            setup_failed,
            cache_hits: 4,
        };
        let results = [
            result("acme-internal", true),
            result("acme-other", false),
            result("eslint", false),
        ];

        assert_eq!(
            plugin_results_json(&results),
            json!([
                {
                    "name": "custom",
                    "runs": 4,
                    "errored": 2,
                    "issues": 6,
                    "setup_failed": true,
                    "cache_hits": 8
                },
                {
                    "name": "eslint",
                    "runs": 2,
                    "errored": 1,
                    "issues": 3,
                    "setup_failed": false,
                    "cache_hits": 4
                }
            ])
        );
    }

    #[test]
    fn events_have_the_saved_install_id() {
        let directory = tempfile::tempdir().unwrap();
        let mut properties = json!({});

        add_install_id(&mut properties, Ok(directory.path().to_path_buf()));

        let saved = std::fs::read_to_string(directory.path().join("install_id")).unwrap();
        assert_eq!(properties, json!({ "Install ID": saved }));
    }

    #[test]
    fn events_without_an_install_id_are_still_sent() {
        let mut properties = json!({ "Subcommand": "check" });

        add_install_id(&mut properties, Err(anyhow::anyhow!("no home directory")));

        assert_eq!(properties, json!({ "Subcommand": "check" }));
    }

    #[test]
    fn plugins_that_are_not_built_in_are_custom() {
        let names = ["eslint", "acme-internal", "acme-other"].map(String::from);

        assert_eq!(
            reportable_plugins(&names),
            BTreeSet::from(["custom", "eslint"])
        );
    }
}
