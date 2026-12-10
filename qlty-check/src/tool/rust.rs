use std::collections::HashMap;
use std::fmt::Debug;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use anyhow::Result;
use chrono::NaiveDate;
use console::style;
use qlty_config::config::OperatingSystem;
use qlty_config::config::PluginDef;
use qlty_config::config::{Cpu, DownloadDef, System};
use qlty_config::http;
use qlty_config::warn_once;
use tracing::{info, warn};

use super::Tool;
use super::ToolType;
use crate::tool::download::Download;
use crate::tool::RuntimeTool;
use crate::ui::ProgressBar;
use crate::ui::ProgressTask;

const RELEASE_CHECK_TIMEOUT: Duration = Duration::from_secs(3);

// Before toolchain files were read, Qlty's clippy and rustfmt plugins always ran on Rust
// 1.77, so a toolchain older than 1.77 uses Qlty's default instead.
const MINIMUM_RELEASE: (u64, u64) = (1, 77);
const MINIMUM_NIGHTLY_DATE: &str = "2023-12-22";
const MAX_PATCH: u32 = 20;
const MAX_TOOLCHAIN_FILE_BYTES: u64 = 4096;

static PROJECT_VERSIONS: LazyLock<Mutex<HashMap<PathBuf, Option<String>>>> =
    LazyLock::new(Mutex::default);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RustArchive {
    Rust,
    Clippy,
    Rustfmt,
}

impl RustArchive {
    fn name(self) -> &'static str {
        match self {
            RustArchive::Rust => "rust",
            RustArchive::Clippy => "clippy",
            RustArchive::Rustfmt => "rustfmt",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseStatus {
    Published,
    Missing,
    Unknown,
}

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
        self.archive_download(RustArchive::Rust)
    }

    fn archive_download(&self, archive: RustArchive) -> Download {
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
                self.archive_prefix(archive),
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
    fn archive_prefix(&self, archive: RustArchive) -> String {
        let package = archive.name();
        ["nightly", "beta"]
            .iter()
            .find_map(|channel| {
                self.version
                    .strip_prefix(&format!("{channel}-"))
                    .map(|date| format!("{date}/{package}-{channel}"))
            })
            .unwrap_or_else(|| format!("{package}-${{version}}"))
    }

    // Some nightlies ship without clippy or rustfmt. Their component archives are
    // published only when the component built, so check those too.
    fn required_archive_urls(&self) -> Result<Vec<String>> {
        let archives: &[RustArchive] = if self.version.starts_with("nightly-") {
            &[RustArchive::Rust, RustArchive::Clippy, RustArchive::Rustfmt]
        } else {
            &[RustArchive::Rust]
        };

        archives
            .iter()
            .map(|archive| self.archive_download(*archive).url())
            .collect()
    }

    fn version_is_numeric(&self) -> bool {
        self.version.chars().next().unwrap_or_default().is_numeric()
    }
}

/// The Rust version from the project's toolchain file at `root`, resolved once per
/// project so that every Rust plugin uses the same version and the check runs once.
pub fn project_toolchain_version(root: &Path) -> Option<String> {
    cached_version(&PROJECT_VERSIONS, root, is_installed, release_status)
}

fn cached_version(
    cache: &Mutex<HashMap<PathBuf, Option<String>>>,
    root: &Path,
    installed: impl Fn(&Rust) -> bool,
    check_release: impl Fn(&Rust) -> ReleaseStatus,
) -> Option<String> {
    let mut versions = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    versions
        .entry(root.to_path_buf())
        .or_insert_with(|| toolchain_file_version(root, installed, check_release))
        .clone()
}

/// The Rust version that the project's toolchain file at `root` asks for.
/// `rust-toolchain` wins over `rust-toolchain.toml`, as in rustup. As rustup would,
/// `1.85` means the newest installed `1.85.x`, or the newest published one when none
/// is installed.
/// Returns `None` when Qlty's default Rust should run instead, including when the
/// version isn't published, so a typo or a future release doesn't fail the install.
pub fn toolchain_file_version(
    root: &Path,
    installed: impl Fn(&Rust) -> bool,
    check_release: impl Fn(&Rust) -> ReleaseStatus,
) -> Option<String> {
    let (path, channel) = toolchain_channel(root)?;
    let version = requested_version(&path, &channel)?;
    let version = resolve_version(&path, &channel, version, installed, check_release)?;

    info!("Using Rust {} from {}", version, path.display());
    Some(version)
}

fn toolchain_channel(root: &Path) -> Option<(PathBuf, String)> {
    let present: Vec<PathBuf> = ["rust-toolchain", "rust-toolchain.toml"]
        .iter()
        .map(|name| root.join(name))
        .filter(|path| fs::symlink_metadata(path).is_ok())
        .collect();

    let readable = present
        .iter()
        .find_map(|path| read_toolchain_file(root, path).map(|contents| (path, contents)));

    if let Some(unreadable) = present
        .first()
        .filter(|first| readable.as_ref().map(|(path, _)| *path) != Some(*first))
    {
        let instead = readable
            .as_ref()
            .map_or("its default Rust".to_owned(), |(path, _)| {
                format!("{} instead", path.display())
            });
        warn_fallback(format!(
            "Qlty couldn't read {} as a UTF-8 file of at most {} bytes inside the repository, so Qlty uses {}",
            unreadable.display(),
            MAX_TOOLCHAIN_FILE_BYTES,
            instead
        ));
    }

    let (path, contents) = readable?;

    let channel = match contents.parse::<toml::Table>() {
        Ok(table) => table
            .get("toolchain")
            .and_then(|toolchain| toolchain.get("channel"))
            .and_then(|channel| channel.as_str())
            .map(str::to_owned),
        Err(_) if path.ends_with("rust-toolchain") => Some(contents.trim().to_owned()),
        Err(_) => None,
    };

    if channel.is_none() {
        warn_fallback(format!(
            "{} names no Rust channel Qlty can read, so Qlty runs its default Rust",
            path.display()
        ));
    }

    channel.map(|channel| (path.clone(), channel))
}

fn requested_version(path: &Path, channel: &str) -> Option<String> {
    if matches!(channel, "stable" | "beta" | "nightly") {
        info!(
            "{} asks for {} Rust, so Qlty runs its default Rust",
            path.display(),
            channel
        );
        return None;
    }

    let Some(version) = channel_version(channel) else {
        warn_fallback(format!(
            "{} names a Rust toolchain Qlty can't install, so Qlty runs its default Rust. Name a release such as \"1.85.0\" or a dated nightly such as \"nightly-2026-11-01\" instead",
            path.display()
        ));
        return None;
    };

    if is_older_than_minimum(&version) {
        warn_fallback(format!(
            "{} asks for Rust {}, which is older than Rust {}.{}, so Qlty runs its default Rust",
            path.display(),
            channel,
            MINIMUM_RELEASE.0,
            MINIMUM_RELEASE.1
        ));
        return None;
    }

    Some(version)
}

// A version that can't be checked, for example without network access, is kept, so
// the install either works or reports the failure. Falling back instead would switch
// clippy's results between runs whenever the network is unreliable.
fn resolve_version(
    path: &Path,
    channel: &str,
    version: String,
    installed: impl Fn(&Rust) -> bool,
    check_release: impl Fn(&Rust) -> ReleaseStatus,
) -> Option<String> {
    let is_minor_version = version != channel;

    if let Some(newest) = is_minor_version
        .then(|| newest_installed_patch(&version, &installed))
        .flatten()
    {
        return Some(newest);
    }

    let status = check_release(&Rust {
        version: version.clone(),
    });

    if status == ReleaseStatus::Missing {
        warn_fallback(format!(
            "{} asks for Rust {}, which isn't published on static.rust-lang.org, so Qlty runs its default Rust",
            path.display(),
            channel
        ));
        return None;
    }

    if !is_minor_version {
        return Some(version);
    }

    if status == ReleaseStatus::Unknown {
        warn_fallback(format!(
            "{} asks for Rust {}, and Qlty couldn't check whether it is published, so Qlty tries {}",
            path.display(),
            channel,
            version
        ));
        return Some(version);
    }

    match newest_published_patch(&version, &check_release) {
        PatchLookup::Complete(newest) => Some(newest),
        PatchLookup::Partial(newest) => {
            warn_fallback(format!(
                "{} asks for Rust {}, and Qlty couldn't check whether a patch newer than {} is published, so Qlty uses {}",
                path.display(),
                channel,
                newest,
                newest
            ));
            Some(newest)
        }
    }
}

fn read_toolchain_file(root: &Path, path: &Path) -> Option<String> {
    let root = fs::canonicalize(root).ok()?;
    let file = fs::canonicalize(path).ok()?;

    if !file.starts_with(&root) || !fs::metadata(&file).ok()?.is_file() {
        return None;
    }

    let mut contents = String::new();
    fs::File::open(&file)
        .ok()?
        .take(MAX_TOOLCHAIN_FILE_BYTES + 1)
        .read_to_string(&mut contents)
        .ok()?;

    (contents.len() as u64 <= MAX_TOOLCHAIN_FILE_BYTES).then_some(contents)
}

fn warn_fallback(message: String) {
    let message = format!(
        "{message}. To choose the Rust version, set rust under [runtimes.enabled] in qlty.toml"
    );
    warn!("{}", message);
    warn_once(&format!(
        "{} {}",
        style("WARNING:").bold().yellow(),
        message
    ));
}

fn later_patches(version: &str) -> Vec<String> {
    let Some((minor, _)) = version.rsplit_once('.') else {
        return vec![];
    };

    (1..=MAX_PATCH)
        .map(|patch| format!("{minor}.{patch}"))
        .collect()
}

fn newest_installed_patch(version: &str, installed: &impl Fn(&Rust) -> bool) -> Option<String> {
    std::iter::once(version.to_owned())
        .chain(later_patches(version))
        .filter(|candidate| {
            installed(&Rust {
                version: candidate.clone(),
            })
        })
        .last()
}

enum PatchLookup {
    /// Every check finished, so this is the newest published patch.
    Complete(String),
    /// A check failed, so this is the newest patch confirmed before it.
    Partial(String),
}

/// The newest published patch of `version`. Stopping at a confirmed patch when a check
/// fails means the install never asks for a release that doesn't exist and never
/// switches away from the requested minor version; like a toolchain rustup has
/// installed, it stays on that patch afterwards.
fn newest_published_patch(
    version: &str,
    check_release: &impl Fn(&Rust) -> ReleaseStatus,
) -> PatchLookup {
    let mut newest = version.to_owned();

    for candidate in later_patches(version) {
        let status = check_release(&Rust {
            version: candidate.clone(),
        });

        match status {
            ReleaseStatus::Published => newest = candidate,
            ReleaseStatus::Missing => break,
            ReleaseStatus::Unknown => return PatchLookup::Partial(newest),
        }
    }

    PatchLookup::Complete(newest)
}

fn is_installed(rust: &Rust) -> bool {
    rust.download().url().is_ok() && rust.is_installed()
}

fn release_status(rust: &Rust) -> ReleaseStatus {
    checked_release_status(rust, |rust| rust.is_installed(), archive_status)
}

fn checked_release_status(
    rust: &Rust,
    installed: impl Fn(&Rust) -> bool,
    status_of: impl Fn(&str) -> ReleaseStatus,
) -> ReleaseStatus {
    let urls = match rust.required_archive_urls() {
        Ok(urls) => urls,
        Err(error) => {
            warn!(
                "Couldn't check whether Rust {} exists: {}",
                rust.version, error
            );
            return ReleaseStatus::Unknown;
        }
    };

    if installed(rust) {
        return ReleaseStatus::Published;
    }

    let mut statuses = Vec::new();

    for url in &urls {
        let status = status_of(url);
        statuses.push(status);

        if status != ReleaseStatus::Published {
            break;
        }
    }

    combined_status(&statuses)
}

fn combined_status(statuses: &[ReleaseStatus]) -> ReleaseStatus {
    if statuses.contains(&ReleaseStatus::Missing) {
        ReleaseStatus::Missing
    } else if statuses.contains(&ReleaseStatus::Unknown) {
        ReleaseStatus::Unknown
    } else {
        ReleaseStatus::Published
    }
}

fn archive_status(url: &str) -> ReleaseStatus {
    let request = match http::head(url) {
        Ok(request) => request.timeout(RELEASE_CHECK_TIMEOUT),
        Err(error) => {
            warn!("Couldn't check whether {} exists: {}", url, error);
            return ReleaseStatus::Unknown;
        }
    };

    response_status(url, request.call())
}

fn response_status(url: &str, response: Result<ureq::Response, ureq::Error>) -> ReleaseStatus {
    match response {
        Ok(_) => ReleaseStatus::Published,
        Err(ureq::Error::Status(404, _)) => ReleaseStatus::Missing,
        Err(error) => {
            warn!("Couldn't check whether {} exists: {}", url, error);
            ReleaseStatus::Unknown
        }
    }
}

fn channel_version(channel: &str) -> Option<String> {
    if let Some(date) = channel.strip_prefix("nightly-") {
        let is_date = date.len() == 10 && NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok();
        return is_date.then(|| channel.to_owned());
    }

    let parts: Vec<&str> = channel.split('.').collect();
    let is_numeric = parts
        .iter()
        .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()));

    match (is_numeric, parts.len()) {
        (true, 3) => Some(channel.to_owned()),
        (true, 2) => Some(format!("{channel}.0")),
        _ => None,
    }
}

fn is_older_than_minimum(version: &str) -> bool {
    if let Some(date) = version.strip_prefix("nightly-") {
        return date < MINIMUM_NIGHTLY_DATE;
    }

    let mut parts = version
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(u64::MAX));
    let major = parts.next().unwrap_or(u64::MAX);
    let minor = parts.next().unwrap_or(u64::MAX);
    (major, minor) < MINIMUM_RELEASE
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
    use tempfile::tempdir;

    fn published(_rust: &Rust) -> ReleaseStatus {
        ReleaseStatus::Published
    }

    fn none_installed(_rust: &Rust) -> bool {
        false
    }

    fn installed_versions(versions: &'static [&'static str]) -> impl Fn(&Rust) -> bool {
        move |rust| versions.contains(&rust.version.as_str())
    }

    fn statuses(
        known: &'static [(&'static str, ReleaseStatus)],
    ) -> impl Fn(&Rust) -> ReleaseStatus {
        move |rust| {
            known
                .iter()
                .find(|(version, _)| *version == rust.version)
                .map(|(_, status)| *status)
                .unwrap_or(ReleaseStatus::Missing)
        }
    }

    fn minor_version(
        installed: impl Fn(&Rust) -> bool,
        check_release: impl Fn(&Rust) -> ReleaseStatus,
    ) -> Option<String> {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.85\"\n",
        )
        .unwrap();
        toolchain_file_version(dir.path(), installed, check_release)
    }

    fn version_with_status(contents: &str, status: ReleaseStatus) -> Option<String> {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("rust-toolchain.toml"), contents).unwrap();
        toolchain_file_version(dir.path(), none_installed, |_| status)
    }

    fn version_for(contents: &str) -> Option<String> {
        version_with_status(contents, ReleaseStatus::Published)
    }

    #[test]
    fn no_toolchain_file() {
        let dir = tempdir().unwrap();
        assert_eq!(
            toolchain_file_version(dir.path(), none_installed, published),
            None
        );
    }

    #[test]
    fn exact_version() {
        assert_eq!(
            version_for("[toolchain]\nchannel = \"1.85.1\"\n"),
            Some("1.85.1".to_string())
        );
    }

    #[test]
    fn minor_version_uses_newest_published_patch() {
        let check = statuses(&[
            ("1.85.0", ReleaseStatus::Published),
            ("1.85.1", ReleaseStatus::Published),
        ]);
        assert_eq!(
            minor_version(none_installed, check),
            Some("1.85.1".to_string())
        );
    }

    #[test]
    fn minor_version_uses_newest_installed_patch() {
        let installed = installed_versions(&["1.85.0", "1.85.2"]);
        assert_eq!(
            minor_version(installed, published),
            Some("1.85.2".to_string())
        );
    }

    #[test]
    fn minor_version_stops_at_confirmed_patch_when_a_check_fails() {
        let check = statuses(&[
            ("1.85.0", ReleaseStatus::Published),
            ("1.85.1", ReleaseStatus::Published),
            ("1.85.2", ReleaseStatus::Unknown),
            ("1.85.3", ReleaseStatus::Published),
        ]);
        assert_eq!(
            minor_version(none_installed, check),
            Some("1.85.1".to_string())
        );
    }

    #[test]
    fn unchecked_minor_version_uses_first_patch() {
        let check = statuses(&[("1.85.0", ReleaseStatus::Unknown)]);
        assert_eq!(
            minor_version(none_installed, check),
            Some("1.85.0".to_string())
        );
    }

    #[test]
    fn unpublished_minor_version_uses_default() {
        assert_eq!(minor_version(none_installed, statuses(&[])), None);
    }

    #[test]
    fn beta_uses_default() {
        assert_eq!(version_for("[toolchain]\nchannel = \"beta\"\n"), None);
    }

    #[test]
    fn dated_nightly() {
        assert_eq!(
            version_for("[toolchain]\nchannel = \"nightly-2026-11-01\"\n"),
            Some("nightly-2026-11-01".to_string())
        );
    }

    #[test]
    fn stable_uses_default() {
        assert_eq!(version_for("[toolchain]\nchannel = \"stable\"\n"), None);
    }

    #[test]
    fn undated_nightly_uses_default() {
        assert_eq!(version_for("[toolchain]\nchannel = \"nightly\"\n"), None);
    }

    #[test]
    fn custom_toolchain_uses_default() {
        assert_eq!(version_for("[toolchain]\nchannel = \"esp\"\n"), None);
    }

    #[test]
    fn path_toolchain_uses_default() {
        assert_eq!(version_for("[toolchain]\npath = \"/opt/rust\"\n"), None);
    }

    #[test]
    fn legacy_plain_channel() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("rust-toolchain"), "1.80.0\n").unwrap();
        assert_eq!(
            toolchain_file_version(dir.path(), none_installed, published),
            Some("1.80.0".to_string())
        );
    }

    #[test]
    fn legacy_file_wins_over_toml_file() {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("rust-toolchain"),
            "[toolchain]\nchannel = \"1.80.0\"\n",
        )
        .unwrap();
        fs::write(
            dir.path().join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.85.0\"\n",
        )
        .unwrap();
        assert_eq!(
            toolchain_file_version(dir.path(), none_installed, published),
            Some("1.80.0".to_string())
        );
    }

    #[test]
    fn unpublished_version_uses_default() {
        assert_eq!(
            version_with_status(
                "[toolchain]\nchannel = \"1.85.9\"\n",
                ReleaseStatus::Missing
            ),
            None
        );
    }

    #[test]
    fn unknown_release_status_keeps_requested_version() {
        assert_eq!(
            version_with_status(
                "[toolchain]\nchannel = \"1.85.1\"\n",
                ReleaseStatus::Unknown
            ),
            Some("1.85.1".to_string())
        );
    }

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
    fn release_checks_only_its_archive() {
        let rust = Rust {
            version: "1.85.1".to_string(),
        };
        assert_eq!(rust.required_archive_urls().unwrap().len(), 1);
    }

    #[test]
    fn nightly_checks_clippy_archive() {
        let rust = Rust {
            version: "nightly-2026-11-01".to_string(),
        };
        assert!(rust
            .required_archive_urls()
            .unwrap()
            .iter()
            .any(|url| url.contains("/2026-11-01/clippy-nightly-")));
    }

    #[test]
    fn nightly_checks_rustfmt_archive() {
        let rust = Rust {
            version: "nightly-2026-11-01".to_string(),
        };
        assert!(rust
            .required_archive_urls()
            .unwrap()
            .iter()
            .any(|url| url.contains("/2026-11-01/rustfmt-nightly-")));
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
        assert_eq!(rust.archive_prefix(RustArchive::Rust), "rust-${version}");
    }

    #[test]
    fn dated_nightly_archive_prefix() {
        let rust = Rust {
            version: "nightly-2026-11-01".to_string(),
        };
        assert_eq!(
            rust.archive_prefix(RustArchive::Rust),
            "2026-11-01/rust-nightly"
        );
    }

    #[test]
    fn dated_beta_archive_prefix() {
        let rust = Rust {
            version: "beta-2025-11-01".to_string(),
        };
        assert_eq!(
            rust.archive_prefix(RustArchive::Rust),
            "2025-11-01/rust-beta"
        );
    }

    #[test]
    fn download_url_names_a_tarball() {
        let rust = Rust {
            version: "nightly-2026-11-01".to_string(),
        };
        assert!(rust.download().url().unwrap().ends_with(".tar.gz"));
    }

    fn status_response(code: u16) -> Result<ureq::Response, ureq::Error> {
        Err(ureq::Response::new(code, "status", "").unwrap().into())
    }

    #[test]
    fn ok_response_is_published() {
        let response = ureq::Response::new(200, "OK", "");
        assert_eq!(
            response_status("https://example.com", response),
            ReleaseStatus::Published
        );
    }

    #[test]
    fn not_found_response_is_missing() {
        assert_eq!(
            response_status("https://example.com", status_response(404)),
            ReleaseStatus::Missing
        );
    }

    #[test]
    fn forbidden_response_is_unknown() {
        assert_eq!(
            response_status("https://example.com", status_response(403)),
            ReleaseStatus::Unknown
        );
    }

    #[test]
    fn server_error_response_is_unknown() {
        assert_eq!(
            response_status("https://example.com", status_response(503)),
            ReleaseStatus::Unknown
        );
    }

    #[test]
    fn transport_error_is_unknown() {
        let error = std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out");
        assert_eq!(
            response_status("https://example.com", Err(error.into())),
            ReleaseStatus::Unknown
        );
    }

    #[test]
    fn missing_archive_beats_unknown_archive() {
        assert_eq!(
            combined_status(&[
                ReleaseStatus::Unknown,
                ReleaseStatus::Missing,
                ReleaseStatus::Published
            ]),
            ReleaseStatus::Missing
        );
    }

    #[test]
    fn unknown_archive_beats_published_archive() {
        assert_eq!(
            combined_status(&[ReleaseStatus::Published, ReleaseStatus::Unknown]),
            ReleaseStatus::Unknown
        );
    }

    #[test]
    fn all_archives_published_is_published() {
        assert_eq!(
            combined_status(&[ReleaseStatus::Published, ReleaseStatus::Published]),
            ReleaseStatus::Published
        );
    }

    #[test]
    fn project_version_checks_release_once_per_root() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("rust-toolchain"), "1.85.0\n").unwrap();
        let cache = Mutex::default();
        let checks = std::cell::Cell::new(0);
        let check = |_: &Rust| {
            checks.set(checks.get() + 1);
            ReleaseStatus::Published
        };
        cached_version(&cache, dir.path(), none_installed, check);
        cached_version(&cache, dir.path(), none_installed, check);
        assert_eq!(checks.get(), 1);
    }

    #[test]
    fn project_version_reuses_cached_result() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("rust-toolchain"), "1.85.0\n").unwrap();
        let cache = Mutex::default();
        cached_version(&cache, dir.path(), none_installed, published);
        fs::write(dir.path().join("rust-toolchain"), "1.86.0\n").unwrap();
        assert_eq!(
            cached_version(&cache, dir.path(), none_installed, published),
            Some("1.85.0".to_string())
        );
    }

    #[test]
    fn release_older_than_minimum_uses_default() {
        assert_eq!(version_for("[toolchain]\nchannel = \"1.76.0\"\n"), None);
    }

    #[test]
    fn minimum_release_is_used() {
        assert_eq!(
            version_for("[toolchain]\nchannel = \"1.77.0\"\n"),
            Some("1.77.0".to_string())
        );
    }

    #[test]
    fn nightly_older_than_minimum_uses_default() {
        assert_eq!(
            version_for("[toolchain]\nchannel = \"nightly-2023-12-21\"\n"),
            None
        );
    }

    #[test]
    fn minimum_nightly_is_used() {
        assert_eq!(
            version_for("[toolchain]\nchannel = \"nightly-2023-12-22\"\n"),
            Some("nightly-2023-12-22".to_string())
        );
    }

    #[test]
    fn impossible_nightly_date_uses_default() {
        assert_eq!(
            version_for("[toolchain]\nchannel = \"nightly-2026-02-30\"\n"),
            None
        );
    }

    #[test]
    fn oversized_toolchain_file_uses_default() {
        let dir = tempdir().unwrap();
        let padding = " ".repeat(MAX_TOOLCHAIN_FILE_BYTES as usize);
        fs::write(
            dir.path().join("rust-toolchain"),
            format!("1.85.1{padding}"),
        )
        .unwrap();
        assert_eq!(
            toolchain_file_version(dir.path(), none_installed, published),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn toolchain_file_linked_outside_repository_uses_default() {
        let outside = tempdir().unwrap();
        let dir = tempdir().unwrap();
        fs::write(outside.path().join("secret"), "1.85.1\n").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret"),
            dir.path().join("rust-toolchain"),
        )
        .unwrap();
        assert_eq!(
            toolchain_file_version(dir.path(), none_installed, published),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn toolchain_file_linked_inside_repository_is_read() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("toolchain"), "1.85.1\n").unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("toolchain"),
            dir.path().join("rust-toolchain"),
        )
        .unwrap();
        assert_eq!(
            toolchain_file_version(dir.path(), none_installed, published),
            Some("1.85.1".to_string())
        );
    }

    #[test]
    fn unreadable_legacy_file_falls_through_to_toml_file() {
        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join("rust-toolchain")).unwrap();
        fs::write(
            dir.path().join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.85.1\"\n",
        )
        .unwrap();
        assert_eq!(
            toolchain_file_version(dir.path(), none_installed, published),
            Some("1.85.1".to_string())
        );
    }

    #[test]
    fn toolchain_directory_uses_default() {
        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join("rust-toolchain")).unwrap();
        assert_eq!(
            toolchain_file_version(dir.path(), none_installed, published),
            None
        );
    }

    #[test]
    fn non_utf8_toolchain_file_uses_default() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("rust-toolchain"), [0xff, 0xfe, 0x31]).unwrap();
        assert_eq!(
            toolchain_file_version(dir.path(), none_installed, published),
            None
        );
    }

    #[test]
    fn unchecked_minor_version_skips_later_patches() {
        let check = statuses(&[
            ("1.85.0", ReleaseStatus::Unknown),
            ("1.85.1", ReleaseStatus::Published),
        ]);
        assert_eq!(
            minor_version(none_installed, check),
            Some("1.85.0".to_string())
        );
    }

    #[test]
    fn installed_release_skips_archive_checks() {
        let checks = std::cell::Cell::new(0);
        let rust = Rust {
            version: "1.85.1".to_string(),
        };
        checked_release_status(
            &rust,
            |_| true,
            |_| {
                checks.set(checks.get() + 1);
                ReleaseStatus::Missing
            },
        );
        assert_eq!(checks.get(), 0);
    }

    #[test]
    fn installed_release_is_published() {
        let rust = Rust {
            version: "1.85.1".to_string(),
        };
        assert_eq!(
            checked_release_status(&rust, |_| true, |_| ReleaseStatus::Missing),
            ReleaseStatus::Published
        );
    }

    #[test]
    fn nightly_check_stops_at_first_missing_archive() {
        let checks = std::cell::Cell::new(0);
        let rust = Rust {
            version: "nightly-2026-11-01".to_string(),
        };
        checked_release_status(
            &rust,
            |_| false,
            |_| {
                checks.set(checks.get() + 1);
                ReleaseStatus::Missing
            },
        );
        assert_eq!(checks.get(), 1);
    }
}
