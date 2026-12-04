use std::path::Path;

use anyhow::{Context, Result};
use qlty_config::{
    config::{PluginDef, Runtime},
    QltyConfig,
};

use crate::Tool;

use super::{
    download::{Download, DownloadTool},
    github::{GitHubRelease, GitHubReleaseTool},
    go, java, node,
    null_tool::NullTool,
    php, python, ruby, rust, RuntimeTool,
};

#[derive(Debug, Clone, Copy)]
pub struct ToolBuilder<'a> {
    config: &'a QltyConfig,
    workspace_root: &'a Path,
    plugin_name: &'a str,
    plugin: &'a PluginDef,
    toolchain_file_version: fn(&Path) -> Option<String>,
}

impl ToolBuilder<'_> {
    pub fn new<'a>(
        config: &'a QltyConfig,
        workspace_root: &'a Path,
        plugin_name: &'a str,
        plugin: &'a PluginDef,
    ) -> ToolBuilder<'a> {
        ToolBuilder {
            config,
            workspace_root,
            plugin_name,
            plugin,
            toolchain_file_version: rust::project_toolchain_version,
        }
    }

    // A pin in qlty.toml wins, then the project's Rust toolchain file, then Qlty's default.
    fn runtime_version(&self, runtime: &Runtime) -> Result<String> {
        if let Some(version) = self.config.runtimes.enabled.get(runtime) {
            return Ok(version.clone());
        }

        if *runtime == Runtime::Rust {
            if let Some(version) = (self.toolchain_file_version)(self.workspace_root) {
                return Ok(version);
            }
        }

        Self::latest_runtime_version(runtime)
            .with_context(|| format!("Runtime not found: {}", runtime))
    }

    fn build_runtime_tool(&self, runtime: &Runtime) -> Result<Box<dyn Tool>> {
        let runtime_version = self.runtime_version(runtime)?;

        let runtime = Self::runtime_tool(runtime.to_owned(), &runtime_version);
        let package = runtime.package_tool(self.plugin_name, self.plugin);

        Ok(package)
    }

    fn build_release_tool(
        &self,
        release_name: &str,
        plugin_version: &str,
    ) -> Result<Box<dyn Tool>> {
        let release_def = self
            .config
            .plugins
            .releases
            .get(release_name)
            .with_context(|| {
                format!(
                    "No release definition for plugin {:?} with name {:?}",
                    self.plugin_name, release_name
                )
            })?;

        let runtime = if let Some(runtime) = &self.plugin.runtime {
            let runtime_version = self.runtime_version(runtime)?;

            Some(Self::release_runtime_tool(
                runtime.to_owned(),
                &runtime_version,
            ))
        } else {
            None
        };

        Ok(Box::new(GitHubReleaseTool {
            plugin_name: self.plugin_name.to_string(),
            release: GitHubRelease::new(plugin_version.to_string(), release_def.clone()),
            plugin: self.plugin.clone(),
            runtime,
            ..Default::default()
        }))
    }

    fn build_download_tool(
        &self,
        download_name: &str,
        plugin_version: &str,
    ) -> Result<Box<dyn Tool>> {
        let download_def = self
            .config
            .plugins
            .downloads
            .get(download_name)
            .with_context(|| {
                format!(
                    "No download definition for plugin {:?} with name {:?}",
                    self.plugin_name, download_name
                )
            })?;

        Ok(Box::new(DownloadTool {
            plugin_name: self.plugin_name.to_string(),
            download: Download::new(download_def, download_name, plugin_version),
            plugin: self.plugin.clone(),
        }))
    }
    pub fn build_tool(&self) -> Result<Box<dyn Tool>> {
        let plugin_version = self
            .plugin
            .version
            .clone()
            .with_context(|| format!("No version for plugin {:?}", self.plugin_name))?;

        if let Some(release_name) = self.plugin.releases.first() {
            self.build_release_tool(release_name, &plugin_version)
        } else if let Some(runtime) = &self.plugin.runtime {
            self.build_runtime_tool(runtime)
        } else if let Some(download_name) = self.plugin.downloads.first() {
            self.build_download_tool(download_name, &plugin_version)
        } else {
            Ok(Box::new(NullTool {
                plugin_name: self.plugin_name.to_string(),
                plugin: self.plugin.clone(),
                ..Default::default()
            }))
        }
    }

    fn latest_runtime_version(runtime: &Runtime) -> Option<String> {
        match runtime {
            Runtime::Go => Some("1.22.0".to_owned()),
            Runtime::Node => Some("22.23.4".to_owned()),
            Runtime::Python => Some("3.11.17".to_owned()),
            Runtime::Ruby => Some("3.3.14".to_owned()),
            Runtime::Rust => Some("1.77.2".to_owned()),
            Runtime::Java => Some("25.0.5.1+2".to_owned()),
            Runtime::Php => Some("8.3".to_owned()),
        }
    }

    fn runtime_tool(runtime: Runtime, version: &str) -> Box<dyn RuntimeTool> {
        match runtime {
            Runtime::Node => Box::new(node::NodeJS {
                version: version.to_string(),
            }),
            Runtime::Python => Box::new(python::Python {
                version: version.to_string(),
            }),
            Runtime::Ruby => ruby::Ruby::new_runtime(version),
            Runtime::Go => Box::new(go::Go {
                version: version.to_string(),
            }),
            Runtime::Rust => Box::new(rust::Rust {
                version: version.to_string(),
            }),
            Runtime::Java => Box::new(java::Java {
                version: version.to_string(),
            }),
            Runtime::Php => Box::new(php::Php::new(version)),
        }
    }

    // Since can't cast Box<dyn RuntimeTool> into Box<dyn Tool> directly, we need to
    fn release_runtime_tool(runtime: Runtime, version: &str) -> Box<dyn Tool> {
        match runtime {
            Runtime::Node => Box::new(node::NodeJS {
                version: version.to_string(),
            }),
            Runtime::Python => Box::new(python::Python {
                version: version.to_string(),
            }),
            Runtime::Ruby => ruby::Ruby::new_tool(version),
            Runtime::Go => Box::new(go::Go {
                version: version.to_string(),
            }),
            Runtime::Rust => Box::new(rust::Rust {
                version: version.to_string(),
            }),
            Runtime::Java => Box::new(java::Java {
                version: version.to_string(),
            }),
            Runtime::Php => Box::new(php::Php::new(version)),
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use tempfile::tempdir;

    fn rust_plugin() -> PluginDef {
        PluginDef {
            runtime: Some(Runtime::Rust),
            version: Some("1.82.0".to_string()),
            ..Default::default()
        }
    }

    fn runtime_version(config: &QltyConfig, root: &Path) -> Option<String> {
        let plugin = rust_plugin();
        let builder = ToolBuilder {
            toolchain_file_version: |root| {
                rust::toolchain_file_version(root, |_| false, |_| rust::ReleaseStatus::Published)
            },
            ..ToolBuilder::new(config, root, "clippy", &plugin)
        };
        builder.build_tool().unwrap().runtime().unwrap().version()
    }

    fn write_toolchain_file(root: &Path) {
        std::fs::write(
            root.join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.85.1\"\n",
        )
        .unwrap();
    }

    #[test]
    fn toolchain_file_overrides_default() {
        let dir = tempdir().unwrap();
        write_toolchain_file(dir.path());
        assert_eq!(
            runtime_version(&QltyConfig::default(), dir.path()),
            Some("1.85.1".to_string())
        );
    }

    #[test]
    fn qlty_toml_pin_overrides_toolchain_file() {
        let dir = tempdir().unwrap();
        write_toolchain_file(dir.path());
        let mut config = QltyConfig::default();
        config
            .runtimes
            .enabled
            .insert(Runtime::Rust, "1.90.0".to_string());
        assert_eq!(
            runtime_version(&config, dir.path()),
            Some("1.90.0".to_string())
        );
    }

    #[test]
    fn no_toolchain_file_uses_default() {
        let dir = tempdir().unwrap();
        assert_eq!(
            runtime_version(&QltyConfig::default(), dir.path()),
            ToolBuilder::latest_runtime_version(&Runtime::Rust)
        );
    }
}
