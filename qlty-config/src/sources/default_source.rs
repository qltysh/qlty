use std::path::{Path, PathBuf};

use super::{source::SourceFetch, Source, SourceFile};
use anyhow::Result;
use qlty_plugins::Plugins;

#[derive(Debug, Clone)]
pub struct DefaultSource {}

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
    use crate::config::{Builder, OutputMissing};

    #[test]
    fn test_plugin_tomls() {
        let default_source = DefaultSource {};
        let plugin_tomls = default_source.plugin_tomls().unwrap();
        assert!(plugin_tomls.len() > 10);
    }

    #[test]
    fn clippy_without_output_is_an_error() {
        let config = Builder::toml_to_config(DefaultSource {}.toml().unwrap()).unwrap();
        let clippy = &config.plugins.definitions["clippy"];
        assert_eq!(clippy.drivers["lint"].output_missing, OutputMissing::Error);
    }
}
