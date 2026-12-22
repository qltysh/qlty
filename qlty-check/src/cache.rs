use crate::planner::config_files::PluginConfigFile;
use crate::planner::target::Target;
use crate::tool::Tool;
use crate::CheckFilters;
use anyhow::{Context, Result};
use git2::{Repository, Status};
use itertools::Itertools;
use prost::Message;
use qlty_analysis::cache::{Cache, CacheKey, HashDigest};
use qlty_config::config::PluginDef;
use qlty_config::version::QLTY_VERSION;
use qlty_config::Workspace;
use qlty_types::analysis::v1::Issue;
use std::sync::{Arc, OnceLock};
use std::{
    collections::HashMap,
    fmt::Debug,
    path::{Path, PathBuf},
};
use tracing::trace;

#[derive(Debug, Clone)]
pub struct IssueCache {
    pub cache: Box<dyn Cache>,
    repository: Arc<OnceLock<Arc<RepositoryState>>>,
}

impl IssueCache {
    pub fn new(cache: Box<dyn Cache>) -> Self {
        Self {
            cache,
            repository: Arc::new(OnceLock::new()),
        }
    }

    pub fn repository(&self) -> Arc<RepositoryState> {
        self.repository
            .get_or_init(|| Arc::new(RepositoryState::compute()))
            .clone()
    }

    pub fn read(
        &self,
        plugin_name: &str,
        cache_key: &IssuesCacheKey,
    ) -> Result<Option<IssuesCacheHit>> {
        trace!(
            "IssueCache read for {}: {:?}",
            cache_key.hexdigest(),
            cache_key
        );
        let result = self.cache.read(cache_key)?;

        match result {
            Some(contents) => Ok(Some(IssuesCacheHit {
                plugin_name: plugin_name.to_string(),
                cache_key: cache_key.clone(),
                issues: self.contents_to_issues(&contents),
            })),
            None => Ok(None),
        }
    }

    pub fn write(&self, cache_key: &IssuesCacheKey, issues: &[Issue]) -> Result<()> {
        trace!(
            "IssueCache write for {} ({} issues): {:?}",
            cache_key.hexdigest(),
            issues.len(),
            cache_key
        );
        let contents = self.issues_to_contents(issues);
        self.cache.write(cache_key, &contents)?;
        Ok(())
    }

    fn issues_to_contents(&self, issues: &[Issue]) -> Vec<u8> {
        if issues.is_empty() {
            return vec![];
        }

        let mut contents = vec![];

        for issue in issues {
            let mut buffer = Vec::new();
            issue.encode_length_delimited(&mut buffer).unwrap();
            contents.extend(buffer);
        }

        contents
    }

    fn contents_to_issues(&self, contents: &[u8]) -> Vec<Issue> {
        if contents.is_empty() {
            return vec![];
        }

        let mut issues = vec![];
        let mut reader = std::io::Cursor::new(contents);

        while let Ok(issue) = Issue::decode_length_delimited(&mut reader) {
            issues.push(issue)
        }

        issues
    }
}

#[derive(Debug, Clone)]
pub struct IssuesCacheHit {
    pub plugin_name: String,
    pub cache_key: IssuesCacheKey,
    pub issues: Vec<Issue>,
}

/// Repository facts which are shared by every cache key within a run. Computing
/// `dirty_paths` walks the whole working tree, so it is computed lazily on first
/// use and shared from there on.
#[derive(Debug, Clone, Default)]
pub struct RepositoryState {
    tree_sha: Option<String>,
    dirty_paths: Vec<PathBuf>,
}

impl RepositoryState {
    fn compute() -> Self {
        match Workspace::new().and_then(|workspace| workspace.repo()) {
            Ok(repository) => Self {
                tree_sha: Self::repository_sha(&repository).ok(),
                dirty_paths: Self::collect_dirty_paths(&repository),
            },
            Err(_) => Self::default(),
        }
    }

    fn repository_sha(repo: &Repository) -> Result<String> {
        Ok(repo
            .head()?
            .resolve()?
            .target()
            .context("missing target")?
            .to_string())
    }

    fn collect_dirty_paths(repo: &Repository) -> Vec<PathBuf> {
        if let Ok(statuses) = repo.statuses(None) {
            statuses
                .iter()
                .filter(|entry| entry.status() != Status::CURRENT && entry.path().is_some())
                .flat_map(|entry| entry.path().map(PathBuf::from))
                .collect::<Vec<PathBuf>>()
        } else {
            vec![]
        }
    }
}

#[derive(Debug, Clone)]
pub struct IssuesCacheKey {
    repository: Arc<RepositoryState>,
    pub digest: HashDigest,
}

#[derive(Debug)]
struct InvocationCacheKey {
    qlty_version: String,
    tool: Box<dyn Tool>,
    plugin: Arc<PluginDef>,
    driver_name: String,
    check_filters: CheckFilters,
    affects_cache: HashMap<PathBuf, String>,
    configs: Arc<Vec<PluginConfigFile>>,
}

impl InvocationCacheKey {
    fn build(&self) -> HashDigest {
        let mut digest = HashDigest::new();

        if let Some(runtime) = &self.plugin.runtime {
            digest.add("plugin.runtime", &runtime.to_string());
        }

        if let Some(version) = &self.plugin.version {
            digest.add("plugin.version", version);
        }

        digest.add(
            "plugin.downloads",
            &serde_yaml::to_string(&self.plugin.downloads.iter().sorted().collect_vec()).unwrap(),
        );

        digest.add(
            "plugin.releases",
            &serde_yaml::to_string(&self.plugin.releases.iter().sorted().collect_vec()).unwrap(),
        );

        digest.add(
            "plugin.extra_packages",
            &serde_yaml::to_string(&self.plugin.extra_packages).unwrap(),
        );

        digest.add(
            "plugin.releases",
            &serde_yaml::to_string(&self.plugin.releases.iter().sorted().collect_vec()).unwrap(),
        );

        if let Some(package) = &self.plugin.package {
            digest.add("plugin.package", package);
        }

        if let Some(download_type) = &self.plugin.download_type {
            digest.add("plugin.download_type", download_type);
        }

        for environment in self.plugin.environment.iter().sorted() {
            if environment.list.is_empty() {
                digest.add(
                    &format!("plugin.environment.{}", environment.name),
                    &environment.value,
                );
            } else {
                digest.add(
                    &format!("plugin.environment.{}", environment.name),
                    &serde_yaml::to_string(&environment.list).unwrap(),
                );
            }
        }

        if let Some(prefix) = &self.plugin.prefix {
            digest.add("plugin.prefix", prefix);
        }

        let driver = self.plugin.drivers.get(&self.driver_name).unwrap();

        digest.add("plugin.driver.script", &driver.script);

        if let Some(edition_script) = &driver.edition_script {
            digest.add("plugin.driver.edition_script", edition_script);
        }

        digest.add(
            "plugin.driver.batch_by",
            &serde_yaml::to_string(&driver.batch_by).unwrap(),
        );

        digest.add("plugin.driver.output", &driver.output.to_string());

        digest.add(
            "plugin.driver.output_format",
            &driver.output_format.to_string(),
        );

        if let Some(output_regex) = &driver.output_regex {
            digest.add("plugin.driver.output_regex", output_regex);
        }

        if let Some(output_level) = &driver.output_level {
            digest.add(
                "plugin.driver.output_level",
                &serde_yaml::to_string(output_level).unwrap(),
            );
        }

        if let Some(output_category) = &driver.output_category {
            digest.add(
                "plugin.driver.output_category",
                &serde_yaml::to_string(output_category).unwrap(),
            );
        }

        digest.add(
            "plugin.driver.driver_type",
            &serde_yaml::to_string(&driver.driver_type).unwrap(),
        );

        digest.add("plugin.driver.batch", &driver.batch.to_string());

        digest.add("plugin.driver.max_batch", &driver.max_batch.to_string());

        digest.add(
            "plugin.driver.success_codes",
            &serde_yaml::to_string(&driver.success_codes).unwrap(),
        );

        if !driver.error_messages.is_empty() {
            digest.add(
                "plugin.driver.error_messages",
                &serde_yaml::to_string(&driver.error_messages).unwrap(),
            );
        }

        digest.add(
            "plugin.driver.cache_results",
            &driver.cache_results.to_string(),
        );

        digest.add(
            "plugin.driver.target",
            &serde_yaml::to_string(&driver.target).unwrap(),
        );

        digest.add(
            "plugin.driver.invocation_directory_def",
            &serde_yaml::to_string(&driver.invocation_directory_def).unwrap(),
        );

        if let Some(prepare_script) = &driver.prepare_script {
            digest.add(
                "plugin.driver.prepare_script",
                &serde_yaml::to_string(&prepare_script).unwrap(),
            );
        }

        if let Some(version_matcher) = &driver.version_matcher {
            digest.add(
                "plugin.driver.version_matcher",
                &serde_yaml::to_string(&version_matcher).unwrap(),
            );
        }

        digest.add(
            "plugin.driver.copy_configs_into_tool_install",
            &driver.copy_configs_into_tool_install.to_string(),
        );

        digest.add("qlty_version", &self.qlty_version);
        digest.add("tool", &self.tool.directory());
        digest.add("driver_name", &self.driver_name);

        for filter in &self.check_filters.filters {
            digest.add(&format!("check.filter.{filter}"), "true");
        }

        for skip in &self.check_filters.skips {
            digest.add(&format!("check.skip.{skip}"), "true");
        }

        for config in self.configs.clone().iter().sorted() {
            digest.add(&config.path.to_string_lossy(), &config.contents);
        }

        for (path, contents) in self.affects_cache.iter().sorted() {
            digest.add(&path.to_string_lossy(), contents);
        }

        digest
    }
}

impl IssuesCacheKey {
    pub fn new(
        tool: Box<dyn Tool>,
        plugin: Arc<PluginDef>,
        driver_name: String,
        check_filters: CheckFilters,
        configs: Arc<Vec<PluginConfigFile>>,
        workspace_root: &Path,
        repository: Arc<RepositoryState>,
    ) -> Self {
        let mut cache_busters = HashMap::new();

        for affect_cache in plugin.affects_cache.iter().sorted() {
            let path = PathBuf::from(affect_cache);
            let contents =
                std::fs::read_to_string(workspace_root.join(&path)).unwrap_or("".to_string());
            cache_busters.insert(path, contents);
        }

        Self {
            repository,
            digest: InvocationCacheKey {
                qlty_version: QLTY_VERSION.to_string(),
                tool: tool.clone(),
                plugin: plugin.clone(),
                driver_name,
                check_filters,
                affects_cache: cache_busters,
                configs,
            }
            .build(),
        }
    }

    pub fn add_edition(&mut self, edition: &str) {
        self.digest.add("edition", edition);
    }

    pub fn finalize(&mut self, target: &Target) {
        self.digest.add("target_path", &target.path_string());

        self.digest
            .add("target_contents_size", &target.contents_size.to_string());

        if !self.add_target_sha(target) {
            self.digest.add(
                "target_content_modified",
                &target
                    .content_modified
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_millis()
                    .to_string(),
            );
        }

        self.digest.finalize();
    }

    fn add_target_sha(&mut self, target: &Target) -> bool {
        if let Some(sha) = &self.repository.tree_sha {
            if !self
                .repository
                .dirty_paths
                .iter()
                .any(|path| target.path.starts_with(path))
            {
                self.digest.add("target_sha", sha);
                return true;
            }
        }

        false
    }
}

impl CacheKey for IssuesCacheKey {
    fn hexdigest(&self) -> String {
        self.digest.hexdigest()
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::tool::null_tool::NullTool;
    use qlty_analysis::cache::NullCache;
    use qlty_analysis::WorkspaceEntryKind;
    use qlty_config::config::{DriverBatchBy, DriverDef};
    use std::time::SystemTime;

    fn invocation_digest(driver: DriverDef) -> HashDigest {
        InvocationCacheKey {
            qlty_version: QLTY_VERSION.to_string(),
            tool: Box::new(NullTool::default()),
            plugin: Arc::new(PluginDef {
                drivers: HashMap::from([("format".to_string(), driver)]),
                ..Default::default()
            }),
            driver_name: "format".to_string(),
            check_filters: CheckFilters::default(),
            affects_cache: HashMap::new(),
            configs: Arc::new(vec![]),
        }
        .build()
    }

    fn cache_key(repository: RepositoryState) -> IssuesCacheKey {
        IssuesCacheKey {
            repository: Arc::new(repository),
            digest: HashDigest::new(),
        }
    }

    fn target(path: &str) -> Target {
        Target {
            path: PathBuf::from(path),
            kind: WorkspaceEntryKind::File,
            content_modified: SystemTime::now(),
            contents_size: 0,
            language_name: None,
        }
    }

    #[test]
    fn test_repository_state_is_not_computed_until_requested() {
        let cache = IssueCache::new(Box::new(NullCache {}));

        assert!(cache.repository.get().is_none());
    }

    #[test]
    fn test_repository_state_is_computed_on_first_request() {
        let cache = IssueCache::new(Box::new(NullCache {}));
        cache.repository();

        assert!(cache.repository.get().is_some());
    }

    #[test]
    fn test_cloned_cache_shares_repository_state() {
        let cache = IssueCache::new(Box::new(NullCache {}));
        let clone = cache.clone();

        assert!(Arc::ptr_eq(&cache.repository(), &clone.repository()));
    }

    #[test]
    fn test_clean_target_digests_repository_sha() {
        let mut key = cache_key(RepositoryState {
            tree_sha: Some("abc123".to_string()),
            dirty_paths: vec![PathBuf::from("lib/other.rb")],
        });

        assert!(key.add_target_sha(&target("lib/hello.rb")));
    }

    #[test]
    fn test_dirty_target_does_not_digest_repository_sha() {
        let mut key = cache_key(RepositoryState {
            tree_sha: Some("abc123".to_string()),
            dirty_paths: vec![PathBuf::from("lib/hello.rb")],
        });

        assert!(!key.add_target_sha(&target("lib/hello.rb")));
    }

    #[test]
    fn test_target_under_dirty_directory_does_not_digest_repository_sha() {
        let mut key = cache_key(RepositoryState {
            tree_sha: Some("abc123".to_string()),
            dirty_paths: vec![PathBuf::from("lib")],
        });

        assert!(!key.add_target_sha(&target("lib/hello.rb")));
    }

    #[test]
    fn test_missing_repository_sha_does_not_digest() {
        let mut key = cache_key(RepositoryState {
            tree_sha: None,
            dirty_paths: vec![],
        });

        assert!(!key.add_target_sha(&target("lib/hello.rb")));
    }

    #[test]
    fn test_edition_changes_digest() {
        let repository = RepositoryState {
            tree_sha: Some("abc123".to_string()),
            dirty_paths: vec![],
        };
        let target = target("src/lib.rs");
        let mut key_2018 = cache_key(repository.clone());
        let mut key_2021 = cache_key(repository);

        key_2018.add_edition("2018");
        key_2018.finalize(&target);
        key_2021.add_edition("2021");
        key_2021.finalize(&target);

        assert_ne!(key_2018.hexdigest(), key_2021.hexdigest());
    }

    #[test]
    fn test_invocation_digest_includes_edition_script() {
        let digest = invocation_digest(DriverDef {
            edition_script: Some("--edition ${edition}".to_string()),
            ..Default::default()
        });

        assert_eq!(
            digest.parts.get("plugin.driver.edition_script"),
            Some(&"--edition ${edition}".to_string())
        );
    }

    #[test]
    fn test_invocation_digest_includes_batch_by() {
        let digest = invocation_digest(DriverDef {
            batch_by: DriverBatchBy::CargoEdition,
            ..Default::default()
        });

        assert_eq!(
            digest.parts.get("plugin.driver.batch_by"),
            Some(&"cargo_edition\n".to_string())
        );
    }

    #[test]
    fn test_affects_cache_is_read_from_workspace_root() {
        let workspace = tempfile::tempdir().unwrap();
        let workflows = workspace.path().join(".github/workflows");
        std::fs::create_dir_all(&workflows).unwrap();
        std::fs::write(workflows.join("actions.lock"), "version: 'v0.0.3'\n").unwrap();

        let key = IssuesCacheKey::new(
            Box::new(NullTool::default()),
            Arc::new(PluginDef {
                affects_cache: vec![".github/workflows/actions.lock".to_string()],
                drivers: HashMap::from([("lint".to_string(), DriverDef::default())]),
                ..Default::default()
            }),
            "lint".to_string(),
            CheckFilters::default(),
            Arc::new(vec![]),
            workspace.path(),
            Arc::new(RepositoryState::default()),
        );

        assert_eq!(
            key.digest.parts.get(".github/workflows/actions.lock"),
            Some(&"version: 'v0.0.3'\n".to_string())
        );
    }
}
