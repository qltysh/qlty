use super::Tool;
use super::ToolType;
use crate::tool::download::Download;
use crate::tool::RuntimeTool;
use crate::ui::ProgressBar;
use crate::ui::ProgressTask;
use anyhow::Result;
use qlty_config::config::OperatingSystem;
use qlty_config::config::PluginDef;
use qlty_config::config::{Cpu, DownloadDef, System};
use std::fmt::Debug;

#[derive(Debug, Clone)]
pub struct Rust {
    pub version: String,
}

impl Tool for Rust {
    fn name(&self) -> String {
        "rust".to_string()
    }

    fn tool_type(&self) -> ToolType {
        ToolType::Runtime
    }

    fn update_hash(&self, sha: &mut sha2::Sha256) -> Result<()> {
        self.download().update_hash(sha, &self.name())?;
        Ok(())
    }

    fn version(&self) -> Option<String> {
        Some(self.version.clone())
    }

    fn install(&self, task: &ProgressTask) -> Result<()> {
        let version = if self.version_is_numeric() {
            format!("v{}", self.version)
        } else {
            self.version.clone() // e.g. "nightly"
        };
        task.set_message(&format!("Installing Rust {}", version));
        self.download().install(self)?;
        Ok(())
    }

    fn version_command(&self) -> Option<String> {
        None
    }

    fn clone_box(&self) -> Box<dyn Tool> {
        Box::new(self.clone())
    }
}

impl Rust {
    fn download(&self) -> Download {
        // https://forge.rust-lang.org/infra/other-installation-methods.html#standalone-installers
        let systems = [
            ("x86_64-apple-darwin", Cpu::X86_64, OperatingSystem::MacOS),
            ("aarch64-apple-darwin", Cpu::Aarch64, OperatingSystem::MacOS),
            (
                "x86_64-unknown-linux-gnu",
                Cpu::X86_64,
                OperatingSystem::Linux,
            ),
            (
                "aarch64-unknown-linux-gnu",
                Cpu::Aarch64,
                OperatingSystem::Linux,
            ),
            (
                "x86_64-pc-windows-msvc",
                Cpu::X86_64,
                OperatingSystem::Windows,
            ),
            (
                "aarch64-pc-windows-msvc",
                Cpu::Aarch64,
                OperatingSystem::Windows,
            ),
        ]
        .into_iter()
        .map(|(target, cpu, os)| System {
            url: format!(
                "https://static.rust-lang.org/dist/{}-{}.tar.gz",
                self.archive_prefix(),
                target
            ),
            cpu,
            os,
        })
        .collect();

        Download::new(
            &DownloadDef {
                strip_components: 2,
                systems,
                ..Default::default()
            },
            &self.name(),
            &self.version,
        )
    }

    // A dated nightly or beta such as nightly-2026-11-01 is published under its date.
    fn archive_prefix(&self) -> String {
        ["nightly", "beta"]
            .iter()
            .find_map(|channel| {
                self.version
                    .strip_prefix(&format!("{channel}-"))
                    .map(|date| format!("{date}/rust-{channel}"))
            })
            .unwrap_or_else(|| "rust-${version}".to_string())
    }

    fn version_is_numeric(&self) -> bool {
        self.version.chars().next().unwrap_or_default().is_numeric()
    }
}

impl RuntimeTool for Rust {
    fn package_tool(&self, name: &str, plugin: &PluginDef) -> Box<dyn Tool> {
        Box::new(RustPackage {
            name: name.to_owned(),
            plugin: plugin.clone(),
            runtime: self.clone(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct RustPackage {
    pub name: String,
    pub plugin: PluginDef,
    pub runtime: Rust,
}

impl Tool for RustPackage {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn tool_type(&self) -> ToolType {
        ToolType::RuntimePackage
    }

    fn runtime(&self) -> Option<Box<dyn Tool>> {
        Some(Box::new(self.runtime.clone()))
    }

    fn version(&self) -> Option<String> {
        self.plugin.version.clone()
    }

    fn version_command(&self) -> Option<String> {
        if self.plugin.version_command.is_some() {
            self.plugin.version_command.clone()
        } else {
            // use rustc version if version command is missing
            // prevents breakage of rustfmt and clippy tests
            self.runtime.version_command()
        }
    }

    fn version_regex(&self) -> String {
        self.plugin.version_regex.clone()
    }

    fn install(&self, _task: &ProgressTask) -> Result<()> {
        // Nothing actually to install, packages are installed by the runtime
        Ok(())
    }

    fn extra_env_paths(&self) -> Result<Vec<String>> {
        self.runtime.extra_env_paths()
    }

    fn clone_box(&self) -> Box<dyn Tool> {
        Box::new(self.clone())
    }

    fn plugin(&self) -> Option<PluginDef> {
        Some(self.plugin.clone())
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn release_download_url() {
        let rust = Rust {
            version: "1.85.1".to_string(),
        };
        assert!(rust
            .download()
            .url()
            .unwrap()
            .starts_with("https://static.rust-lang.org/dist/rust-1.85.1-"));
    }

    #[test]
    fn dated_nightly_download_url() {
        let rust = Rust {
            version: "nightly-2026-11-01".to_string(),
        };
        assert!(rust
            .download()
            .url()
            .unwrap()
            .starts_with("https://static.rust-lang.org/dist/2026-11-01/rust-nightly-"));
    }

    #[test]
    fn release_archive_prefix() {
        let rust = Rust {
            version: "1.85.1".to_string(),
        };
        assert_eq!(rust.archive_prefix(), "rust-${version}");
    }

    #[test]
    fn dated_nightly_archive_prefix() {
        let rust = Rust {
            version: "nightly-2026-11-01".to_string(),
        };
        assert_eq!(rust.archive_prefix(), "2026-11-01/rust-nightly");
    }

    #[test]
    fn dated_beta_archive_prefix() {
        let rust = Rust {
            version: "beta-2025-11-01".to_string(),
        };
        assert_eq!(rust.archive_prefix(), "2025-11-01/rust-beta");
    }

    #[test]
    fn download_url_names_a_tarball() {
        let rust = Rust {
            version: "nightly-2026-11-01".to_string(),
        };
        assert!(rust.download().url().unwrap().ends_with(".tar.gz"));
    }
}
