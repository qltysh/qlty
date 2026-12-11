use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::str::FromStr;

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, Hash, Default, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DownloadFileType {
    #[default]
    Executable,
    Targz,
    Tarxz,
    Gz,
    Zip,
}

impl FromStr for DownloadFileType {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "executable" => Ok(DownloadFileType::Executable),
            "targz" => Ok(DownloadFileType::Targz),
            "tarxz" => Ok(DownloadFileType::Tarxz),
            "gz" => Ok(DownloadFileType::Gz),
            "zip" => Ok(DownloadFileType::Zip),
            _ => Err(()),
        }
    }
}

impl std::fmt::Display for DownloadFileType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self)
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, Hash, Default, JsonSchema)]
pub enum OperatingSystem {
    #[default]
    #[serde(rename = "linux")]
    Linux,
    #[serde(rename = "macos")]
    MacOS,
    #[serde(rename = "windows")]
    Windows,
}

impl OperatingSystem {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::MacOS => "macos",
            Self::Windows => "windows",
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, Hash, Default, JsonSchema)]
pub enum Cpu {
    #[default]
    #[serde(rename = "x86_64")]
    X86_64,
    #[serde(rename = "aarch64")]
    Aarch64,
}

impl Cpu {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, Hash, Default, JsonSchema)]
pub struct System {
    pub url: String,
    pub cpu: Cpu,
    pub os: OperatingSystem,
}

impl System {
    pub fn platform(&self) -> SystemPlatform {
        match (&self.os, &self.cpu) {
            (OperatingSystem::Linux, Cpu::X86_64) => SystemPlatform::LinuxX86_64,
            (OperatingSystem::Linux, Cpu::Aarch64) => SystemPlatform::LinuxAarch64,
            (OperatingSystem::MacOS, Cpu::X86_64) => SystemPlatform::MacosX86_64,
            (OperatingSystem::MacOS, Cpu::Aarch64) => SystemPlatform::MacosAarch64,
            (OperatingSystem::Windows, Cpu::X86_64) => SystemPlatform::WindowsX86_64,
            (OperatingSystem::Windows, Cpu::Aarch64) => SystemPlatform::WindowsAarch64,
        }
    }
}

#[derive(
    Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, JsonSchema,
)]
pub enum SystemPlatform {
    #[serde(rename = "linux_x86_64")]
    LinuxX86_64,
    #[serde(rename = "linux_aarch64")]
    LinuxAarch64,
    #[serde(rename = "macos_x86_64")]
    MacosX86_64,
    #[serde(rename = "macos_aarch64")]
    MacosAarch64,
    #[serde(rename = "windows_x86_64")]
    WindowsX86_64,
    #[serde(rename = "windows_aarch64")]
    WindowsAarch64,
}

impl SystemPlatform {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "linux_x86_64",
            Self::LinuxAarch64 => "linux_aarch64",
            Self::MacosX86_64 => "macos_x86_64",
            Self::MacosAarch64 => "macos_aarch64",
            Self::WindowsX86_64 => "windows_x86_64",
            Self::WindowsAarch64 => "windows_aarch64",
        }
    }
}

impl std::fmt::Display for SystemPlatform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, Hash, JsonSchema)]
pub struct DownloadDef {
    pub binary_name: Option<String>,

    #[serde(default = "default_strip_components")]
    pub strip_components: usize,

    #[serde(rename = "system")]
    pub systems: Vec<System>,

    /// SHA-256 digests of the downloaded files, by version and then by platform, such as
    /// `linux_x86_64`. Once any are declared, a version without one for the current
    /// platform is not installed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sha256: BTreeMap<String, BTreeMap<SystemPlatform, String>>,
}

impl Default for DownloadDef {
    fn default() -> Self {
        Self {
            binary_name: None,
            strip_components: default_strip_components(),
            systems: vec![],
            sha256: BTreeMap::new(),
        }
    }
}

impl DownloadDef {
    pub fn verifies_checksums(&self) -> bool {
        !self.sha256.is_empty()
    }

    pub fn pinned_sha256(&self, version: &str, system: &System) -> Option<&String> {
        self.sha256
            .get(version)
            .and_then(|platforms| platforms.get(&system.platform()))
    }
}

fn default_strip_components() -> usize {
    1
}
