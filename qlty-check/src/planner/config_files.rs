use super::{config::enabled_plugins, Planner};
use anyhow::{Context, Result};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use qlty_config::warn_once;
use serde::Serialize;
use std::{
    collections::HashMap,
    fs,
    path::{Component, Path, PathBuf},
};
use tracing::{debug, error, warn};

#[derive(Debug, Clone, Serialize, PartialEq, Eq, Hash)]
pub struct PluginConfigFile {
    pub path: PathBuf,
    pub contents: String,
    /// Exported from a source: a fallback for the whole workspace wherever it is linked.
    #[serde(skip)]
    pub exported: bool,
}

impl Ord for PluginConfigFile {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.path.cmp(&other.path)
    }
}

impl PartialOrd for PluginConfigFile {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PluginConfigFile {
    pub fn from_path(path: &Path) -> Result<Self> {
        let contents = fs::read_to_string(path)
            .with_context(|| format!("Failed to read file from path {}", path.display()))?;

        Ok(Self {
            path: path.to_path_buf(),
            contents,
            exported: false,
        })
    }
}

#[derive(Debug, Clone)]
struct PluginConfig {
    plugin_name: String,
    config_globset: GlobSet,
}

pub fn config_globset(config_files: &Vec<PathBuf>) -> Result<GlobSet> {
    let mut globset = GlobSetBuilder::new();

    for config_file in config_files {
        let glob = GlobBuilder::new(
            config_file
                .to_str()
                .ok_or(anyhow::anyhow!("Invalid path: {:?}", config_file))?,
        )
        .literal_separator(true)
        .build()?;

        globset.add(glob);
    }

    Ok(globset.build()?)
}

/// Exported config files go to the workspace root, unless one of the plugin's
/// `config_files` patterns names a subdirectory, such as `.github/actionlint.yaml`.
pub fn exported_config_destination(
    exported_config_path: &Path,
    config_globset: &GlobSet,
) -> Result<PathBuf> {
    let mut components = exported_config_path.components();
    let mut suffixes = vec![];
    while components.clone().next().is_some() {
        suffixes.push(components.as_path());
        components.next();
    }

    let destination = suffixes.into_iter().rev().find(|suffix| {
        suffix
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
            && config_globset.is_match(suffix)
    });
    if let Some(destination) = destination {
        return Ok(destination.to_path_buf());
    }

    exported_config_path
        .file_name()
        .map(PathBuf::from)
        .with_context(|| format!("Invalid exported config path: {exported_config_path:?}"))
}

fn exclude_globset(exclude_patterns: &Vec<String>) -> Result<GlobSet> {
    let mut globset = GlobSetBuilder::new();

    for pattern in exclude_patterns {
        let glob = GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
            .with_context(|| format!("Failed to build glob for pattern: {pattern}"))?;

        globset.add(glob);
    }

    Ok(globset.build()?)
}

pub fn plugin_configs(planner: &Planner) -> Result<HashMap<String, Vec<PluginConfigFile>>> {
    let plugins = enabled_plugins(planner)?;
    let mut plugins_configs = vec![];
    let mut configs: HashMap<String, Vec<PluginConfigFile>> = HashMap::new();

    for active_plugin in &plugins {
        let plugin_config = PluginConfig {
            plugin_name: active_plugin.name.clone(),
            config_globset: config_globset(&active_plugin.plugin.config_files)?,
        };

        for exported_config_path in &active_plugin.plugin.exported_config_paths {
            debug!(
                "Adding exported config path ({:?}) to plugin config {}",
                exported_config_path, &active_plugin.name,
            );
            let exported_path = planner.workspace.root.join(exported_config_destination(
                exported_config_path,
                &plugin_config.config_globset,
            )?);

            // The cache key digests these contents, so an edit to the source's file busts the cache.
            let config_file = PluginConfigFile {
                path: exported_path.clone(),
                contents: fs::read_to_string(exported_config_path).unwrap_or_default(),
                exported: true,
            };

            configs
                .entry(active_plugin.name.clone())
                .or_default()
                .push(config_file);
        }

        plugins_configs.push(plugin_config);
    }

    let exclude_globset = exclude_globset(&planner.config.exclude_patterns)?;

    for entry in planner.workspace.walker() {
        let entry = entry?;
        if let Some(os_str) = entry.path().file_name() {
            let file_name = os_str.to_os_string();
            for plugin_config in &plugins_configs {
                if plugin_config.config_globset.is_match(&file_name) {
                    if exclude_globset.is_match(entry.path()) {
                        warn!(
                            "Excluding config file {:?} due to exclude patterns",
                            entry.path()
                        );
                        warn_once(&format!(
                            "Excluding config file {:?} due to exclude patterns",
                            entry.path()
                        ));
                    } else {
                        let entry_path = entry.path();
                        let config_file = match PluginConfigFile::from_path(entry_path) {
                            Ok(config_file) => config_file,
                            _ => {
                                error!("Failed to read config file from path {:?}", entry_path);
                                continue;
                            }
                        };

                        debug!(
                            "Found config file for plugin {}: {:?}",
                            &plugin_config.plugin_name, &config_file.path
                        );
                        configs
                            .entry(plugin_config.plugin_name.clone())
                            .or_default()
                            .push(config_file);
                    }
                }
            }
        }
    }

    Ok(configs)
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::Settings;
    use indoc::{formatdoc, indoc};
    use qlty_types::analysis::v1::ExecutionVerb;
    use tempfile::tempdir;

    #[test]
    fn test_plugin_configs_reads_exported_config_contents() {
        let fixture = tempdir().unwrap();
        let root = fixture.path().join("repo");
        let shared = fixture.path().join("shared");
        fs::create_dir_all(root.join(".qlty")).unwrap();
        fs::create_dir_all(&shared).unwrap();
        fs::write(
            shared.join("source.toml"),
            indoc! {r#"
                config_version = "0"

                [plugins.definitions.exporter]
                config_files = ["exported.yml"]
                exported_config_paths = ["exported.yml"]
            "#},
        )
        .unwrap();
        fs::write(shared.join("exported.yml"), "rule: true\n").unwrap();
        fs::write(
            root.join(".qlty/qlty.toml"),
            formatdoc! {r#"
                config_version = "0"

                [[source]]
                name = "shared"
                directory = '{}'

                [[plugin]]
                name = "exporter"
                version = "1.0.0"
            "#, shared.display()},
        )
        .unwrap();
        let _repository = qlty_test_utilities::git::init(&root);
        let settings = Settings {
            root: root.clone(),
            ..Default::default()
        };
        let planner = Planner::new(ExecutionVerb::Check, &settings).unwrap();

        let configs = plugin_configs(&planner).unwrap();

        assert_eq!(
            configs["exporter"],
            vec![PluginConfigFile {
                path: planner.workspace.root.join("exported.yml"),
                contents: "rule: true\n".to_string(),
                exported: true,
            }]
        );
    }

    #[test]
    fn test_exported_config_destination_keeps_subdirectory_named_by_config_files() {
        let config_files = vec![PathBuf::from(".github/actionlint.yaml")];
        assert_eq!(
            exported_config_destination(
                Path::new("/sources/shared/.github/actionlint.yaml"),
                &config_globset(&config_files).unwrap()
            )
            .unwrap(),
            PathBuf::from(".github/actionlint.yaml")
        );
    }

    #[test]
    fn test_exported_config_destination_uses_root_when_config_files_name_no_subdirectory() {
        let config_files = vec![PathBuf::from("config.yml")];
        assert_eq!(
            exported_config_destination(
                Path::new("/sources/shared/subdir/config.yml"),
                &config_globset(&config_files).unwrap()
            )
            .unwrap(),
            PathBuf::from("config.yml")
        );
    }

    #[test]
    fn test_exported_config_destination_prefers_shortest_match() {
        let config_files = vec![PathBuf::from("**/config.yml")];
        assert_eq!(
            exported_config_destination(
                Path::new("/sources/shared/subdir/config.yml"),
                &config_globset(&config_files).unwrap()
            )
            .unwrap(),
            PathBuf::from("config.yml")
        );
    }
}
