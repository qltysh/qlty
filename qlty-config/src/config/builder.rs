use super::exclude::Exclude;
use super::{EnabledPlugin, IssueMode};
use crate::config::{Match, Set, Triage};
use crate::env::bool_var;
use crate::sources::SourcesList;
use crate::{warn_once, Library, QltyConfig, SetupError};
use crate::{workspace::Workspace, TomlMerge};
use anyhow::{anyhow, bail, Context as _, Result};
use config::{Config, File, FileFormat};
use console::style;
use qlty_types::level_from_str;
use serde::de::IntoDeserializer;
use serde_json::Value as JsonValue;
use std::collections::HashMap;
use std::fmt::Display;
use std::path::Path;
use std::sync::OnceLock;
use toml::{map::Map, Value};
use tracing::{debug, trace, warn};

const EXPECTED_CONFIG_VERSION: &str = "0";

const CLOUD_CONFIG_NAME: &str = "Qlty Cloud (the project's analysis config)";

const CLOUD_CONFIG_DESCRIPTION: &str = "the project's analysis config in Qlty Cloud";

const FILE_CONFIG_DESCRIPTION: &str = "your qlty.toml";

type CloudConfigLoader = Box<dyn Fn(&Workspace) -> Option<String> + Send + Sync>;

// A run loads one workspace, so its first answer serves every later config load.
struct CloudConfig {
    loader: OnceLock<CloudConfigLoader>,
    answer: OnceLock<Option<String>>,
}

impl CloudConfig {
    const fn new() -> Self {
        Self {
            loader: OnceLock::new(),
            answer: OnceLock::new(),
        }
    }

    fn get(&self, workspace: &Workspace) -> Option<String> {
        let loader = self.loader.get()?;
        self.answer.get_or_init(|| loader(workspace)).clone()
    }
}

static CLOUD_CONFIG: CloudConfig = CloudConfig::new();

/// Where a project's config came from. The first two names match `configSource` in Qlty
/// Cloud's analysis metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigSource {
    QltyCloud,
    Repository,
    Missing,
}

impl ConfigSource {
    pub fn name(self) -> &'static str {
        match self {
            ConfigSource::QltyCloud => "qlty_cloud",
            ConfigSource::Repository => "repository",
            ConfigSource::Missing => "none",
        }
    }

    fn of(has_cloud_config: bool, has_qlty_toml: bool) -> Self {
        match (has_cloud_config, has_qlty_toml) {
            (true, _) => ConfigSource::QltyCloud,
            (false, true) => ConfigSource::Repository,
            (false, false) => ConfigSource::Missing,
        }
    }
}

static LOADED_CONFIG_SOURCE: OnceLock<ConfigSource> = OnceLock::new();

static LOADED_PLUGINS: OnceLock<Vec<String>> = OnceLock::new();

fn enabled_plugin_names(config: &QltyConfig) -> Vec<String> {
    config
        .plugin
        .iter()
        .filter(|plugin| plugin.mode != Some(IssueMode::Disabled))
        .map(|plugin| plugin.name.clone())
        .collect()
}

pub struct Builder;

impl Builder {
    pub fn default_config() -> Result<QltyConfig> {
        Self::toml_to_config(Self::defaults_toml())
    }

    pub fn project_config(workspace: &Workspace) -> Result<QltyConfig> {
        let mut toml = Self::defaults_toml();
        let qlty_toml = Self::qlty_config_toml(workspace)?;
        toml = Self::merge(toml, qlty_toml)?;
        Self::build_config(toml)
    }

    pub fn sources_config(workspace: &Workspace) -> Result<QltyConfig> {
        let mut toml = Self::defaults_toml();
        toml = Self::merge(toml, Self::qlty_config_toml(workspace)?)?;

        if let Ok(sources_config) = Self::extract_sources(toml) {
            Self::build_config(sources_config)
        } else {
            Ok(Self::default_config()?)
        }
    }

    pub fn full_config_for_workspace(workspace: &Workspace) -> Result<QltyConfig> {
        let config = Self::full_config(
            workspace.sources_list()?.toml()?,
            Self::qlty_config_toml(workspace)?,
        )?;
        LOADED_PLUGINS.get_or_init(|| enabled_plugin_names(&config));
        Ok(config)
    }

    /// The plugins enabled in the first full config this process loaded, or `None` if it
    /// loaded none. Never loads a config itself.
    pub fn loaded_plugins() -> Option<&'static [String]> {
        LOADED_PLUGINS.get().map(Vec::as_slice)
    }

    /// Where this process first looked for the project's config and what it found, or `None`
    /// if it never looked. Never makes a request.
    pub fn loaded_config_source() -> Option<ConfigSource> {
        LOADED_CONFIG_SOURCE.get().copied()
    }

    /// Finds the project's config, and remembers the first answer for `loaded_config_source`.
    pub fn find_config(workspace: &Workspace) -> Result<ConfigSource> {
        let source = ConfigSource::of(
            Self::has_cloud_config(workspace),
            workspace.config_exists()?,
        );
        LOADED_CONFIG_SOURCE.get_or_init(|| source);
        Ok(source)
    }

    pub fn set_cloud_config_loader(
        loader: impl Fn(&Workspace) -> Option<String> + Send + Sync + 'static,
    ) {
        CLOUD_CONFIG.loader.set(Box::new(loader)).ok();
    }

    pub fn has_cloud_config(workspace: &Workspace) -> bool {
        CLOUD_CONFIG.get(workspace).is_some()
    }

    pub fn config_description(workspace: &Workspace) -> &'static str {
        if Self::has_cloud_config(workspace) {
            CLOUD_CONFIG_DESCRIPTION
        } else {
            FILE_CONFIG_DESCRIPTION
        }
    }

    pub fn validate_toml(name: impl Display, toml: Value) -> Result<()> {
        Self::parse_toml_as_config(toml).with_context(|| {
            format!("This TOML configuration file is not valid to Qlty: {name}")
        })?;
        Ok(())
    }

    fn defaults_toml() -> Value {
        include_str!("../../default.toml").parse::<Value>().unwrap()
    }

    fn extract_sources(mut toml: Value) -> Result<Value> {
        let mut new_toml = Value::Table(Default::default());

        {
            let source = toml.get_mut("source");
            if let Some(source) = source {
                if let Some(source_array) = source.as_array() {
                    if !source_array.is_empty() {
                        // should be a safe unwrap()
                        let new_table = new_toml.as_table_mut().unwrap();
                        let mut new_source_array = vec![];

                        for source in source_array {
                            new_source_array.push(source.clone());
                        }

                        new_table.insert("source".to_string(), Value::Array(new_source_array));
                    }
                }
            }
        }

        if new_toml.get("source").is_none() {
            bail!("No sources found");
        }

        Ok(new_toml)
    }

    fn merge(left: Value, right: Value) -> Result<Value> {
        if let Some(value) = left.get("config_version") {
            Self::validate_config_version(value)?;
        }

        if let Some(value) = right.get("config_version") {
            Self::validate_config_version(value)?;
        }

        Ok(TomlMerge::merge(left, right).unwrap())
    }

    fn validate_config_version(value: &Value) -> Result<()> {
        let config_version = value.as_str().expect("config_version is not a string");

        if config_version != EXPECTED_CONFIG_VERSION {
            bail!(SetupError::InvalidConfig(format!(
                "Config version mismatch. Expected {}, found {}",
                EXPECTED_CONFIG_VERSION, config_version
            )));
        }

        Ok(())
    }

    fn build_config(toml: Value) -> Result<QltyConfig> {
        let config = Self::toml_to_config(toml)?;
        config.validate_cli_version()?;
        Ok(config)
    }

    fn qlty_config_toml(workspace: &Workspace) -> Result<Value> {
        Self::find_config(workspace)?;
        Self::qlty_config_toml_with(workspace, &CLOUD_CONFIG)
    }

    fn qlty_config_toml_with(workspace: &Workspace, cloud_config: &CloudConfig) -> Result<Value> {
        let path = workspace.library().unwrap().qlty_config_path();
        let cloud_config = cloud_config.get(workspace);
        if cloud_config.is_none() && !path.exists() {
            bail!(SetupError::NotSetUp(
                "No qlty config file found. Try running `qlty init`".to_string()
            ));
        }
        Self::parse_qlty_config_toml(&path, cloud_config)
    }

    fn parse_qlty_config_toml(path: &Path, cloud_config: Option<String>) -> Result<Value> {
        let (contents_string, name, description) = match cloud_config {
            Some(cloud_config) => (
                cloud_config,
                CLOUD_CONFIG_NAME.to_string(),
                CLOUD_CONFIG_DESCRIPTION,
            ),
            None => (
                std::fs::read_to_string(path)?,
                path.display().to_string(),
                FILE_CONFIG_DESCRIPTION,
            ),
        };
        let toml_value = contents_string.parse::<Value>().with_context(|| {
            SetupError::InvalidConfig(format!("Failed to parse qlty config file at: {name}"))
        })?;
        Self::validate_toml(&name, toml_value.clone()).with_context(|| {
            SetupError::InvalidConfig(format!(
                "There was an error reading {description}.\n\n\
                 Please make sure you are using the latest version of the CLI with `qlty upgrade`.\n\n\
                 For more information, please visit: https://docs.qlty.sh/qlty-toml"
            ))
        })?;
        Ok(toml_value)
    }

    fn insert_ignores_from_exclude_patterns(config: &mut QltyConfig) {
        let mut all_exclude_patterns = config.exclude_patterns.clone();

        if !config.ignore_patterns.is_empty() {
            warn_once(&format!(
                "{} The `{}` field in qlty.toml is deprecated. Please use `{}` instead.",
                style("WARNING:").bold().yellow(),
                style("ignore_patterns").bold(),
                style("exclude_patterns").bold()
            ));
            all_exclude_patterns.extend(config.ignore_patterns.clone());
        }

        if !config.ignore.is_empty() {
            warn_once(&format!(
                "{} The `{}` field in qlty.toml is deprecated. Please use `{}` or `{}` instead.",
                style("WARNING:").bold().yellow(),
                style("[[ignore]]").bold(),
                style("[[exclude]]").bold(),
                style("exclude_patterns").bold()
            ));

            for ignore in &config.ignore {
                if ignore.file_patterns.is_empty() {
                    warn_once(&format!(
                        "{} The use of `{}` field in qlty.toml without {} is no longer supported. Skipping ignore without file_patterns.",
                        style("WARNING:").bold().yellow(),
                        style("[[ignore]]").bold(),
                        style("file_patterns").bold()
                    ));
                    continue;
                }

                if !ignore.file_patterns.is_empty()
                    && ignore.plugins.is_empty()
                    && ignore.rules.is_empty()
                    && ignore.levels.is_empty()
                {
                    debug!(
                        "Adding ignore with only file patterns to exclude patterns, ignore: {:#?}",
                        ignore
                    );
                    all_exclude_patterns.extend(ignore.file_patterns.clone());
                } else if !ignore.file_patterns.is_empty()
                    && !ignore.plugins.is_empty()
                    && ignore.rules.is_empty()
                    && ignore.levels.is_empty()
                {
                    debug!(
                        "Adding ignore with only file patterns and plugins to exclude, ignore: {:#?}",
                        ignore
                    );

                    config.exclude.push(Exclude {
                        file_patterns: ignore.file_patterns.clone(),
                        plugins: ignore.plugins.clone(),
                        ..Default::default()
                    });
                } else {
                    debug!(
                        "Adding ignore with more than file patterns and plugins to triage, ignore: {:#?}",
                        ignore
                    );

                    config.triage.push(Triage {
                        r#match: Match {
                            file_patterns: ignore.file_patterns.clone(),
                            plugins: ignore.plugins.clone(),
                            rules: ignore.rules.clone(),
                            levels: ignore
                                .levels
                                .iter()
                                .map(|level| level_from_str(level))
                                .collect(),
                            ..Default::default()
                        },
                        set: Set {
                            ignored: true,
                            ..Default::default()
                        },
                    })
                }
            }
        }

        if !all_exclude_patterns.is_empty() {
            config.exclude_patterns = all_exclude_patterns.clone();

            match config.coverage.ignores {
                Some(_) => {
                    config
                        .coverage
                        .ignores
                        .as_mut()
                        .unwrap()
                        .extend(all_exclude_patterns);
                }
                None => {
                    config.coverage.ignores = Some(all_exclude_patterns);
                }
            }
        }
    }

    pub fn toml_to_config(mut toml: Value) -> Result<QltyConfig> {
        Self::overlay_driver_fields_into_versions(&mut toml)?;
        let mut config: QltyConfig = Self::parse_toml_as_config(toml)?;
        Self::insert_ignores_from_exclude_patterns(&mut config);
        let config = Self::post_process_config(config);

        trace!("Config: {:#?}", config);
        config
    }

    // Driver fields set outside the version array (e.g. a user's prepare_script in
    // qlty.toml) would otherwise be lost when the planner replaces the driver with
    // the version-matched entry, so they are merged into every versioned entry here.
    fn overlay_driver_fields_into_versions(toml: &mut Value) -> Result<()> {
        let Some(definitions) = toml
            .get_mut("plugins")
            .and_then(|plugins| plugins.get_mut("definitions"))
            .and_then(|definitions| definitions.as_table_mut())
        else {
            return Ok(());
        };

        for (plugin_name, definition) in definitions.iter_mut() {
            let Some(drivers) = definition
                .get_mut("drivers")
                .and_then(|drivers| drivers.as_table_mut())
            else {
                continue;
            };

            for (driver_name, driver) in drivers.iter_mut() {
                let Some(driver_table) = driver.as_table_mut() else {
                    continue;
                };

                if !driver_table.get("version").is_some_and(Value::is_array) {
                    continue;
                }

                let overlay: Map<String, Value> = driver_table
                    .iter()
                    .filter(|(key, _)| {
                        key.as_str() != "version" && key.as_str() != "version_matcher"
                    })
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect();

                if overlay.is_empty() {
                    continue;
                }

                let Some(versions) = driver_table
                    .get_mut("version")
                    .and_then(|versions| versions.as_array_mut())
                else {
                    continue;
                };

                for versioned_driver in versions.iter_mut() {
                    if versioned_driver.is_table() {
                        *versioned_driver = TomlMerge::merge(
                            versioned_driver.clone(),
                            Value::Table(overlay.clone()),
                        )
                        .map_err(|error| anyhow!("{error}"))
                        .with_context(|| {
                            format!(
                                "Failed to merge driver configuration into the versioned definitions of driver '{driver_name}' for plugin '{plugin_name}'"
                            )
                        })?;
                    }
                }
            }
        }

        Ok(())
    }

    fn parse_toml_as_config(toml: Value) -> Result<QltyConfig> {
        let config = Self::toml_to_config_source(toml)?;
        Self::warn_on_unexpected_config(&config);

        config
            .try_deserialize()
            .context("Invalid TOML configuration")
    }

    pub(crate) fn parse_toml_as_config_without_warnings(toml: Value) -> Result<QltyConfig> {
        Self::toml_to_config_source(toml)?
            .try_deserialize()
            .context("Invalid TOML configuration")
    }

    fn toml_to_config_source(toml: Value) -> Result<Config> {
        let yaml = serde_yaml::to_string(&toml).unwrap();
        let file = File::from_str(&yaml, FileFormat::Yaml);
        Ok(Config::builder().add_source(file).build()?)
    }

    fn warn_on_unexpected_config(config: &Config) {
        if bool_var("QLTY_DISABLE_CONFIG_VALIDATION").unwrap_or(false) {
            return;
        }

        let json_value: JsonValue = match config.clone().try_deserialize() {
            Ok(value) => value,
            Err(error) => {
                debug!(
                    "Skipping unexpected config warning; unable to deserialize config: {}",
                    error
                );
                return;
            }
        };

        let warning_result: std::result::Result<QltyConfig, _> = serde_ignored::deserialize(
            json_value.into_deserializer(),
            |path| {
                let path = path.to_string();
                let warning_message = format!(
                    "{} The `{}` entry in qlty.toml is not part of the supported configuration and will be ignored.",
                    style("WARNING:").bold().yellow(),
                    style(path).bold()
                );
                warn_once(&warning_message);
            },
        );

        if let Err(error) = warning_result {
            trace!("Failed to inspect unexpected config entries: {}", error);
        }
    }

    fn post_process_config(config: QltyConfig) -> Result<QltyConfig> {
        let mut config = config.clone();
        config.plugin = compute_unique_merged_enabled_plugins(&config.plugin);

        for enabled_plugin in &mut config.plugin {
            enabled_plugin.validate().with_context(|| {
                SetupError::InvalidConfig(format!(
                    "Configuration error for plugin '{}'",
                    enabled_plugin.name
                ))
            })?;
            let plugin_definition = config
                .plugins
                .definitions
                .get(&enabled_plugin.name)
                .ok_or_else(|| {
                    SetupError::InvalidConfig(format!(
                        "Plugin definition not found for {}",
                        &enabled_plugin.name
                    ))
                })?;

            if enabled_plugin.version == "latest" {
                let latest_version = plugin_definition.latest_version.as_ref().ok_or(anyhow!(
                    "The enabled plugin version is \"latest\", but the latest version is unknown: {}",
                    &enabled_plugin.name
                ))?;

                enabled_plugin.version = latest_version.clone();
            } else if enabled_plugin.version == "known_good" {
                let known_good_version =
                    plugin_definition
                        .known_good_version
                        .as_ref()
                        .ok_or(anyhow!(
                            "The enabled plugin version is \"known_good\", but the known good version is unknown: {}",
                            &enabled_plugin.name
                        ))?;

                enabled_plugin.version = known_good_version.clone();
            }
        }

        Ok(config)
    }

    pub fn full_config_from_toml_str(
        qlty_toml_str: &String,
        library: &Library,
    ) -> Result<QltyConfig> {
        let sources = Self::sources_list_from_qlty_toml(qlty_toml_str, library)?.toml()?;
        let qlty_config = Self::qlty_config_from_toml_string(qlty_toml_str)?;
        Self::full_config(sources, qlty_config)
    }

    fn full_config(sources: Value, qlty_config: Value) -> Result<QltyConfig> {
        let mut toml = Self::defaults_toml();
        toml = Self::merge(toml, sources)?;
        toml = Self::merge(toml, qlty_config)?;
        Self::build_config(toml)
    }

    pub fn sources_list_from_qlty_toml(
        qlty_toml_str: &String,
        library: &Library,
    ) -> Result<SourcesList> {
        Builder::sources_config_from_toml(qlty_toml_str)?.sources_list(library)
    }

    fn sources_config_from_toml(qlty_toml_str: &String) -> Result<QltyConfig> {
        let mut toml = Self::defaults_toml();
        toml = Self::merge(toml, Self::qlty_config_from_toml_string(qlty_toml_str)?)?;

        if let Ok(sources_config) = Self::extract_sources(toml) {
            Self::build_config(sources_config)
        } else {
            Ok(Self::default_config()?)
        }
    }

    fn qlty_config_from_toml_string(toml: &String) -> Result<Value> {
        let toml_value = toml
            .parse::<Value>()
            .with_context(|| format!("Failed to parse qlty config from input string: {}", &toml))?;

        Ok(toml_value)
    }
}

fn prioritize_new_array<T: Clone>(existing: &[T], new: &[T]) -> Vec<T> {
    if !new.is_empty() {
        new.to_vec()
    } else {
        existing.to_vec()
    }
}

fn merge_enabled_plugins(existing: &EnabledPlugin, new: &EnabledPlugin) -> EnabledPlugin {
    debug!(
        "Merging enabled plugins: existing: {:?}, new: {:?}",
        existing, new
    );

    let version = if existing.version != new.version {
        if existing.version == "known_good" {
            warn!(
                "The existing plugin version is 'known_good', using the new plugin version: {}",
                new.version
            );
            new.version.clone()
        } else if new.version == "known_good" {
            warn!(
                "The new plugin version is 'known_good', using the existing plugin version: {}",
                existing.version
            );
            existing.version.clone()
        } else {
            warn!(
                "Merging enabled plugins with different versions: {} and {}, using {}.",
                existing.version, new.version, new.version
            );

            new.version.clone()
        }
    } else {
        new.version.clone()
    };

    if existing.mode.is_some() && new.mode.is_some() && existing.mode != new.mode {
        warn!(
            "Merging enabled plugins with different modes: {:?} and {:?}, using {:?}.",
            existing.mode, new.mode, new.mode
        );
    }

    // Merge the modes, prioritizing the new plugin's mode if it exists.
    let merged_mode = new.mode.unwrap_or(existing.mode.unwrap_or_default());

    EnabledPlugin {
        name: existing.name.clone(),
        prefix: existing.prefix.clone(),
        mode: Some(merged_mode),
        version,
        skip_upstream: new.skip_upstream.or(existing.skip_upstream),
        allow_unverified_download: new
            .allow_unverified_download
            .or(existing.allow_unverified_download),
        package_file: new.package_file.clone().or(existing.package_file.clone()),
        triggers: prioritize_new_array(&existing.triggers, &new.triggers),
        fetch: prioritize_new_array(&existing.fetch, &new.fetch),
        package_filters: prioritize_new_array(&existing.package_filters, &new.package_filters),
        affects_cache: prioritize_new_array(&existing.affects_cache, &new.affects_cache),
        extra_packages: prioritize_new_array(&existing.extra_packages, &new.extra_packages),
        drivers: prioritize_new_array(&existing.drivers, &new.drivers),
        config_files: prioritize_new_array(&existing.config_files, &new.config_files),
    }
}

fn compute_unique_merged_enabled_plugins(plugins: &[EnabledPlugin]) -> Vec<EnabledPlugin> {
    let mut merged_unique_enabled_plugins: HashMap<(String, String), EnabledPlugin> =
        HashMap::new();

    for plugin in plugins.iter() {
        let key = (
            plugin.name.clone(),
            plugin.prefix.clone().unwrap_or_default(),
        );
        if let Some(existing_enabled_plugin) = merged_unique_enabled_plugins.get(&key) {
            let merged_plugin = merge_enabled_plugins(existing_enabled_plugin, plugin);
            merged_unique_enabled_plugins.insert(key, merged_plugin);
        } else {
            merged_unique_enabled_plugins.insert(key, plugin.clone());
        }
    }
    let mut plugins: Vec<EnabledPlugin> = merged_unique_enabled_plugins.into_values().collect();
    sort_enabled_plugins(&mut plugins);
    plugins
}

// sort the plugins by name, prefix, and version for consistency
fn sort_enabled_plugins(plugins: &mut [EnabledPlugin]) {
    plugins.sort_by(|a, b| {
        let name_cmp = a.name.cmp(&b.name);
        if name_cmp != std::cmp::Ordering::Equal {
            return name_cmp;
        }
        let prefix_cmp = a.prefix.cmp(&b.prefix);
        if prefix_cmp != std::cmp::Ordering::Equal {
            return prefix_cmp;
        }
        a.version.cmp(&b.version)
    });
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::config::{CheckTrigger, ExtraPackage, IssueMode, PluginFetch};
    use crate::warning_tracker::{clear_warnings, collected_warnings};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
    use toml::{toml, Value::Table};

    static WARNINGS_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

    struct WarningTestContext {
        _lock: MutexGuard<'static, ()>,
    }

    impl WarningTestContext {
        fn new() -> Self {
            let lock = WARNINGS_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            clear_warnings();
            WarningTestContext { _lock: lock }
        }
    }

    impl Drop for WarningTestContext {
        fn drop(&mut self) {
            clear_warnings();
        }
    }

    #[test]
    fn config_source_prefers_qlty_cloud() {
        assert_eq!(ConfigSource::of(true, true), ConfigSource::QltyCloud);
    }

    #[test]
    fn config_source_from_the_repository() {
        assert_eq!(ConfigSource::of(false, true), ConfigSource::Repository);
    }

    #[test]
    fn config_source_when_there_is_no_config() {
        assert_eq!(ConfigSource::of(false, false), ConfigSource::Missing);
    }

    #[test]
    fn loading_a_config_records_its_source_and_plugins() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::for_root(dir.path()).unwrap();
        let config_path = workspace.config_path().unwrap();
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        std::fs::write(config_path, "config_version = \"0\"\n").unwrap();

        workspace.config().unwrap();

        assert!(Builder::loaded_config_source().is_some());
        assert!(Builder::loaded_plugins().is_some());
    }

    #[test]
    fn enabled_plugin_names_leave_out_disabled_plugins() {
        let config = QltyConfig {
            plugin: vec![
                EnabledPlugin {
                    name: "eslint".to_string(),
                    ..Default::default()
                },
                EnabledPlugin {
                    name: "rubocop".to_string(),
                    mode: Some(IssueMode::Disabled),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        assert_eq!(enabled_plugin_names(&config), ["eslint"]);
    }

    fn counting_cloud_config(calls: Arc<AtomicUsize>) -> CloudConfig {
        let cloud_config = CloudConfig::new();
        cloud_config
            .loader
            .set(Box::new(move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Some("exclude_patterns = [\"from-cloud/**\"]\n".to_string())
            }))
            .ok();
        cloud_config
    }

    #[test]
    fn test_cloud_config_is_used_without_a_qlty_toml() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::for_root(dir.path()).unwrap();
        let cloud_config = counting_cloud_config(Arc::new(AtomicUsize::new(0)));

        let toml = Builder::qlty_config_toml_with(&workspace, &cloud_config).unwrap();

        assert_eq!(toml, toml! { exclude_patterns = ["from-cloud/**"] }.into());
    }

    #[test]
    fn test_cloud_config_without_a_qlty_toml_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::for_root(dir.path()).unwrap();
        let cloud_config = counting_cloud_config(Arc::new(AtomicUsize::new(0)));

        Builder::qlty_config_toml_with(&workspace, &cloud_config).unwrap();

        assert!(!dir.path().join(".qlty").exists());
    }

    #[test]
    fn test_no_qlty_toml_and_no_cloud_config() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::for_root(dir.path()).unwrap();

        let err = Builder::qlty_config_toml_with(&workspace, &CloudConfig::new()).unwrap_err();

        assert_eq!(
            err.to_string(),
            "No qlty config file found. Try running `qlty init`"
        );
    }

    #[test]
    fn test_cloud_config_is_requested_once_per_run() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".qlty")).unwrap();
        std::fs::write(dir.path().join(".qlty/qlty.toml"), "").unwrap();
        let workspace = Workspace::for_root(dir.path()).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let cloud_config = counting_cloud_config(calls.clone());

        Builder::qlty_config_toml_with(&workspace, &cloud_config).unwrap();
        let toml = Builder::qlty_config_toml_with(&workspace, &cloud_config).unwrap();

        assert_eq!(toml, toml! { exclude_patterns = ["from-cloud/**"] }.into());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn test_cloud_config_is_used_without_reading_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("qlty.toml");
        std::fs::write(&path, [0xff, 0xfe]).unwrap();

        let toml = Builder::parse_qlty_config_toml(
            &path,
            Some("exclude_patterns = [\"from-cloud/**\"]\n".to_string()),
        )
        .unwrap();

        assert_eq!(toml, toml! { exclude_patterns = ["from-cloud/**"] }.into());
    }

    #[test]
    fn test_file_is_used_without_a_cloud_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("qlty.toml");
        std::fs::write(&path, "exclude_patterns = [\"from-file/**\"]\n").unwrap();

        let toml = Builder::parse_qlty_config_toml(&path, None).unwrap();

        assert_eq!(toml, toml! { exclude_patterns = ["from-file/**"] }.into());
    }

    #[test]
    fn test_cloud_config_validation_error_names_qlty_cloud() {
        let err = Builder::parse_qlty_config_toml(
            Path::new(".qlty/qlty.toml"),
            Some("exclude_patterns = 1".to_string()),
        )
        .unwrap_err();

        assert_eq!(
            err.to_string().lines().next().unwrap(),
            "There was an error reading the project's analysis config in Qlty Cloud."
        );
    }

    #[test]
    fn test_cloud_config_parse_error_names_qlty_cloud() {
        let err = Builder::parse_qlty_config_toml(
            Path::new(".qlty/qlty.toml"),
            Some("exclude_patterns = [".to_string()),
        )
        .unwrap_err();

        assert_eq!(
            err.to_string(),
            "Failed to parse qlty config file at: Qlty Cloud (the project's analysis config)"
        );
    }

    #[test]
    fn test_extract_sources_with_only_source() {
        let input = toml! {
            random_key = "random value to be filtered out"

            [[source]]
            key2 = "value2"
            key3 = "value3"
        };

        let expected_output = toml! {
            [[source]]
            key2 = "value2"
            key3 = "value3"
        };

        let result = Builder::extract_sources(Table(input)).unwrap();
        assert_eq!(result, Table(expected_output));
    }

    #[test]
    fn test_extract_sources_with_no_sources() {
        let input = toml! {
            random_key = "random value to be filtered out"
        };

        let result = Builder::extract_sources(Table(input));
        assert!(result.is_err());
    }

    #[test]
    fn test_stringified_booleans_are_parsed() {
        let _ctx = WarningTestContext::new();

        let invalid_config = toml! {
            config_version = "0"

            [plugins.definitions.rubocop]
            runtime = "ruby"

            [smells.boolean_logic]
            enabled = "false"
        };

        let result = Builder::toml_to_config(Table(invalid_config));
        assert!(result.is_ok());

        let warnings = collected_warnings();
        assert!(warnings.is_empty(), "Unexpected warnings: {:?}", warnings);
    }

    fn plugin_allowing_unverified_download() -> toml::Value {
        Table(toml! {
            config_version = "0"

            [[plugin]]
            name = "terraform"
            version = "1.5.7"
            allow_unverified_download = true

            [plugins.definitions.terraform]
            downloads = ["terraform"]
        })
    }

    #[test]
    fn test_allow_unverified_download_loads_from_toml() {
        let config = Builder::toml_to_config(plugin_allowing_unverified_download()).unwrap();

        assert_eq!(config.plugin[0].allow_unverified_download, Some(true));
    }

    #[test]
    fn test_allow_unverified_download_emits_no_warning() {
        let _ctx = WarningTestContext::new();

        Builder::toml_to_config(plugin_allowing_unverified_download()).unwrap();

        assert_eq!(collected_warnings(), Vec::<String>::new());
    }

    #[test]
    fn test_unknown_download_checksum_platform_is_rejected() {
        let config: toml::Table = toml::from_str(
            r#"
            config_version = "0"

            [[plugins.downloads.terraform.system]]
            cpu = "aarch64"
            os = "macos"
            url = "https://example.com/terraform"

            [plugins.downloads.terraform.sha256."1.16.0"]
            darwin_arm64 = "0000000000000000000000000000000000000000000000000000000000000000"
            "#,
        )
        .unwrap();

        assert!(Builder::toml_to_config(Table(config)).is_err());
    }

    #[test]
    fn test_unknown_fields_emit_warning() {
        let _ctx = WarningTestContext::new();

        let invalid_config = toml! {
            config_version = "0"
            unexpected_key = "value"

            [plugins.definitions.rubocop]
            runtime = "ruby"
        };

        let result = Builder::toml_to_config(Table(invalid_config));
        assert!(result.is_ok());

        let warnings = collected_warnings();
        assert!(warnings
            .iter()
            .any(|warning| warning.contains("unexpected_key")));
    }

    #[test]
    fn test_valid_config_no_warnings() {
        let _ctx = WarningTestContext::new();

        let valid_config = toml! {
            config_version = "0"

            [[plugin]]
            name = "rubocop"
            version = "1.56.3"

            [plugins.definitions.rubocop]
            runtime = "ruby"
        };

        let result = Builder::toml_to_config(Table(valid_config));
        assert!(result.is_ok());

        let warnings = collected_warnings();
        assert!(warnings.is_empty(), "Unexpected warnings: {:?}", warnings);
    }

    #[test]
    fn test_unknown_nested_field_emit_warning() {
        let _ctx = WarningTestContext::new();

        let invalid_config = toml! {
            config_version = "0"

            [coverage]
            unexpected_nested = true

            [plugins.definitions.rubocop]
            runtime = "ruby"
        };

        let result = Builder::toml_to_config(Table(invalid_config));
        assert!(result.is_ok());

        let warnings = collected_warnings();
        assert!(warnings
            .iter()
            .any(|warning| warning.contains("coverage.unexpected_nested")));
    }

    #[test]
    fn test_validate_plugin_with_mutually_exclusive_options() {
        let invalid_config = toml! {
            config_version = "0"

            [[plugin]]
            name = "rubocop"
            version = "1.56.3"
            extra_packages = ["rubocop-factory_bot@2.25.1"]
            package_file = "Gemfile"

            [plugins.definitions.rubocop]
            runtime = "ruby"
        };

        let result = Builder::toml_to_config(Table(invalid_config));
        assert!(result.is_err());

        let error = result.unwrap_err();
        let error_chain = error
            .chain()
            .map(|e| e.to_string())
            .collect::<Vec<_>>()
            .join(" ");

        assert!(error_chain.contains("rubocop"));
        assert!(error_chain.contains("package_file"));
        assert!(error_chain.contains("extra_packages"));
        assert!(error_chain.contains("mutually exclusive"));
    }

    #[test]
    fn test_validate_plugin_with_package_file_only() {
        let valid_config = toml! {
            config_version = "0"

            [[plugin]]
            name = "rubocop"
            version = "1.56.3"
            package_file = "Gemfile"

            [plugins.definitions.rubocop]
            runtime = "ruby"
        };

        let result = Builder::toml_to_config(Table(valid_config));
        assert!(result.is_ok());
    }

    #[test]
    fn test_validate_plugin_with_extra_packages_only() {
        let valid_config = toml! {
            config_version = "0"

            [[plugin]]
            name = "rubocop"
            version = "1.56.3"
            extra_packages = ["rubocop-factory_bot@2.25.1"]

            [plugins.definitions.rubocop]
            runtime = "ruby"
        };

        let result = Builder::toml_to_config(Table(valid_config));
        assert!(result.is_ok());
    }

    #[test]
    fn test_validate_plugin_with_package_filters_but_no_package_file() {
        let invalid_config = toml! {
            config_version = "0"

            [[plugin]]
            name = "rubocop"
            version = "1.56.3"
            package_filters = ["some-filter"]

            [plugins.definitions.rubocop]
            runtime = "ruby"
        };

        let result = Builder::toml_to_config(Table(invalid_config));
        assert!(result.is_err());

        let error = result.unwrap_err();
        let error_chain = error
            .chain()
            .map(|e| e.to_string())
            .collect::<Vec<_>>()
            .join(" ");

        assert!(error_chain.contains("rubocop"));
        assert!(error_chain.contains("package_filters"));
        assert!(error_chain.contains("package_file"));
        assert!(error_chain.contains("requires"));
    }

    #[test]
    fn test_validate_plugin_with_package_filters_and_package_file() {
        let valid_config = toml! {
            config_version = "0"

            [[plugin]]
            name = "rubocop"
            version = "1.56.3"
            package_file = "Gemfile"
            package_filters = ["some-filter"]

            [plugins.definitions.rubocop]
            runtime = "ruby"
        };

        let result = Builder::toml_to_config(Table(valid_config));
        assert!(result.is_ok());
    }

    #[test]
    fn test_merge_enabled_plugins() {
        let existing = EnabledPlugin {
            name: "test".to_string(),
            prefix: Some("prefix1".to_string()),
            mode: Some(IssueMode::Block),
            version: "1.0.0".to_string(),
            triggers: vec![CheckTrigger::Manual],
            skip_upstream: Some(true),
            allow_unverified_download: Some(true),
            package_file: Some("package1".to_string()),
            fetch: vec![PluginFetch {
                url: "url1".to_string(),
                path: "path1".to_string(),
            }],
            package_filters: vec!["filter1".to_string()],
            affects_cache: vec!["cache1".to_string()],
            extra_packages: vec![ExtraPackage {
                name: "pkg1".to_string(),
                version: "1.0.0".to_string(),
            }],
            drivers: vec!["driver1".to_string()],
            config_files: vec![PathBuf::from("config1")],
        };

        let new = EnabledPlugin {
            name: "test".to_string(),
            prefix: Some("prefix2".to_string()),
            mode: Some(IssueMode::Disabled),
            version: "2.0.0".to_string(),
            triggers: vec![CheckTrigger::PreCommit],
            skip_upstream: Some(false),
            allow_unverified_download: Some(false),
            package_file: Some("package2".to_string()),
            fetch: vec![PluginFetch {
                url: "url2".to_string(),
                path: "path2".to_string(),
            }],
            package_filters: vec!["filter2".to_string()],
            affects_cache: vec!["cache2".to_string()],
            extra_packages: vec![ExtraPackage {
                name: "pkg2".to_string(),
                version: "2.0.0".to_string(),
            }],
            drivers: vec!["driver2".to_string()],
            config_files: vec![PathBuf::from("config2")],
        };

        let merged = merge_enabled_plugins(&existing, &new);

        assert_eq!(merged.name, "test");
        assert_eq!(merged.prefix, Some("prefix1".to_string()));
        assert_eq!(merged.mode, Some(IssueMode::Disabled));
        assert_eq!(merged.version, "2.0.0");
        assert_eq!(merged.triggers, vec![CheckTrigger::PreCommit]);
        assert_eq!(merged.skip_upstream, Some(false));
        assert_eq!(merged.allow_unverified_download, Some(false));
        assert_eq!(merged.package_file, Some("package2".to_string()));
        assert_eq!(merged.fetch.len(), 1);
        assert_eq!(merged.package_filters, vec!["filter2"]);
        assert_eq!(merged.affects_cache.len(), 1);
        assert_eq!(merged.extra_packages.len(), 1);
        assert_eq!(merged.drivers, vec!["driver2"]);
        assert_eq!(merged.config_files.len(), 1);
    }

    #[test]
    fn test_merge_enabled_plugins_with_default_mode() {
        let existing = EnabledPlugin {
            name: "test".to_string(),
            mode: None,
            version: "1.0.0".to_string(),
            ..Default::default()
        };

        let new = EnabledPlugin {
            name: "test".to_string(),
            mode: Some(IssueMode::Disabled),
            version: "2.0.0".to_string(),
            ..Default::default()
        };

        let merged = merge_enabled_plugins(&existing, &new);

        assert_eq!(merged.mode, Some(IssueMode::Disabled));
    }

    #[test]
    fn test_merge_enabled_plugins_existing_none_new_none() {
        let existing = EnabledPlugin {
            name: "test".to_string(),
            mode: None,
            version: "1.0.0".to_string(),
            ..Default::default()
        };

        let new = EnabledPlugin {
            name: "test".to_string(),
            mode: None,
            version: "2.0.0".to_string(),
            ..Default::default()
        };

        let merged = merge_enabled_plugins(&existing, &new);

        assert_eq!(merged.mode, Some(IssueMode::default()));
    }

    #[test]
    fn test_merge_enabled_plugins_package_file_fallback() {
        let existing = EnabledPlugin {
            name: "test".to_string(),
            package_file: None,
            version: "1.0.0".to_string(),
            ..Default::default()
        };

        let new = EnabledPlugin {
            name: "test".to_string(),
            package_file: Some("package2".to_string()),
            version: "2.0.0".to_string(),
            ..Default::default()
        };

        let merged = merge_enabled_plugins(&existing, &new);

        assert_eq!(merged.package_file, Some("package2".to_string()));
    }

    #[test]
    fn test_compute_unique_merged_enabled_plugins_no_duplicates() {
        let plugins = vec![
            EnabledPlugin {
                name: "plugin1".to_string(),
                prefix: None,
                version: "1.0.0".to_string(),
                drivers: vec!["driver1".to_string()],
                ..Default::default()
            },
            EnabledPlugin {
                name: "plugin2".to_string(),
                prefix: Some("prefix1".to_string()),
                version: "2.0.0".to_string(),
                drivers: vec!["driver2".to_string()],
                ..Default::default()
            },
        ];

        let result = compute_unique_merged_enabled_plugins(&plugins);

        assert_eq!(result.len(), 2);
    }

    #[test]
    fn test_compute_unique_merged_enabled_plugins_with_duplicates() {
        let plugins = vec![
            EnabledPlugin {
                name: "plugin1".to_string(),
                prefix: None,
                version: "1.0.0".to_string(),
                triggers: vec![CheckTrigger::Manual],
                drivers: vec!["driver1".to_string()],
                ..Default::default()
            },
            EnabledPlugin {
                name: "plugin1".to_string(),
                prefix: None,
                version: "2.0.0".to_string(),
                triggers: vec![CheckTrigger::PreCommit],
                drivers: vec!["driver2".to_string()],
                ..Default::default()
            },
        ];

        let result = compute_unique_merged_enabled_plugins(&plugins);

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].name, "plugin1");
        assert_eq!(result[0].version, "2.0.0");
        assert_eq!(result[0].triggers, vec![CheckTrigger::PreCommit]);
        assert_eq!(result[0].drivers, vec!["driver2"]);
    }

    #[test]
    fn test_compute_unique_merged_enabled_plugins_different_prefixes() {
        let plugins = vec![
            EnabledPlugin {
                name: "plugin1".to_string(),
                prefix: Some("prefix1".to_string()),
                version: "1.0.0".to_string(),
                drivers: vec!["driver1".to_string()],
                ..Default::default()
            },
            EnabledPlugin {
                name: "plugin1".to_string(),
                prefix: Some("prefix2".to_string()),
                version: "2.0.0".to_string(),
                drivers: vec!["driver2".to_string()],
                ..Default::default()
            },
        ];

        let result = compute_unique_merged_enabled_plugins(&plugins);

        assert_eq!(result.len(), 2);
        assert!(result
            .iter()
            .any(|p| p.prefix == Some("prefix1".to_string())));
        assert!(result
            .iter()
            .any(|p| p.prefix == Some("prefix2".to_string())));
    }

    #[test]
    fn test_compute_unique_merged_enabled_plugins_empty_prefix_treated_as_default() {
        let plugins = vec![
            EnabledPlugin {
                name: "plugin1".to_string(),
                prefix: None,
                version: "1.0.0".to_string(),
                drivers: vec!["driver1".to_string()],
                ..Default::default()
            },
            EnabledPlugin {
                name: "plugin1".to_string(),
                prefix: Some("".to_string()),
                version: "2.0.0".to_string(),
                drivers: vec!["driver2".to_string()],
                ..Default::default()
            },
        ];

        let result = compute_unique_merged_enabled_plugins(&plugins);

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].name, "plugin1");
        assert_eq!(result[0].version, "2.0.0");
        assert_eq!(result[0].drivers, vec!["driver2"]);
    }

    #[test]
    fn test_prioritize_explicitly_stated_version() {
        let plugins = vec![
            EnabledPlugin {
                name: "plugin1".to_string(),
                prefix: None,
                version: "2.0.1".to_string(),
                drivers: vec!["driver1".to_string()],
                ..Default::default()
            },
            EnabledPlugin {
                name: "plugin1".to_string(),
                prefix: None,
                version: "known_good".to_string(),
                drivers: vec!["driver2".to_string()],
                ..Default::default()
            },
        ];

        let result = compute_unique_merged_enabled_plugins(&plugins);

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].name, "plugin1");
        assert_eq!(result[0].version, "2.0.1");
        assert_eq!(result[0].drivers, vec!["driver2"]);
    }

    #[test]
    fn test_compute_unique_merged_enabled_plugins_empty_input() {
        let plugins = vec![];
        let result = compute_unique_merged_enabled_plugins(&plugins);
        assert!(result.is_empty());
    }

    #[test]
    fn test_compute_unique_merged_enabled_plugins_complex_merge() {
        let plugins = vec![
            EnabledPlugin {
                name: "plugin1".to_string(),
                prefix: Some("shared".to_string()),
                mode: Some(IssueMode::Block),
                version: "1.0.0".to_string(),
                triggers: vec![CheckTrigger::Manual],
                skip_upstream: Some(true),
                allow_unverified_download: None,
                package_file: Some("package1".to_string()),
                fetch: vec![PluginFetch {
                    url: "url1".to_string(),
                    path: "path1".to_string(),
                }],
                package_filters: vec!["filter1".to_string()],
                affects_cache: vec!["cache1".to_string()],
                extra_packages: vec![ExtraPackage {
                    name: "pkg1".to_string(),
                    version: "1.0.0".to_string(),
                }],
                drivers: vec!["driver1".to_string()],
                config_files: vec![PathBuf::from("config1")],
            },
            EnabledPlugin {
                name: "plugin1".to_string(),
                prefix: Some("shared".to_string()),
                mode: Some(IssueMode::Disabled),
                version: "2.0.0".to_string(),
                triggers: vec![CheckTrigger::PreCommit],
                skip_upstream: Some(false),
                allow_unverified_download: None,
                package_file: Some("package2".to_string()),
                fetch: vec![PluginFetch {
                    url: "url2".to_string(),
                    path: "path2".to_string(),
                }],
                package_filters: vec!["filter2".to_string()],
                affects_cache: vec!["cache2".to_string()],
                extra_packages: vec![ExtraPackage {
                    name: "pkg2".to_string(),
                    version: "2.0.0".to_string(),
                }],
                drivers: vec!["driver2".to_string()],
                config_files: vec![PathBuf::from("config2")],
            },
        ];

        let result = compute_unique_merged_enabled_plugins(&plugins);

        assert_eq!(result.len(), 1);
        let merged = &result[0];
        assert_eq!(merged.name, "plugin1");
        assert_eq!(merged.prefix, Some("shared".to_string()));
        assert_eq!(merged.mode, Some(IssueMode::Disabled));
        assert_eq!(merged.version, "2.0.0");
        assert_eq!(merged.triggers, vec![CheckTrigger::PreCommit]);
        assert_eq!(merged.skip_upstream, Some(false));
        assert_eq!(merged.package_file, Some("package2".to_string()));
        assert_eq!(merged.fetch.len(), 1);
        assert_eq!(merged.package_filters, vec!["filter2"]);
        assert_eq!(merged.affects_cache.len(), 1);
        assert_eq!(merged.extra_packages.len(), 1);
        assert_eq!(merged.drivers, vec!["driver2"]);
        assert_eq!(merged.config_files.len(), 1);
    }

    #[test]
    fn test_plugins_with_same_name_and_prefix_are_merged() {
        let valid_config = toml! {
            config_version = "0"

            [plugins.definitions.multiple_enables]
            file_types = ["shell"]

            [[plugin]]
            name = "multiple_enables"
            version = "1.0.0"

            [[plugin]]
            name = "multiple_enables"
            version = "1.0.0"
            mode = "disabled"

            [[plugin]]
            name = "multiple_enables"
            version = "1.0.0"
            prefix = "prefix"

            [[plugin]]
            name = "multiple_enables"
            version = "1.0.0"
            mode = "disabled"
            prefix = "prefix"

            [[plugin]]
            name = "multiple_enables"
            version = "1.0.0"
            prefix = "different_prefix"
        };

        let result = Builder::toml_to_config(Table(valid_config));
        assert!(result.is_ok());
        let config = result.unwrap();

        assert_eq!(config.plugin.len(), 3);
        let first = &config.plugin[0];
        assert_eq!(first.name, "multiple_enables");
        assert_eq!(first.prefix, None);
        assert_eq!(first.version, "1.0.0");
        assert_eq!(first.mode, Some(IssueMode::Disabled));

        let second = &config.plugin[1];
        assert_eq!(second.name, "multiple_enables");
        assert_eq!(second.prefix, Some("different_prefix".to_string()));
        assert_eq!(second.version, "1.0.0");
        assert_eq!(second.mode, None);

        let third = &config.plugin[2];
        assert_eq!(third.name, "multiple_enables");
        assert_eq!(third.prefix, Some("prefix".to_string()));
        assert_eq!(third.version, "1.0.0");
        assert_eq!(third.mode, Some(IssueMode::Disabled));
    }

    #[test]
    fn test_plugin_block_sequence_is_respected_in_merges() {
        let sources = toml! {
            config_version = "0"

            [plugins.definitions.a]
            file_types = ["shell"]

            [plugins.definitions.b]
            file_types = ["shell"]

            [[plugin]]
            name = "b"
            version = "2.0.0"
            mode = "disabled"

            [[plugin]]
            name = "a"
            version = "2.0.0"
        };
        let qlty_config = toml! {
            config_version = "0"

            [[plugin]]
            name = "b"
            mode = "block"

            [[plugin]]
            name = "a"
            version = "1.0.0"
        };

        let result =
            Builder::full_config(toml::Value::Table(sources), toml::Value::Table(qlty_config));
        assert!(result.is_ok());
        let config = result.unwrap();

        // Plugins should be sorted by name then version
        assert_eq!(config.plugin.len(), 2); // a and b
        assert_eq!(config.plugin[0].name, "a");
        assert_eq!(config.plugin[1].name, "b");

        // a should have versions from last enabled blocks
        assert_eq!(config.plugin[0].version, "1.0.0");
        assert_eq!(config.plugin[1].version, "2.0.0");

        assert_eq!(config.plugin[1].mode, Some(IssueMode::Block));
    }

    #[test]
    fn test_versioned_driver_overlays_outer_driver_fields() {
        let sources = toml! {
            config_version = "0"

            [plugins.definitions.mylint]
            file_types = ["ALL"]

            [[plugins.definitions.mylint.drivers.lint.version]]
            version_matcher = "<2.0.0"
            script = "mylint-legacy ${target}"
            success_codes = [0]
            output = "pass_fail"

            [[plugins.definitions.mylint.drivers.lint.version]]
            version_matcher = ">=2.0.0"
            script = "mylint ${target}"
            success_codes = [0]
            output = "pass_fail"
        };
        let qlty_config = toml! {
            config_version = "0"

            [plugins.definitions.mylint.drivers.lint]
            prepare_script = "npm install"
        };

        let config =
            Builder::full_config(toml::Value::Table(sources), toml::Value::Table(qlty_config))
                .unwrap();

        let driver = &config.plugins.definitions["mylint"].drivers["lint"];
        assert_eq!(driver.version.len(), 2);
        assert_eq!(
            driver.version[0].prepare_script,
            Some("npm install".to_string())
        );
        assert_eq!(
            driver.version[1].prepare_script,
            Some("npm install".to_string())
        );
    }

    #[test]
    fn test_versioned_driver_overlay_overrides_versioned_fields() {
        let sources = toml! {
            config_version = "0"

            [plugins.definitions.mylint]
            file_types = ["ALL"]

            [[plugins.definitions.mylint.drivers.lint.version]]
            version_matcher = "<2.0.0"
            script = "mylint-legacy ${target}"
            success_codes = [0]
            output = "pass_fail"
            timeout = 300
        };
        let qlty_config = toml! {
            config_version = "0"

            [plugins.definitions.mylint.drivers.lint]
            timeout = 900
        };

        let config =
            Builder::full_config(toml::Value::Table(sources), toml::Value::Table(qlty_config))
                .unwrap();

        let driver = &config.plugins.definitions["mylint"].drivers["lint"];
        assert_eq!(driver.version[0].timeout, 900);
        assert_eq!(driver.version[0].script, "mylint-legacy ${target}");
    }

    #[test]
    fn test_versioned_driver_overlay_preserves_version_matchers() {
        let sources = toml! {
            config_version = "0"

            [plugins.definitions.mylint]
            file_types = ["ALL"]

            [[plugins.definitions.mylint.drivers.lint.version]]
            version_matcher = "<2.0.0"
            script = "mylint-legacy ${target}"
            success_codes = [0]
            output = "pass_fail"

            [[plugins.definitions.mylint.drivers.lint.version]]
            version_matcher = ">=2.0.0"
            script = "mylint ${target}"
            success_codes = [0]
            output = "pass_fail"
        };
        let qlty_config = toml! {
            config_version = "0"

            [plugins.definitions.mylint.drivers.lint]
            version_matcher = ">=9.9.9"
            prepare_script = "npm install"
        };

        let config =
            Builder::full_config(toml::Value::Table(sources), toml::Value::Table(qlty_config))
                .unwrap();

        let driver = &config.plugins.definitions["mylint"].drivers["lint"];
        assert_eq!(
            driver.version[0].version_matcher,
            Some("<2.0.0".to_string())
        );
        assert_eq!(
            driver.version[1].version_matcher,
            Some(">=2.0.0".to_string())
        );
    }

    #[test]
    fn test_driver_without_versions_is_unchanged_by_overlay() {
        let sources = toml! {
            config_version = "0"

            [plugins.definitions.mylint]
            file_types = ["ALL"]

            [plugins.definitions.mylint.drivers.lint]
            script = "mylint ${target}"
            success_codes = [0]
            output = "pass_fail"
        };
        let qlty_config = toml! {
            config_version = "0"

            [plugins.definitions.mylint.drivers.lint]
            prepare_script = "npm install"
        };

        let config =
            Builder::full_config(toml::Value::Table(sources), toml::Value::Table(qlty_config))
                .unwrap();

        let driver = &config.plugins.definitions["mylint"].drivers["lint"];
        assert!(driver.version.is_empty());
        assert_eq!(driver.prepare_script, Some("npm install".to_string()));
        assert_eq!(driver.script, "mylint ${target}");
    }

    #[test]
    fn test_versioned_drivers_with_same_version_matcher_are_merged() {
        let sources = toml! {
            config_version = "0"

            [plugins.definitions.mylint]
            file_types = ["ALL"]

            [[plugins.definitions.mylint.drivers.lint.version]]
            version_matcher = "<2.0.0"
            script = "mylint-legacy ${target}"
            success_codes = [0]
            output = "pass_fail"

            [[plugins.definitions.mylint.drivers.lint.version]]
            version_matcher = ">=2.0.0"
            script = "mylint ${target}"
            success_codes = [0]
            output = "pass_fail"
        };
        let qlty_config = toml! {
            config_version = "0"

            [[plugins.definitions.mylint.drivers.lint.version]]
            version_matcher = ">=2.0.0"
            prepare_script = "npm install"
        };

        let config =
            Builder::full_config(toml::Value::Table(sources), toml::Value::Table(qlty_config))
                .unwrap();

        let driver = &config.plugins.definitions["mylint"].drivers["lint"];
        assert_eq!(driver.version.len(), 2);
        assert_eq!(
            driver.version[0].version_matcher,
            Some("<2.0.0".to_string())
        );
        assert_eq!(driver.version[0].prepare_script, None);
        assert_eq!(
            driver.version[1].version_matcher,
            Some(">=2.0.0".to_string())
        );
        assert_eq!(
            driver.version[1].prepare_script,
            Some("npm install".to_string())
        );
        assert_eq!(driver.version[1].script, "mylint ${target}");
    }
}
