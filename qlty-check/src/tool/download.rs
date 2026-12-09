use super::installations::initialize_installation;
use super::installations::write_to_file;
use super::Tool;
use super::ToolType;
use crate::ui::{ProgressBar, ProgressTask};
use anyhow::Context as _;
use anyhow::{anyhow, Result};
use chrono::Utc;
use flate2::read::GzDecoder;
use itertools::Itertools;
use qlty_analysis::utils::fs::path_to_string;
use qlty_config::config::PluginDef;
use qlty_config::config::{Cpu, DownloadDef, DownloadFileType, OperatingSystem};
use qlty_config::http;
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
}

impl Download {
    pub fn new(def: &DownloadDef, tool_name: &str, version: &str) -> Self {
        Self {
            def: def.to_owned(),
            tool_name: tool_name.to_string(),
            version: version.to_string(),
        }
    }

    pub fn url(&self) -> Result<String> {
        Ok(self
            .def
            .systems
            .iter()
            .find(|system| system.cpu == system_arch() && system.os == system_os())
            .map(|system| system.url.clone())
            .ok_or_else(|| {
                anyhow!(
                    "No download URL found for {}@{} on {:?}/{:?}",
                    self.tool_name,
                    self.version,
                    system_os(),
                    system_arch(),
                )
            })?
            .replace("${version}", &self.version))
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

    pub fn update_hash(&self, hasher: &mut Sha256, tool_name: &str) -> Result<()> {
        hasher.update(tool_name);
        hasher.update(&self.url()?);
        hasher.update(format!("{:?}", self.file_type()));
        Ok(())
    }

    pub fn install(&self, tool: &dyn Tool) -> Result<()> {
        let directory = PathBuf::from(tool.directory());
        let tool_name = tool.name();
        let mut installation = initialize_installation(tool)?;

        let result = match self.file_type() {
            DownloadFileType::Executable => self.install_executable(&directory, &tool_name),
            DownloadFileType::Targz => self.install_targz(&directory),
            DownloadFileType::Tarxz => self.install_tarxz(&directory),
            DownloadFileType::Gz => self.install_gz(&directory, &tool_name),
            DownloadFileType::Zip => self.install_zip(&directory),
        };

        finalize_installation_from_download_result(self, &mut installation, &result)?;

        result
    }

    fn install_executable(&self, directory: &Path, tool_name: &str) -> Result<()> {
        let mut binary_name = self.binary_name().unwrap_or(tool_name.to_string());

        if cfg!(windows) && self.url()?.ends_with(".exe") {
            let mut binary_name_path = PathBuf::from(binary_name);
            binary_name_path.set_extension("exe");
            binary_name = path_to_string(binary_name_path);
        }

        let binary_path = directory.join(&binary_name);

        info!(
            "Downloading (binary) {} to {}",
            self.url()?,
            binary_path.display()
        );

        let url = self.url().with_context(|| "Failed to get download URL")?;

        let response = http::get(&url)?
            .call()
            .with_context(|| format!("Error downloading file from {url}"))?;

        let mut reader = response.into_reader();
        let mut file = File::create(&binary_path)
            .with_context(|| format!("Error creating file at {}", binary_path.display()))?;

        std::io::copy(&mut reader, &mut file).with_context(|| {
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

    fn install_gz(&self, directory: &Path, tool_name: &str) -> Result<()> {
        let binary_name = self.binary_name().unwrap_or(tool_name.to_string());
        let binary_path = directory.join(binary_name);
        let url = self.url()?;

        info!("Downloading (gz) {} to {}", url, binary_path.display());

        let temp_file = download_to_tempfile(&url)?;

        info!("Extracting to {}", binary_path.display());
        let mut decoder = GzDecoder::new(temp_file);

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

    fn install_targz(&self, directory: &Path) -> Result<()> {
        let url = self.url()?;
        info!("Downloading (tar.gz) {}", url);

        let temp_file = download_to_tempfile(&url)?;

        let tar = GzDecoder::new(temp_file);
        let mut archive = Archive::new(tar);
        self.extract_archive(&mut archive, directory)
            .with_context(|| format!("Error extracting tar.gz archive from {}", url))?;
        Ok(())
    }

    fn install_tarxz(&self, directory: &Path) -> Result<()> {
        let url = self.url()?;
        info!("Downloading (tar.xz) {}", url);

        let temp_file = download_to_tempfile(&url)?;

        let mut reader = BufReader::new(temp_file);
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

    fn install_zip(&self, directory: &Path) -> Result<()> {
        let url = self.url()?;
        info!("Downloading (zip) {}", url);

        let file = download_to_tempfile(&url)?;

        self.extract_zip(file, directory)
            .with_context(|| format!("Failed to extract zip archive from {}", url))?;
        Ok(())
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
    use std::io::Write;
    use tempfile::tempdir;
    use zip::{write::SimpleFileOptions, ZipWriter};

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
}
