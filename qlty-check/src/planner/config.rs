use super::{ActivePlugin, Planner};
use crate::CheckFilter;
use anyhow::bail;
use anyhow::{anyhow, Result};
use qlty_analysis::workspace_entries::TargetMode;
use qlty_config::config::{DriverDef, EnabledPlugin, IssueMode, Platform, PluginDef};
use semver::{Version, VersionReq};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use tracing::{debug, trace, warn};

const ALL: &str = "ALL";

pub fn enabled_plugins(planner: &Planner) -> Result<Vec<ActivePlugin>> {
    let active_plugins = configure_plugins(planner)?;
    let check_filters = &planner.settings.check_filters;
    let filtered_plugins = filter_plugins(&check_filters.filters, &active_plugins)?;
    skip_plugins(&check_filters.skips, &active_plugins, filtered_plugins)
}

fn filter_plugins(
    filters: &[CheckFilter],
    active_plugins: &[ActivePlugin],
) -> Result<Vec<ActivePlugin>> {
    if filters.is_empty() {
        return Ok(active_plugins.to_vec());
    }

    warn!("Filtering plugins: {filters:?}");

    let mut filtered_plugins = vec![];

    for filter in filters {
        let plugin_name = &filter.plugin;

        let plugins: Vec<ActivePlugin> = active_plugins
            .iter()
            .filter(|p| p.name == *plugin_name)
            .cloned()
            .collect();

        if plugins.is_empty() {
            bail!("Plugin not found: {}", plugin_name);
        }

        filtered_plugins.extend(plugins);
    }

    Ok(filtered_plugins)
}

// Skips are validated against every active plugin rather than the filtered set,
// so `--filter eslint --skip rubocop` is accepted when both plugins are enabled.
// A skip with a rule key keeps the plugin running; its issues are dropped later
// by the CheckFilters transformer.
fn skip_plugins(
    skips: &[CheckFilter],
    active_plugins: &[ActivePlugin],
    filtered_plugins: Vec<ActivePlugin>,
) -> Result<Vec<ActivePlugin>> {
    if skips.is_empty() {
        return Ok(filtered_plugins);
    }

    warn!("Skipping plugins: {skips:?}");

    for skip in skips {
        if !active_plugins.iter().any(|p| p.name == skip.plugin) {
            bail!("Plugin not found: {}", skip.plugin);
        }
    }

    let skipped_plugin_names: Vec<&String> = skips
        .iter()
        .filter(|skip| skip.rule_key.is_none())
        .map(|skip| &skip.plugin)
        .collect();

    let remaining_plugins: Vec<ActivePlugin> = filtered_plugins
        .into_iter()
        .filter(|p| !skipped_plugin_names.contains(&&p.name))
        .collect();

    if remaining_plugins.is_empty() {
        bail!("All enabled plugins were skipped");
    }

    Ok(remaining_plugins)
}

fn configure_plugins(planner: &Planner) -> Result<Vec<ActivePlugin>> {
    trace!("Configuring plugins...");
    let unverified_downloads_allowed = unverified_downloads_allowed(&planner.config.plugin);
    let mut enabled_plugins = vec![];

    for enabled_plugin in &planner.config.plugin {
        if enabled_plugin.mode == Some(IssueMode::Disabled) {
            continue;
        }

        if let Some(plugin_def) = planner
            .config
            .plugins
            .definitions
            .get(enabled_plugin.name.as_str())
        {
            if !plugin_supported_on_platform(plugin_def, enabled_plugin.name.as_str()) {
                continue;
            }
        }

        if let Some(TargetMode::UpstreamDiff(_)) = &planner.target_mode {
            if enabled_plugin.skip_upstream.unwrap_or(false) {
                debug!(
                    "Enabled plugin {} skip_upstream is true, skipping plugin in upstream diff mode.",
                    enabled_plugin.name
                );
                continue;
            }
        }

        if !enabled_plugin.triggers.is_empty()
            && !enabled_plugin.triggers.contains(&planner.settings.trigger)
        {
            debug!(
                "Enabled triggers {:?}, detected trigger {:?}, skipping plugin {}.",
                enabled_plugin.triggers, planner.settings.trigger, enabled_plugin.name
            );
            continue;
        }

        let name = &enabled_plugin.name;
        let mut plugin = configure_plugin(planner, name, enabled_plugin)?;
        plugin.allow_unverified_download = unverified_downloads_allowed
            .contains(&(name.as_str(), enabled_plugin.version.as_str()));
        enabled_plugins.push(ActivePlugin {
            name: name.to_string(),
            plugin,
        });
    }

    Ok(enabled_plugins)
}

// Plugin entries with the same name and version share one installed tool, so an entry that
// allows an unverified download allows it for all of them, including in runs where its
// triggers or skip_upstream leave it inactive.
fn unverified_downloads_allowed(enabled_plugins: &[EnabledPlugin]) -> HashSet<(&str, &str)> {
    enabled_plugins
        .iter()
        .filter(|enabled_plugin| enabled_plugin.mode != Some(IssueMode::Disabled))
        .filter(|enabled_plugin| enabled_plugin.allow_unverified_download.unwrap_or(false))
        .map(|enabled_plugin| {
            (
                enabled_plugin.name.as_str(),
                enabled_plugin.version.as_str(),
            )
        })
        .collect()
}

pub fn plugin_supported_on_platform(plugin_def: &PluginDef, plugin_name: &str) -> bool {
    if !plugin_def.supported_platforms.is_empty()
        && !plugin_def
            .supported_platforms
            .contains(&Platform::current())
    {
        warn!(
            "Plugin {} is not supported on this platform ({}), skipping. (Supported platforms are: {})",
            plugin_name,
            Platform::current(),
            plugin_def
                .supported_platforms
                .iter()
                .map(|x| x.to_string())
                .collect::<Vec<String>>()
                .join(", ")
        );
        return false;
    }

    true
}

fn configure_plugin(
    planner: &Planner,
    name: &str,
    enabled_plugin: &EnabledPlugin,
) -> Result<PluginDef> {
    if let Some(plugin_def) = planner.config.plugins.definitions.get(name) {
        let mut plugin_def = plugin_def.clone();

        plugin_def.version = Some(enabled_plugin.version.clone());

        if !enabled_plugin.drivers.contains(&ALL.to_string()) {
            plugin_def
                .drivers
                .retain(|driver_name, _| enabled_plugin.drivers.contains(driver_name));
        }

        let mut unmatched_drivers = vec![];

        for (driver_name, driver) in plugin_def.drivers.iter_mut() {
            // if driver has multiple versions, we need to find the one that matches the active plugin version
            if !driver.version.is_empty() {
                let enabled_version = plugin_def.version.clone().unwrap();

                if let Some(enabled_driver) =
                    version_match_driver(&enabled_version, &driver.version)?
                {
                    debug!(
                        "Plugin {} driver {} version {} matched with driver: {:?}",
                        name, driver_name, enabled_version, enabled_driver
                    );
                    *driver = enabled_driver;
                } else {
                    warn!(
                        "No matching driver version found for plugin {} driver {} version {}, skipping",
                        name,
                        driver_name,
                        enabled_version
                    );
                    unmatched_drivers.push(driver_name.clone());
                }
            }
        }

        for driver_name in &unmatched_drivers {
            plugin_def.drivers.remove(driver_name);
        }

        if let Some(package_file) = &enabled_plugin.package_file {
            let mut package_file = Path::new(&package_file);
            let root = planner.workspace.root.clone();

            package_file = package_file.strip_prefix("/").unwrap_or(package_file);
            package_file = package_file.strip_prefix("\\").unwrap_or(package_file);

            let prefixed_root = root.join(enabled_plugin.prefix.clone().unwrap_or_default());
            let package_file = prefixed_root.join(package_file);

            if !package_file.exists() {
                bail!("Missing package file for {}: {:?}", name, package_file);
            }

            plugin_def.package_file = Some(package_file.to_str().unwrap_or_default().to_string());
        }

        // This is becoming a weird pattern, we should probably refactor this?
        plugin_def.fetch = enabled_plugin.fetch.clone();
        plugin_def.package_filters = enabled_plugin.package_filters.clone();
        plugin_def.prefix = enabled_plugin.prefix.clone();

        plugin_def
            .extra_packages
            .extend(enabled_plugin.extra_packages.clone());

        for driver in plugin_def.drivers.values() {
            plugin_def.config_files.extend(driver.config_files.clone());
        }

        plugin_def
            .config_files
            .extend(enabled_plugin.config_files.clone());

        plugin_def.config_files.extend(
            enabled_plugin
                .fetch
                .iter()
                .map(|fetch| PathBuf::from(fetch.path.clone()))
                .collect::<Vec<PathBuf>>(),
        );

        plugin_def
            .affects_cache
            .extend(enabled_plugin.affects_cache.clone());

        if let Some(TargetMode::UpstreamDiff(_)) = &planner.target_mode {
            if enabled_plugin.skip_upstream.is_none() || enabled_plugin.skip_upstream.unwrap() {
                plugin_def.drivers.retain(|driver_name, driver| {
                    if !driver.skip_upstream {
                        debug!(
                            "Enabled plugin {} driver {} skip_upstream is true, skipping driver in upstream diff mode.",
                            enabled_plugin.name,
                            driver_name
                        );
                        true
                    } else {
                        false
                    }
                });
            }
        }

        Ok(plugin_def)
    } else {
        bail!("Unknown plugin {}", name)
    }
}

fn version_match_driver(
    enabled_version: &str,
    drivers: &Vec<DriverDef>,
) -> Result<Option<DriverDef>> {
    let version = Version::parse(enabled_version)?;

    for driver in drivers {
        let version_matcher = driver
            .version_matcher
            .as_ref()
            .ok_or_else(|| anyhow!("version_matcher is None"))?;

        if VersionReq::parse(version_matcher)?.matches(&version) {
            return Ok(Some(driver.clone()));
        }
    }

    Ok(None)
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::{
        cache::IssueCache,
        executor::staging_area::{Mode, StagingArea},
        CheckFilter, Settings,
    };
    use qlty_config::{
        config::{CheckTrigger, DriverDef, PluginFetch, PluginsConfig},
        QltyConfig, Workspace,
    };
    use qlty_types::analysis::v1::ExecutionVerb;
    use std::{collections::HashMap, fs, path::PathBuf};
    use tempfile::tempdir;

    fn build_planner(config: QltyConfig) -> Planner {
        let workspace = Workspace::default();
        let settings = Settings::default();
        let cache = Planner::build_cache(&workspace, &settings).unwrap();

        Planner {
            config,
            verb: ExecutionVerb::Check,
            target_mode: Some(TargetMode::UpstreamDiff("main".to_string())),
            settings,
            workspace,
            staging_area: StagingArea::new(PathBuf::new(), PathBuf::new(), Mode::Source),
            issue_cache: IssueCache::new(cache),
            workspace_entry_finder_builder: None,
            cache_hits: vec![],
            active_plugins: vec![],
            plugin_configs: HashMap::new(),
            invocations: vec![],
            transformers: vec![],
        }
    }

    #[test]
    fn test_skip_upstream_plugins_from_enabled_plugins() {
        let mut plugin_defs = HashMap::new();
        plugin_defs.insert("enabled".to_string(), PluginDef::default());
        plugin_defs.insert("test_in_upstream".to_string(), PluginDef::default());

        let mut planner = build_planner(QltyConfig {
            plugin: vec![
                EnabledPlugin {
                    name: "test_in_upstream".to_string(),
                    skip_upstream: Some(true),
                    ..Default::default()
                },
                EnabledPlugin {
                    name: "enabled".to_string(),
                    ..Default::default()
                },
            ],
            plugins: PluginsConfig {
                downloads: HashMap::new(),
                releases: HashMap::new(),
                definitions: plugin_defs,
            },
            ..Default::default()
        });

        let plugins = enabled_plugins(&planner).unwrap();

        assert!(plugins.iter().find(|p| p.name == "enabled").is_some());
        assert!(plugins
            .iter()
            .find(|p| p.name == "test_in_upstream")
            .is_none());

        // Check if test_in_upstream shows when TargetMode is All
        planner.target_mode = Some(TargetMode::All);

        let plugins = enabled_plugins(&planner).unwrap();

        assert!(plugins.iter().find(|p| p.name == "enabled").is_some());
        assert!(plugins
            .iter()
            .find(|p| p.name == "test_in_upstream")
            .is_some());
    }

    #[test]
    fn test_skip_upstream_plugins_from_driver_def() {
        let mut plugin_defs = HashMap::new();
        plugin_defs.insert(
            "enabled".to_string(),
            PluginDef {
                drivers: vec![("test".to_string(), DriverDef::default())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            },
        );
        plugin_defs.insert(
            "test_in_upstream".to_string(),
            PluginDef {
                drivers: vec![(
                    "test".to_string(),
                    DriverDef {
                        skip_upstream: true,
                        ..Default::default()
                    },
                )]
                .into_iter()
                .collect(),
                ..Default::default()
            },
        );

        let mut planner = build_planner(QltyConfig {
            plugin: vec![
                EnabledPlugin {
                    name: "test_in_upstream".to_string(),
                    drivers: vec![ALL.to_string()],
                    ..Default::default()
                },
                EnabledPlugin {
                    name: "enabled".to_string(),
                    drivers: vec![ALL.to_string()],
                    ..Default::default()
                },
            ],
            plugins: PluginsConfig {
                downloads: HashMap::new(),
                releases: HashMap::new(),
                definitions: plugin_defs,
            },
            ..Default::default()
        });

        let plugins = enabled_plugins(&planner).unwrap();

        assert_eq!(
            plugins
                .iter()
                .find(|p| p.name == "enabled")
                .unwrap()
                .plugin
                .drivers
                .len(),
            1
        );

        assert!(plugins
            .iter()
            .find(|p| p.name == "test_in_upstream")
            .unwrap()
            .plugin
            .drivers
            .is_empty());

        // test_in_upstream should show up when enabled plugin's
        // skip_upstream is set to false (override behavior)
        planner.config.plugin[0].skip_upstream = Some(false);
        let plugins = enabled_plugins(&planner).unwrap();

        assert_eq!(
            plugins
                .iter()
                .find(|p| p.name == "test_in_upstream")
                .unwrap()
                .plugin
                .drivers
                .len(),
            1
        );

        // Check if test_in_upstream shows when TargetMode is All
        planner.target_mode = Some(TargetMode::All);

        let plugins = enabled_plugins(&planner).unwrap();

        assert!(plugins.iter().find(|p| p.name == "enabled").is_some());
        assert!(plugins
            .iter()
            .find(|p| p.name == "test_in_upstream")
            .is_some());

        // Check if test_in_upstream shows up when driver_def does not contain skip_upstream
        planner.target_mode = Some(TargetMode::UpstreamDiff("test".to_string()));
        planner.config.plugins.definitions.insert(
            "test_in_upstream".to_string(),
            PluginDef {
                drivers: vec![("test".to_string(), DriverDef::default())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            },
        );

        let plugins = enabled_plugins(&planner).unwrap();

        assert_eq!(
            plugins
                .iter()
                .find(|p| p.name == "enabled")
                .unwrap()
                .plugin
                .drivers
                .len(),
            1
        );

        assert_eq!(
            plugins
                .iter()
                .find(|p| p.name == "test_in_upstream")
                .unwrap()
                .plugin
                .drivers
                .len(),
            1
        );
    }

    #[test]
    fn test_fetch_paths_in_config_files() {
        let mut plugin_defs = HashMap::new();
        plugin_defs.insert(
            "enabled".to_string(),
            PluginDef {
                config_files: vec![PathBuf::from("path1")],
                ..Default::default()
            },
        );

        let planner = build_planner(QltyConfig {
            plugin: vec![EnabledPlugin {
                name: "enabled".to_string(),
                config_files: vec![PathBuf::from("path2")],
                fetch: vec![
                    PluginFetch {
                        url: "someurl".to_string(),
                        path: "path3".to_string(),
                    },
                    PluginFetch {
                        url: "someurl".to_string(),
                        path: "path4".to_string(),
                    },
                ],
                ..Default::default()
            }],
            plugins: PluginsConfig {
                downloads: HashMap::new(),
                releases: HashMap::new(),
                definitions: plugin_defs,
            },
            ..Default::default()
        });

        let plugins = enabled_plugins(&planner).unwrap();

        let enabled_plugin = plugins.iter().find(|p| p.name == "enabled").unwrap();
        let config_files = enabled_plugin.plugin.config_files.clone();
        assert_eq!(config_files.len(), 4);
        assert!(config_files.contains(&PathBuf::from("path1")));
        assert!(config_files.contains(&PathBuf::from("path2")));
        assert!(config_files.contains(&PathBuf::from("path3")));
        assert!(config_files.contains(&PathBuf::from("path4")));
    }

    #[test]
    fn test_filter_multiple_active_plugins() {
        let mut plugin_defs = HashMap::new();
        plugin_defs.insert(
            "enabled".to_string(),
            PluginDef {
                drivers: vec![("test".to_string(), DriverDef::default())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            },
        );

        let mut planner = build_planner(QltyConfig {
            plugin: vec![
                EnabledPlugin {
                    name: "enabled".to_string(),
                    prefix: Some("prefix".to_string()),
                    drivers: vec![ALL.to_string()],
                    ..Default::default()
                },
                EnabledPlugin {
                    name: "enabled".to_string(),
                    prefix: Some("".to_string()),
                    drivers: vec![ALL.to_string()],
                    ..Default::default()
                },
            ],
            plugins: PluginsConfig {
                downloads: HashMap::new(),
                releases: HashMap::new(),
                definitions: plugin_defs,
            },
            ..Default::default()
        });

        let plugins = enabled_plugins(&planner).unwrap();

        assert_eq!(plugins.len(), 2);

        planner.settings.check_filters.filters = vec![CheckFilter {
            plugin: "enabled".to_string(),
            rule_key: None,
        }];

        let plugins = enabled_plugins(&planner).unwrap();

        assert_eq!(plugins.len(), 2);
        assert_eq!(plugins[0].name, "enabled");
        assert_eq!(plugins[0].plugin.prefix, Some("prefix".to_string()));
        assert_eq!(plugins[1].name, "enabled");
        assert_eq!(plugins[1].plugin.prefix, Some("".to_string()));
    }

    fn planner_with_enabled_plugin(enabled_plugin: EnabledPlugin) -> Planner {
        planner_with_enabled_plugins(vec![enabled_plugin])
    }

    fn planner_with_enabled_plugins(enabled_plugins: Vec<EnabledPlugin>) -> Planner {
        let mut plugin_defs = HashMap::new();
        plugin_defs.insert(
            "enabled".to_string(),
            PluginDef {
                drivers: vec![("test".to_string(), DriverDef::default())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            },
        );

        build_planner(QltyConfig {
            plugin: enabled_plugins,
            plugins: PluginsConfig {
                downloads: HashMap::new(),
                releases: HashMap::new(),
                definitions: plugin_defs,
            },
            ..Default::default()
        })
    }

    #[test]
    fn test_allow_unverified_download_from_enabled_plugin() {
        let planner = planner_with_enabled_plugin(EnabledPlugin {
            name: "enabled".to_string(),
            drivers: vec![ALL.to_string()],
            allow_unverified_download: Some(true),
            ..Default::default()
        });

        let plugins = enabled_plugins(&planner).unwrap();

        assert!(plugins[0].plugin.allow_unverified_download);
    }

    #[test]
    fn test_allow_unverified_download_covers_entries_with_the_same_version() {
        let planner = planner_with_enabled_plugins(vec![
            EnabledPlugin {
                name: "enabled".to_string(),
                version: "1.0.0".to_string(),
                prefix: Some("a".to_string()),
                drivers: vec![ALL.to_string()],
                allow_unverified_download: Some(true),
                ..Default::default()
            },
            EnabledPlugin {
                name: "enabled".to_string(),
                version: "1.0.0".to_string(),
                prefix: Some("b".to_string()),
                drivers: vec![ALL.to_string()],
                ..Default::default()
            },
        ]);

        let plugins = enabled_plugins(&planner).unwrap();

        assert!(plugins[1].plugin.allow_unverified_download);
    }

    #[test]
    fn test_allow_unverified_download_covers_entries_from_an_inactive_entry() {
        let planner = planner_with_enabled_plugins(vec![
            EnabledPlugin {
                name: "enabled".to_string(),
                version: "1.0.0".to_string(),
                prefix: Some("a".to_string()),
                drivers: vec![ALL.to_string()],
                triggers: vec![CheckTrigger::PreCommit],
                allow_unverified_download: Some(true),
                ..Default::default()
            },
            EnabledPlugin {
                name: "enabled".to_string(),
                version: "1.0.0".to_string(),
                prefix: Some("b".to_string()),
                drivers: vec![ALL.to_string()],
                ..Default::default()
            },
        ]);

        let plugins = enabled_plugins(&planner).unwrap();

        assert!(plugins[0].plugin.allow_unverified_download);
    }

    #[test]
    fn test_allow_unverified_download_ignores_a_disabled_entry() {
        let planner = planner_with_enabled_plugins(vec![
            EnabledPlugin {
                name: "enabled".to_string(),
                version: "1.0.0".to_string(),
                prefix: Some("a".to_string()),
                drivers: vec![ALL.to_string()],
                mode: Some(IssueMode::Disabled),
                allow_unverified_download: Some(true),
                ..Default::default()
            },
            EnabledPlugin {
                name: "enabled".to_string(),
                version: "1.0.0".to_string(),
                prefix: Some("b".to_string()),
                drivers: vec![ALL.to_string()],
                ..Default::default()
            },
        ]);

        let plugins = enabled_plugins(&planner).unwrap();

        assert!(!plugins[0].plugin.allow_unverified_download);
    }

    #[test]
    fn test_allow_unverified_download_does_not_cover_other_versions() {
        let planner = planner_with_enabled_plugins(vec![
            EnabledPlugin {
                name: "enabled".to_string(),
                version: "1.0.0".to_string(),
                prefix: Some("a".to_string()),
                drivers: vec![ALL.to_string()],
                allow_unverified_download: Some(true),
                ..Default::default()
            },
            EnabledPlugin {
                name: "enabled".to_string(),
                version: "2.0.0".to_string(),
                prefix: Some("b".to_string()),
                drivers: vec![ALL.to_string()],
                ..Default::default()
            },
        ]);

        let plugins = enabled_plugins(&planner).unwrap();

        assert!(!plugins[1].plugin.allow_unverified_download);
    }

    #[test]
    fn test_unverified_downloads_not_allowed_by_default() {
        let planner = planner_with_enabled_plugin(EnabledPlugin {
            name: "enabled".to_string(),
            drivers: vec![ALL.to_string()],
            ..Default::default()
        });

        let plugins = enabled_plugins(&planner).unwrap();

        assert!(!plugins[0].plugin.allow_unverified_download);
    }

    #[test]
    fn test_disable_plugin_if_unsupported_platform() {
        let supported_platforms = Platform::all_values()
            .into_iter()
            .filter(|&x| x != Platform::current())
            .collect();

        let mut plugin_defs = HashMap::new();
        plugin_defs.insert(
            "enabled".to_string(),
            PluginDef {
                drivers: vec![("test".to_string(), DriverDef::default())]
                    .into_iter()
                    .collect(),
                supported_platforms: supported_platforms,
                ..Default::default()
            },
        );

        let planner = build_planner(QltyConfig {
            plugin: vec![EnabledPlugin {
                name: "enabled".to_string(),
                prefix: Some("prefix".to_string()),
                drivers: vec![ALL.to_string()],
                ..Default::default()
            }],
            plugins: PluginsConfig {
                downloads: HashMap::new(),
                releases: HashMap::new(),
                definitions: plugin_defs,
            },
            ..Default::default()
        });

        let plugins: Vec<ActivePlugin> = enabled_plugins(&planner).unwrap();

        assert!(plugins.is_empty());
    }

    #[test]
    fn test_config_plugin_prefix_package_file() {
        let mut plugin_defs = HashMap::new();
        plugin_defs.insert(
            "enabled".to_string(),
            PluginDef {
                drivers: vec![("test".to_string(), DriverDef::default())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            },
        );

        let mut planner = build_planner(QltyConfig {
            plugin: vec![EnabledPlugin {
                name: "enabled".to_string(),
                prefix: Some("prefix".to_string()),
                package_file: Some("package_file".to_string()),
                ..Default::default()
            }],
            plugins: PluginsConfig {
                downloads: HashMap::new(),
                releases: HashMap::new(),
                definitions: plugin_defs,
            },
            ..Default::default()
        });

        let tempdir = tempdir().unwrap();
        let temp_path = tempdir.path().to_path_buf();
        planner.workspace.root = temp_path.clone();
        fs::create_dir(temp_path.join("prefix")).unwrap();

        let package_file_path = temp_path.join("prefix").join("package_file");
        fs::File::create(&package_file_path).unwrap();

        let plugins = enabled_plugins(&planner).unwrap();

        let enabled_plugin = plugins.iter().find(|p| p.name == "enabled").unwrap();
        assert_eq!(
            enabled_plugin.plugin.package_file,
            Some(package_file_path.to_str().unwrap().to_string())
        );
    }

    #[test]
    fn test_unmatched_driver_version_is_skipped() {
        let mut plugin_defs = HashMap::new();
        plugin_defs.insert(
            "test_plugin".to_string(),
            PluginDef {
                drivers: vec![
                    (
                        "lint".to_string(),
                        DriverDef {
                            version: vec![
                                DriverDef {
                                    version_matcher: Some("<2.0.0".to_string()),
                                    script: "lint-v1".to_string(),
                                    ..Default::default()
                                },
                                DriverDef {
                                    version_matcher: Some(">=2.0.0".to_string()),
                                    script: "lint-v2".to_string(),
                                    ..Default::default()
                                },
                            ],
                            ..Default::default()
                        },
                    ),
                    (
                        "format".to_string(),
                        DriverDef {
                            version: vec![DriverDef {
                                version_matcher: Some(">=2.0.0".to_string()),
                                script: "fmt".to_string(),
                                ..Default::default()
                            }],
                            ..Default::default()
                        },
                    ),
                ]
                .into_iter()
                .collect(),
                ..Default::default()
            },
        );

        let planner = build_planner(QltyConfig {
            plugin: vec![EnabledPlugin {
                name: "test_plugin".to_string(),
                version: "1.0.0".to_string(),
                drivers: vec![ALL.to_string()],
                ..Default::default()
            }],
            plugins: PluginsConfig {
                downloads: HashMap::new(),
                releases: HashMap::new(),
                definitions: plugin_defs,
            },
            ..Default::default()
        });

        let plugins = enabled_plugins(&planner).unwrap();

        let plugin = plugins.iter().find(|p| p.name == "test_plugin").unwrap();
        assert_eq!(plugin.plugin.drivers.len(), 1);
        assert_eq!(plugin.plugin.drivers["lint"].script, "lint-v1");
        assert!(!plugin.plugin.drivers.contains_key("format"));
    }

    #[test]
    fn test_matched_driver_version_is_kept() {
        let mut plugin_defs = HashMap::new();
        plugin_defs.insert(
            "test_plugin".to_string(),
            PluginDef {
                drivers: vec![(
                    "format".to_string(),
                    DriverDef {
                        version: vec![DriverDef {
                            version_matcher: Some(">=2.0.0".to_string()),
                            script: "fmt".to_string(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    },
                )]
                .into_iter()
                .collect(),
                ..Default::default()
            },
        );

        let planner = build_planner(QltyConfig {
            plugin: vec![EnabledPlugin {
                name: "test_plugin".to_string(),
                version: "2.1.0".to_string(),
                drivers: vec![ALL.to_string()],
                ..Default::default()
            }],
            plugins: PluginsConfig {
                downloads: HashMap::new(),
                releases: HashMap::new(),
                definitions: plugin_defs,
            },
            ..Default::default()
        });

        let plugins = enabled_plugins(&planner).unwrap();

        let plugin = plugins.iter().find(|p| p.name == "test_plugin").unwrap();
        assert_eq!(plugin.plugin.drivers.len(), 1);
        assert_eq!(plugin.plugin.drivers["format"].script, "fmt");
    }

    fn build_planner_with_plugins(names: &[&str]) -> Planner {
        let plugin_def = PluginDef {
            drivers: vec![("test".to_string(), DriverDef::default())]
                .into_iter()
                .collect(),
            ..Default::default()
        };

        build_planner(QltyConfig {
            plugin: names
                .iter()
                .map(|name| EnabledPlugin {
                    name: name.to_string(),
                    drivers: vec![ALL.to_string()],
                    ..Default::default()
                })
                .collect(),
            plugins: PluginsConfig {
                downloads: HashMap::new(),
                releases: HashMap::new(),
                definitions: names
                    .iter()
                    .map(|name| (name.to_string(), plugin_def.clone()))
                    .collect(),
            },
            ..Default::default()
        })
    }

    fn skip(value: &str) -> CheckFilter {
        value.to_string().into()
    }

    #[test]
    fn test_skip_removes_plugin() {
        let mut planner = build_planner_with_plugins(&["eslint", "rubocop"]);
        planner.settings.check_filters.skips = vec![skip("rubocop")];

        let plugins = enabled_plugins(&planner).unwrap();

        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].name, "eslint");
    }

    #[test]
    fn test_skip_with_rule_key_keeps_plugin() {
        let mut planner = build_planner_with_plugins(&["eslint", "rubocop"]);
        planner.settings.check_filters.skips = vec![skip("rubocop:Style/StringLiterals")];

        let plugins = enabled_plugins(&planner).unwrap();

        assert_eq!(plugins.len(), 2);
    }

    #[test]
    fn test_skip_unknown_plugin_errors() {
        let mut planner = build_planner_with_plugins(&["eslint"]);
        planner.settings.check_filters.skips = vec![skip("unknown")];

        let error = enabled_plugins(&planner).unwrap_err();

        assert_eq!(error.to_string(), "Plugin not found: unknown");
    }

    #[test]
    fn test_skip_every_plugin_errors() {
        let mut planner = build_planner_with_plugins(&["eslint", "rubocop"]);
        planner.settings.check_filters.skips = vec![skip("eslint"), skip("rubocop")];

        let error = enabled_plugins(&planner).unwrap_err();

        assert_eq!(error.to_string(), "All enabled plugins were skipped");
    }

    #[test]
    fn test_skip_subtracts_from_filter() {
        let mut planner = build_planner_with_plugins(&["eslint", "rubocop", "shellcheck"]);
        planner.settings.check_filters.filters = vec![skip("eslint"), skip("rubocop")];
        planner.settings.check_filters.skips = vec![skip("rubocop")];

        let plugins = enabled_plugins(&planner).unwrap();

        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].name, "eslint");
    }

    #[test]
    fn test_skip_plugin_outside_filter_is_accepted() {
        let mut planner = build_planner_with_plugins(&["eslint", "rubocop"]);
        planner.settings.check_filters.filters = vec![skip("eslint")];
        planner.settings.check_filters.skips = vec![skip("rubocop")];

        let plugins = enabled_plugins(&planner).unwrap();

        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].name, "eslint");
    }
}
