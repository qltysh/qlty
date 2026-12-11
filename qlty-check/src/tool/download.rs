use super::installations::initialize_installation;
use super::installations::write_to_file;
use super::Tool;
use super::ToolType;
use crate::ui::{ProgressBar, ProgressTask};
use anyhow::Context as _;
use anyhow::{anyhow, bail, Result};
use chrono::Utc;
use console::style;
use flate2::read::GzDecoder;
use itertools::Itertools;
use qlty_analysis::utils::fs::path_to_string;
use qlty_config::config::PluginDef;
use qlty_config::config::{
    Cpu, DownloadDef, DownloadFileType, OperatingSystem, System, SystemPlatform,
};
use qlty_config::http;
use qlty_config::warn_once;
use qlty_types::analysis::v1::Installation;
use sha2::Digest;
use sha2::Sha256;
use std::fmt::Debug;
use std::fs::File;
use std::io::{BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use tar::Archive;
use tempfile::tempfile;
use tracing::{info, trace, warn};

fn download_to_tempfile(url: &str) -> Result<File> {
    info!("Downloading {}", url);
    let response = http::get(url)?
        .call()
        .with_context(|| format!("Error downloading file from {}", url))?;

    let mut reader = response.into_reader();
    let mut file = tempfile().with_context(|| "Failed to create a temporary file")?;

    std::io::copy(&mut reader, &mut file)
        .with_context(|| format!("Failed to download file from {}", url))?;

    file.seek(SeekFrom::Start(0))
        .with_context(|| "Failed to seek to start of temporary file")?;

    Ok(file)
}

use zip::ZipArchive;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[derive(Debug, Clone)]
pub struct Download {
    pub tool_name: String,
    pub version: String,
    def: DownloadDef,
    allow_unverified: bool,
}

impl Download {
    pub fn new(def: &DownloadDef, tool_name: &str, version: &str) -> Self {
        Self {
            def: def.to_owned(),
            tool_name: tool_name.to_string(),
            version: version.to_string(),
            allow_unverified: false,
        }
    }

    pub fn allowing_unverified(mut self, allow_unverified: bool) -> Self {
        self.allow_unverified = allow_unverified;
        self
    }

    fn system(&self) -> Result<&System> {
        self.def
            .systems
            .iter()
            .find(|system| system.cpu == system_arch() && system.os == system_os())
            .ok_or_else(|| {
                anyhow!(
                    "No download URL found for {}@{} on {:?}/{:?}",
                    self.tool_name,
                    self.version,
                    system_os(),
                    system_arch(),
                )
            })
    }

    pub fn url(&self) -> Result<String> {
        Ok(self.system()?.url.replace("${version}", &self.version))
    }

    pub fn binary_name(&self) -> Option<String> {
        self.def.binary_name.clone()
    }

    pub fn file_type(&self) -> DownloadFileType {
        if let Ok(url) = self.url() {
            if url.to_lowercase().ends_with(".tar.gz") {
                DownloadFileType::Targz
            } else if url.ends_with(".tar.xz") {
                DownloadFileType::Tarxz
            } else if url.ends_with(".gz") {
                DownloadFileType::Gz
            } else if url.ends_with(".zip") {
                DownloadFileType::Zip
            } else {
                DownloadFileType::Executable
            }
        } else {
            DownloadFileType::Executable
        }
    }

    fn pinned_sha256(&self) -> Option<&String> {
        self.system()
            .ok()
            .and_then(|system| self.def.pinned_sha256(&self.version, system))
    }

    fn expected_sha256(&self) -> Result<Option<String>> {
        if !self.def.verifies_checksums() {
            return Ok(None);
        }

        if let Some(sha256) = self.pinned_sha256() {
            return Ok(Some(sha256.clone()));
        }

        let platform = self.system()?.platform();

        if self.allow_unverified {
            let message = format!(
                "Installing {} {} on {} without verifying it, because no SHA-256 checksum is pinned for it and allow_unverified_download is set",
                self.tool_name, self.version, platform
            );
            warn!("{}", message);
            warn_once(&format!(
                "{} {}",
                style("WARNING:").bold().yellow(),
                message
            ));
            return Ok(None);
        }

        bail!(
            "No SHA-256 checksum is pinned for {} {} on {}, so it can't be verified. Versions Qlty can verify: {}. Use one of those, or set `allow_unverified_download = true` on the plugin's [[plugin]] entry in qlty.toml (or in the analysis config in Qlty Cloud, if Qlty is using that) to install it without verification.",
            self.tool_name,
            self.version,
            platform,
            self.verifiable_versions(platform)
        )
    }

    fn verifiable_versions(&self, platform: SystemPlatform) -> String {
        self.def
            .sha256
            .iter()
            .filter(|(_, platforms)| platforms.contains_key(&platform))
            .map(|(version, _)| version)
            .join(", ")
    }

    pub fn update_hash(&self, hasher: &mut Sha256, tool_name: &str) -> Result<()> {
        hasher.update(tool_name);
        hasher.update(&self.url()?);
        hasher.update(format!("{:?}", self.file_type()));

        if self.def.verifies_checksums() {
            match self.pinned_sha256() {
                Some(sha256) => hasher.update(sha256),
                None => hasher.update(format!("unverified:{}", self.allow_unverified)),
            }
        }

        Ok(())
    }

    pub fn install(&self, tool: &dyn Tool) -> Result<()> {
        let directory = PathBuf::from(tool.directory());
        let tool_name = tool.name();
        let mut installation = initialize_installation(tool)?;

        let result = self.download_and_install(&directory, &tool_name);

        finalize_installation_from_download_result(self, &mut installation, &result)?;

        result
    }

    fn download_and_install(&self, directory: &Path, tool_name: &str) -> Result<()> {
        let expected_sha256 = self.expected_sha256()?;
        let file = download_to_tempfile(&self.url()?)?;
        self.install_file(file, directory, tool_name, expected_sha256.as_deref())
    }

    fn install_file(
        &self,
        mut file: File,
        directory: &Path,
        tool_name: &str,
        expected_sha256: Option<&str>,
    ) -> Result<()> {
        if let Some(expected_sha256) = expected_sha256 {
            self.verify_sha256(&mut file, expected_sha256)?;
        }

        match self.file_type() {
            DownloadFileType::Executable => self.install_executable(file, directory, tool_name),
            DownloadFileType::Targz => self.install_targz(file, directory),
            DownloadFileType::Tarxz => self.install_tarxz(file, directory),
            DownloadFileType::Gz => self.install_gz(file, directory, tool_name),
            DownloadFileType::Zip => self.install_zip(file, directory),
        }
    }

    fn verify_sha256(&self, file: &mut File, expected_sha256: &str) -> Result<()> {
        let mut hasher = Sha256::new();
        std::io::copy(file, &mut hasher).context("Failed to read the downloaded file")?;
        file.seek(SeekFrom::Start(0))
            .context("Failed to seek to start of the downloaded file")?;
        let actual_sha256 = format!("{:x}", hasher.finalize());

        if !actual_sha256.eq_ignore_ascii_case(expected_sha256) {
            bail!(
                "SHA-256 mismatch for {} {} downloaded from {}: expected {}, got {}",
                self.tool_name,
                self.version,
                self.url()?,
                expected_sha256,
                actual_sha256
            );
        }

        info!(
            "Verified the SHA-256 of {} {}: {}",
            self.tool_name, self.version, actual_sha256
        );
        Ok(())
    }

    fn install_executable(
        &self,
        mut download: File,
        directory: &Path,
        tool_name: &str,
    ) -> Result<()> {
        let mut binary_name = self.binary_name().unwrap_or(tool_name.to_string());

        if cfg!(windows) && self.url()?.ends_with(".exe") {
            let mut binary_name_path = PathBuf::from(binary_name);
            binary_name_path.set_extension("exe");
            binary_name = path_to_string(binary_name_path);
        }

        let binary_path = directory.join(&binary_name);

        info!("Installing (binary) to {}", binary_path.display());

        let mut file = File::create(&binary_path)
            .with_context(|| format!("Error creating file at {}", binary_path.display()))?;

        std::io::copy(&mut download, &mut file).with_context(|| {
            format!("Error copying downloaded data to {}", binary_path.display())
        })?;

        #[cfg(unix)]
        {
            let mut perms = file
                .metadata()
                .with_context(|| {
                    format!("Error retrieving metadata for {}", binary_path.display())
                })?
                .permissions();

            perms.set_mode(0o755);

            file.set_permissions(perms).with_context(|| {
                format!("Error setting permissions for {}", binary_path.display())
            })?;
        }
        Ok(())
    }

    fn install_gz(&self, download: File, directory: &Path, tool_name: &str) -> Result<()> {
        let binary_name = self.binary_name().unwrap_or(tool_name.to_string());
        let binary_path = directory.join(binary_name);

        info!("Extracting to {}", binary_path.display());
        let mut decoder = GzDecoder::new(download);

        let mut file = File::create(&binary_path)
            .with_context(|| format!("Error creating file at {}", binary_path.display()))?;

        std::io::copy(&mut decoder, &mut file)
            .with_context(|| format!("Error decompressing gz to {}", binary_path.display()))?;

        #[cfg(unix)]
        {
            let mut perms = file
                .metadata()
                .with_context(|| {
                    format!("Error retrieving metadata for {}", binary_path.display())
                })?
                .permissions();

            perms.set_mode(0o755);

            file.set_permissions(perms).with_context(|| {
                format!("Error setting permissions for {}", binary_path.display())
            })?;
        }

        Ok(())
    }

    fn install_targz(&self, download: File, directory: &Path) -> Result<()> {
        let url = self.url()?;
        let tar = GzDecoder::new(download);
        let mut archive = Archive::new(tar);
        self.extract_archive(&mut archive, directory)
            .with_context(|| format!("Error extracting tar.gz archive from {}", url))?;
        Ok(())
    }

    fn install_tarxz(&self, download: File, directory: &Path) -> Result<()> {
        let url = self.url()?;
        let mut reader = BufReader::new(download);
        let mut tar: Vec<u8> = Vec::new();

        lzma_rs::xz_decompress(&mut reader, &mut tar)
            .with_context(|| format!("Failed to decompress xz file from {}", url))?;

        let mut archive = Archive::new(tar.as_slice());

        self.extract_archive(&mut archive, directory)
            .with_context(|| format!("Failed to extract tar archive from {}", url))
    }

    fn extract_archive<R: std::io::Read>(
        &self,
        archive: &mut Archive<R>,
        destination: &Path,
    ) -> Result<()> {
        info!("Extracting to {}", destination.display());
        for entry in archive.entries()? {
            let mut entry = entry?;
            let path = entry.path()?;
            let stripped_path = strip_components(&path, self.def.strip_components);
            let full_path = destination.join(stripped_path);

            // Ensure the full path is still within the destination directory
            if !full_path.starts_with(destination) {
                warn!("Skipping {}", full_path.display());
                continue; // Skip entries with path traversal issues
            }

            if full_path.is_dir() {
                trace!("Creating directory {}", full_path.display());
                std::fs::create_dir_all(&full_path)?;
            } else {
                if let Some(parent) = full_path.parent() {
                    if parent.is_dir() {
                        trace!("Parent exists {}", parent.display());
                    } else {
                        trace!("Creating directory {}", parent.display());
                        std::fs::create_dir_all(parent)?;
                    }
                }

                trace!("Extracting {}", full_path.display());
                entry.unpack(&full_path)?;
            }
        }
        Ok(())
    }

    fn install_zip(&self, download: File, directory: &Path) -> Result<()> {
        let url = self.url()?;
        self.extract_zip(download, directory)
            .with_context(|| format!("Failed to extract zip archive from {}", url))
    }

    fn extract_zip(&self, file: File, directory: &Path) -> Result<()> {
        info!("Extracting zip to {}", directory.display());
        let mut archive =
            ZipArchive::new(file).map_err(|e| anyhow!("Failed to open zip archive: {}", e))?;

        let mut strip_component_count = 0;
        let strip_component = {
            let file_names = archive
                .file_names()
                .collect::<Result<Vec<_>, _>>()
                .context("Failed to read file names in zip archive")?;
            file_names.len() > 1
                && file_names
                    .iter()
                    .map(|f| Path::new(f.as_ref()).components().next())
                    .all_equal()
        };

        if strip_component {
            strip_component_count = 1;
            let first_entry = archive.by_index(0)?;
            let enclosed_name = first_entry
                .enclosed_name()
                .ok_or_else(|| anyhow!("Invalid path in zip archive"))?;
            let first_component = enclosed_name
                .components()
                .next()
                .ok_or_else(|| anyhow!("Empty path component in zip archive"))?;

            trace!(
                "Detected shared root directory in zip, stripping: {}",
                path_to_string(first_component)
            );
        }

        for i in 0..archive.len() {
            let mut file = archive.by_index(i)?;
            let outpath = match file.enclosed_name() {
                Some(path) => {
                    let stripped_path = strip_components(&path, strip_component_count);
                    directory.join(stripped_path)
                }
                None => continue,
            };

            trace!(
                "extract_zip: Extracting file {:?} -> {:?}",
                file.name(),
                outpath
            );
            if file.is_dir() {
                std::fs::create_dir_all(&outpath)?;
                trace!("extract_zip: Creating directory {}", outpath.display());
            } else {
                if let Some(p) = outpath.parent() {
                    if !p.exists() {
                        std::fs::create_dir_all(p)?;
                        trace!("extract_zip: Creating directory {}", p.display());
                    }
                }

                let mut outfile = File::create(&outpath)?;
                std::io::copy(&mut file, &mut outfile)?;
                trace!("extract_zip: Extracting file {}", outpath.display());

                #[cfg(unix)]
                {
                    if let Some(mode) = file.unix_mode() {
                        std::fs::set_permissions(&outpath, std::fs::Permissions::from_mode(mode))?;
                    }
                }
            }
        }

        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct DownloadTool {
    pub plugin_name: String,
    pub download: Download,
    pub plugin: PluginDef,
}

impl Tool for DownloadTool {
    fn name(&self) -> String {
        match self.download.binary_name() {
            Some(name) => name,
            None => self.plugin_name.clone(),
        }
    }

    fn tool_type(&self) -> ToolType {
        ToolType::Download
    }

    fn version(&self) -> Option<String> {
        Some(self.download.version.clone())
    }

    fn version_command(&self) -> Option<String> {
        self.plugin.version_command.clone()
    }

    fn version_regex(&self) -> String {
        self.plugin.version_regex.clone()
    }

    fn update_hash(&self, sha: &mut sha2::Sha256) -> Result<()> {
        self.download.update_hash(sha, &self.name())?;
        Ok(())
    }

    fn install(&self, task: &ProgressTask) -> Result<()> {
        task.set_message(&format!("Installing {}", self.name()));
        self.download.install(self)?;

        Ok(())
    }

    fn extra_env_paths(&self) -> Result<Vec<String>> {
        Ok(vec![self.directory()])
    }

    fn clone_box(&self) -> Box<dyn Tool> {
        Box::new(self.clone())
    }

    fn plugin(&self) -> Option<PluginDef> {
        Some(self.plugin.clone())
    }
}

pub fn system_arch() -> Cpu {
    match std::env::consts::ARCH {
        "x86_64" => Cpu::X86_64,
        "aarch64" => Cpu::Aarch64,
        _ => Cpu::X86_64,
    }
}

pub fn system_os() -> OperatingSystem {
    match std::env::consts::OS {
        "linux" => OperatingSystem::Linux,
        "macos" => OperatingSystem::MacOS,
        "windows" => OperatingSystem::Windows,
        _ => OperatingSystem::Linux,
    }
}

fn strip_components(path: &Path, n: usize) -> PathBuf {
    path.components()
        .skip(n)
        .fold(PathBuf::new(), |mut acc, comp| {
            acc.push(comp);
            acc
        })
        .to_path_buf()
}

fn finalize_installation_from_download_result(
    download: &Download,
    installation: &mut Installation,
    result: &Result<()>,
) -> Result<()> {
    installation.download_url = Some(download.url()?);
    installation.download_file_type = Some(download.file_type().to_string());
    installation.download_binary_name = download.binary_name();

    if result.is_ok() {
        installation.download_success = Some(true);
    } else {
        installation.download_success = Some(false);
    }
    installation.finished_at = Some(Utc::now().into());
    write_to_file(installation);

    Ok(())
}

#[cfg(test)]
mod test {
    use super::*;
    use std::collections::BTreeMap;
    use std::io::Write;
    use tempfile::tempdir;
    use zip::{write::SimpleFileOptions, ZipWriter};

    const BINARY_SHA256: &str = "9a3a45d01531a20e89ac6ae10b0b0beb0492acd7216a368aa062d1a5fecaf9cd";
    const TAMPERED_SHA256: &str =
        "d121be3103007b41edf96f8262925f8c7d61894afe9a041843b631f69445bc57";

    fn host_system() -> System {
        System {
            url: "https://example.com/tool-${version}".to_string(),
            cpu: system_arch(),
            os: system_os(),
        }
    }

    fn pinned_download(version: &str) -> Download {
        let system = host_system();
        let def = DownloadDef {
            sha256: BTreeMap::from([(
                "1.0.0".to_string(),
                BTreeMap::from([(system.platform(), BINARY_SHA256.to_string())]),
            )]),
            systems: vec![system],
            ..Default::default()
        };
        Download::new(&def, "tool", version)
    }

    fn unpinned_download() -> Download {
        let def = DownloadDef {
            systems: vec![host_system()],
            ..Default::default()
        };
        Download::new(&def, "tool", "1.0.0")
    }

    fn unpinned_version_error() -> String {
        format!(
            "No SHA-256 checksum is pinned for tool 2.0.0 on {}, so it can't be verified. Versions Qlty can verify: 1.0.0. Use one of those, or set `allow_unverified_download = true` on the plugin's [[plugin]] entry in qlty.toml (or in the analysis config in Qlty Cloud, if Qlty is using that) to install it without verification.",
            host_system().platform()
        )
    }

    fn fingerprint(download: &Download) -> String {
        let mut hasher = Sha256::new();
        download.update_hash(&mut hasher, "tool").unwrap();
        format!("{:x}", hasher.finalize())
    }

    fn fingerprint_without_checksums(version: &str) -> String {
        let hasher = Sha256::new()
            .chain_update("tool")
            .chain_update(format!("https://example.com/tool-{version}"))
            .chain_update("Executable");
        format!("{:x}", hasher.finalize())
    }

    fn file_containing(contents: &[u8]) -> File {
        let mut file = tempfile().unwrap();
        file.write_all(contents).unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        file
    }

    fn download_from(url: &str) -> Download {
        let def = DownloadDef {
            systems: vec![System {
                url: url.to_string(),
                cpu: system_arch(),
                os: system_os(),
            }],
            ..Default::default()
        };
        Download::new(&def, "tool", "1.0.0")
    }

    fn tar_archive() -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(6);
        header.set_mode(0o755);
        builder
            .append_data(&mut header, "tool-1.0.0/bin/tool", "binary".as_bytes())
            .unwrap();
        builder.into_inner().unwrap()
    }

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    fn xz(bytes: &[u8]) -> Vec<u8> {
        let mut compressed = Vec::new();
        lzma_rs::xz_compress(&mut &bytes[..], &mut compressed).unwrap();
        compressed
    }

    fn zip_archive(entries: &[(&str, &str)]) -> File {
        let mut writer = ZipWriter::new(tempfile().unwrap());
        let options = SimpleFileOptions::default().unix_permissions(0o755);
        for (name, contents) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(contents.as_bytes()).unwrap();
        }
        let mut file = writer.finish().unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        file
    }

    fn download() -> Download {
        Download::new(&DownloadDef::default(), "tool", "1.0.0")
    }

    #[test]
    fn extract_zip_strips_a_shared_root_directory() {
        let directory = tempdir().unwrap();
        let archive = zip_archive(&[
            ("tool-1.0.0/bin/tool", "binary"),
            ("tool-1.0.0/README", "readme"),
        ]);

        download().extract_zip(archive, directory.path()).unwrap();

        assert_eq!(
            std::fs::read_to_string(directory.path().join("bin/tool")).unwrap(),
            "binary"
        );
        assert_eq!(
            std::fs::read_to_string(directory.path().join("README")).unwrap(),
            "readme"
        );
    }

    #[test]
    fn extract_zip_keeps_paths_without_a_shared_root() {
        let directory = tempdir().unwrap();
        let archive = zip_archive(&[("tool", "binary"), ("README", "readme")]);

        download().extract_zip(archive, directory.path()).unwrap();

        assert_eq!(
            std::fs::read_to_string(directory.path().join("tool")).unwrap(),
            "binary"
        );
        assert_eq!(
            std::fs::read_to_string(directory.path().join("README")).unwrap(),
            "readme"
        );
    }

    #[cfg(unix)]
    #[test]
    fn extract_zip_applies_unix_permissions() {
        let directory = tempdir().unwrap();
        let archive = zip_archive(&[("tool", "binary")]);

        download().extract_zip(archive, directory.path()).unwrap();

        let mode = std::fs::metadata(directory.path().join("tool"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    #[test]
    fn expected_sha256_is_the_pinned_checksum() {
        assert_eq!(
            pinned_download("1.0.0").expected_sha256().unwrap(),
            Some(BINARY_SHA256.to_string())
        );
    }

    #[test]
    fn expected_sha256_rejects_a_version_without_a_pinned_checksum() {
        let error = pinned_download("2.0.0").expected_sha256().unwrap_err();

        assert_eq!(error.to_string(), unpinned_version_error());
    }

    #[test]
    fn download_and_install_refuses_an_unpinned_version_before_downloading() {
        let directory = tempdir().unwrap();

        let error = pinned_download("2.0.0")
            .download_and_install(directory.path(), "tool")
            .unwrap_err();

        assert_eq!(error.to_string(), unpinned_version_error());
    }

    #[test]
    fn expected_sha256_allows_an_unpinned_version_when_unverified_downloads_are_allowed() {
        assert_eq!(
            pinned_download("2.0.0")
                .allowing_unverified(true)
                .expected_sha256()
                .unwrap(),
            None
        );
    }

    #[test]
    fn expected_sha256_is_none_for_a_download_without_checksums() {
        assert_eq!(unpinned_download().expected_sha256().unwrap(), None);
    }

    #[test]
    fn install_file_installs_a_download_matching_its_checksum() {
        let directory = tempdir().unwrap();

        pinned_download("1.0.0")
            .install_file(
                file_containing(b"binary"),
                directory.path(),
                "tool",
                Some(BINARY_SHA256),
            )
            .unwrap();

        assert_eq!(
            std::fs::read_to_string(directory.path().join("tool")).unwrap(),
            "binary"
        );
    }

    #[test]
    fn install_file_rejects_a_download_not_matching_its_checksum() {
        let directory = tempdir().unwrap();

        let error = pinned_download("1.0.0")
            .install_file(
                file_containing(b"tampered"),
                directory.path(),
                "tool",
                Some(BINARY_SHA256),
            )
            .unwrap_err();

        assert_eq!(
            error.to_string(),
            format!(
                "SHA-256 mismatch for tool 1.0.0 downloaded from https://example.com/tool-1.0.0: expected {BINARY_SHA256}, got {TAMPERED_SHA256}"
            )
        );
    }

    #[test]
    fn install_file_writes_nothing_when_the_checksum_does_not_match() {
        let directory = tempdir().unwrap();

        pinned_download("1.0.0")
            .install_file(
                file_containing(b"tampered"),
                directory.path(),
                "tool",
                Some(BINARY_SHA256),
            )
            .unwrap_err();

        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    }

    #[test]
    fn update_hash_includes_the_pinned_checksum() {
        assert_ne!(
            fingerprint(&pinned_download("1.0.0")),
            fingerprint_without_checksums("1.0.0")
        );
    }

    #[test]
    fn update_hash_is_unchanged_for_a_download_without_checksums() {
        assert_eq!(
            fingerprint(&unpinned_download()),
            fingerprint_without_checksums("1.0.0")
        );
    }

    #[test]
    fn update_hash_marks_an_unverified_install() {
        assert_ne!(
            fingerprint(&pinned_download("2.0.0").allowing_unverified(true)),
            fingerprint_without_checksums("2.0.0")
        );
    }

    #[test]
    fn update_hash_separates_unverified_installs_by_whether_they_are_allowed() {
        assert_ne!(
            fingerprint(&pinned_download("2.0.0").allowing_unverified(true)),
            fingerprint(&pinned_download("2.0.0"))
        );
    }

    #[test]
    fn url_fails_without_a_download_for_this_platform() {
        let error = download().url().unwrap_err();

        assert_eq!(
            error.to_string(),
            format!(
                "No download URL found for tool@1.0.0 on {:?}/{:?}",
                system_os(),
                system_arch()
            )
        );
    }

    #[test]
    fn install_file_extracts_a_tar_gz_download() {
        let directory = tempdir().unwrap();

        download_from("https://example.com/tool.tar.gz")
            .install_file(
                file_containing(&gzip(&tar_archive())),
                directory.path(),
                "tool",
                None,
            )
            .unwrap();

        assert_eq!(
            std::fs::read_to_string(directory.path().join("bin/tool")).unwrap(),
            "binary"
        );
    }

    #[test]
    fn install_file_extracts_a_tar_xz_download() {
        let directory = tempdir().unwrap();

        download_from("https://example.com/tool.tar.xz")
            .install_file(
                file_containing(&xz(&tar_archive())),
                directory.path(),
                "tool",
                None,
            )
            .unwrap();

        assert_eq!(
            std::fs::read_to_string(directory.path().join("bin/tool")).unwrap(),
            "binary"
        );
    }

    #[test]
    fn install_file_decompresses_a_gz_download() {
        let directory = tempdir().unwrap();

        download_from("https://example.com/tool.gz")
            .install_file(
                file_containing(&gzip(b"binary")),
                directory.path(),
                "tool",
                None,
            )
            .unwrap();

        assert_eq!(
            std::fs::read_to_string(directory.path().join("tool")).unwrap(),
            "binary"
        );
    }

    #[test]
    fn install_file_extracts_a_zip_download() {
        let directory = tempdir().unwrap();

        download_from("https://example.com/tool.zip")
            .install_file(
                zip_archive(&[("tool", "binary")]),
                directory.path(),
                "tool",
                None,
            )
            .unwrap();

        assert_eq!(
            std::fs::read_to_string(directory.path().join("tool")).unwrap(),
            "binary"
        );
    }
}
