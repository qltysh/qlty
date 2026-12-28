use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::{source::SourceFetch, Source, SourceFile};
use anyhow::Result;
use qlty_plugins::Plugins;

#[derive(Debug, Clone)]
pub struct DefaultSource {}

impl DefaultSource {
    pub fn plugin_names() -> BTreeSet<String> {
        Plugins::iter()
            .filter_map(|path| {
                let directory = path
                    .strip_prefix("linters/")?
                    .strip_suffix("/plugin.toml")?;
                Some(directory.to_string())
            })
            .collect()
    }
}

impl Source for DefaultSource {
    fn paths(&self) -> Result<Vec<PathBuf>> {
        let mut paths = vec![];

        for file_path in Plugins::iter() {
            paths.push(PathBuf::from(file_path.as_ref()));
        }

        Ok(paths)
    }

    fn get_file(&self, file_name: &Path) -> Result<Option<SourceFile>> {
        let file_path = file_name.to_str().expect("file path is not valid");

        if let Some(embedded_file) = Plugins::get(file_path) {
            Ok(Some(SourceFile {
                path: file_name.to_path_buf(),
                contents: String::from_utf8_lossy(&embedded_file.data).to_string(),
            }))
        } else {
            Ok(None)
        }
    }

    fn clone_box(&self) -> Box<dyn Source> {
        Box::new(self.clone())
    }
}

impl SourceFetch for DefaultSource {
    fn fetch(&self) -> Result<()> {
        Ok(())
    }

    fn clone_box(&self) -> Box<dyn SourceFetch> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::config::{Builder, PluginDef, SystemPlatform};
    use crate::QltyConfig;

    fn default_config() -> QltyConfig {
        Builder::toml_to_config(DefaultSource {}.toml().unwrap()).unwrap()
    }

    #[test]
    fn plugin_names_match_the_built_in_definitions() {
        let defined: BTreeSet<String> = default_config()
            .plugins
            .definitions
            .keys()
            .cloned()
            .collect();

        assert_eq!(DefaultSource::plugin_names(), defined);
    }

    fn unpinned_downloads(config: &QltyConfig, name: &str, plugin: &PluginDef) -> Vec<String> {
        let versions = [&plugin.known_good_version, &plugin.latest_version];

        plugin
            .downloads
            .iter()
            .filter_map(|download_name| config.plugins.downloads.get(download_name))
            .filter(|download| download.verifies_checksums())
            .flat_map(|download| {
                versions.iter().copied().flatten().flat_map(move |version| {
                    download.systems.iter().filter_map(move |system| {
                        download
                            .pinned_sha256(version, system)
                            .is_none()
                            .then(|| format!("{name} {version} {}", system.platform()))
                    })
                })
            })
            .collect()
    }

    #[test]
    fn test_plugin_tomls() {
        let default_source = DefaultSource {};
        let plugin_tomls = default_source.plugin_tomls().unwrap();
        assert!(plugin_tomls.len() > 10);
    }

    #[test]
    fn test_downloads_with_checksums_pin_known_good_and_latest_versions() {
        let config = default_config();

        let unpinned: Vec<String> = config
            .plugins
            .definitions
            .iter()
            .flat_map(|(name, plugin)| unpinned_downloads(&config, name, plugin))
            .collect();

        assert_eq!(unpinned, Vec::<String>::new());
    }

    #[test]
    fn test_terraform_pins_the_known_good_version() {
        let config = default_config();

        assert_eq!(
            config.plugins.downloads["terraform"].sha256["1.16.0"][&SystemPlatform::LinuxX86_64],
            "41d05b927aa174f15d1228c4eba832a323b716c68b415ef5a00179f46cc602d3"
        );
    }
}
