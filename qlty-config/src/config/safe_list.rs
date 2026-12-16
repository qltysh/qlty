use super::{Builder, EnabledPlugin, EnabledRuntimes, PluginsConfig, SourceDef};
use crate::QltyConfig;
use anyhow::Result;
use std::path::{Component, Path, PathBuf};
use toml::Value;

pub fn blocked_settings(toml: &str, root: &Path) -> Result<Vec<String>> {
    let toml = toml.parse::<Value>()?;

    let path_keys = path_keys(&toml);
    if !path_keys.is_empty() {
        return Ok(path_keys);
    }

    let config = Builder::parse_toml_as_config(toml)?;
    Ok(blocked_config_settings(config, root))
}

// config-rs reads a top-level key such as `plugin[0].fetch` as a path, applied in no fixed order.
fn path_keys(toml: &Value) -> Vec<String> {
    let mut keys: Vec<String> = toml
        .as_table()
        .into_iter()
        .flat_map(|table| table.keys())
        .filter(|key| {
            !key.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        })
        .map(|key| key.escape_debug().to_string())
        .collect();
    keys.sort();
    keys
}

fn blocked_config_settings(config: QltyConfig, root: &Path) -> Vec<String> {
    // No `..`, so a new setting doesn't compile until it's allowed or blocked here.
    let QltyConfig {
        config_version: _,
        cli_version: _,
        project_id: _,
        ignore: _,
        exclude: _,
        overrides: _,
        triage: _,
        file_types: _,
        test_patterns: _,
        coverage: _,
        runtimes,
        plugins,
        language: _,
        exclude_patterns: _,
        ignore_patterns: _,
        plugin,
        smells: _,
        source,
    } = config;

    let mut blocked = plugin_definition_settings(&plugins);
    blocked.extend(source.iter().filter_map(blocked_source));
    blocked.extend(runtime_settings(&runtimes));
    blocked.extend(
        plugin
            .into_iter()
            .flat_map(|plugin| enabled_plugin_settings(plugin, root)),
    );
    blocked
}

fn plugin_definition_settings(plugins: &PluginsConfig) -> Vec<String> {
    let PluginsConfig {
        downloads,
        releases,
        definitions,
    } = plugins;

    let mut settings: Vec<String> = definitions
        .keys()
        .map(|name| format!("plugins.definitions.{}", name.escape_debug()))
        .chain(
            downloads
                .keys()
                .map(|name| format!("plugins.downloads.{}", name.escape_debug())),
        )
        .chain(
            releases
                .keys()
                .map(|name| format!("plugins.releases.{}", name.escape_debug())),
        )
        .collect();
    settings.sort();
    settings
}

fn blocked_source(source: &SourceDef) -> Option<String> {
    let SourceDef {
        default,
        directory,
        repository,
        reference,
        branch,
        tag,
        name,
    } = source;

    let qlty_default = *default == Some(true)
        && directory.is_none()
        && repository.is_none()
        && reference.is_none()
        && branch.is_none()
        && tag.is_none();

    (!qlty_default).then(|| match name {
        Some(name) => format!("source {name:?}"),
        None => "source".to_string(),
    })
}

fn runtime_settings(runtimes: &EnabledRuntimes) -> Vec<String> {
    let EnabledRuntimes { enabled } = runtimes;

    let mut settings: Vec<String> = enabled
        .iter()
        .filter(|(_, version)| !is_plain_version(version))
        .map(|(runtime, _)| format!("runtimes.enabled.{runtime}"))
        .collect();
    settings.sort();
    settings
}

fn enabled_plugin_settings(plugin: EnabledPlugin, root: &Path) -> Vec<String> {
    let EnabledPlugin {
        name,
        version,
        package_file,
        extra_packages,
        config_files,
        affects_cache,
        drivers: _,
        mode: _,
        skip_upstream: _,
        triggers: _,
        fetch,
        package_filters,
        prefix,
        allow_unverified_download,
    } = plugin;

    let prefix = PathBuf::from(prefix.unwrap_or_default());
    let package_file_outside_repo = package_file
        .is_some_and(|file| !resolves_in_repo(root, &prefix.join(package_file_path(&file))));

    [
        ("version", !is_plain_version(&version)),
        ("extra_packages", !extra_packages.is_empty()),
        ("config_files", !config_files.is_empty()),
        ("affects_cache", !affects_cache.is_empty()),
        ("fetch", !fetch.is_empty()),
        ("package_filters", !package_filters.is_empty()),
        (
            "allow_unverified_download",
            allow_unverified_download == Some(true),
        ),
        ("prefix", !stays_in_repo(root, &prefix)),
        ("package_file", package_file_outside_repo),
    ]
    .into_iter()
    .filter(|(_, blocked)| *blocked)
    .map(|(setting, _)| format!("plugin {name:?}: {setting}"))
    .collect()
}

fn is_plain_version(version: &str) -> bool {
    version.starts_with(|c: char| c.is_ascii_alphanumeric())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_'))
        && !is_go_pseudo_version(version)
}

// A Go pseudo-version names a commit rather than a release.
fn is_go_pseudo_version(version: &str) -> bool {
    let release = version.split('+').next().unwrap_or(version);
    let Some((rest, hash)) = release.rsplit_once('-') else {
        return false;
    };
    let timestamp = rest.rsplit(['.', '-']).next().unwrap_or_default();

    hash.len() == 12
        && hash.chars().all(|c| c.is_ascii_hexdigit())
        && timestamp.len() == 14
        && timestamp.chars().all(|c| c.is_ascii_digit())
}

// Strips a leading root the way the planner does before it joins the prefix.
fn package_file_path(file: &str) -> &Path {
    let path = Path::new(file);
    let path = path.strip_prefix("/").unwrap_or(path);
    path.strip_prefix("\\").unwrap_or(path)
}

fn resolves_in_repo(root: &Path, path: &Path) -> bool {
    root.join(path).canonicalize().is_ok_and(|resolved| {
        root.canonicalize()
            .is_ok_and(|root| resolved.starts_with(root))
    })
}

fn stays_in_repo(root: &Path, path: &Path) -> bool {
    let only_names = path
        .components()
        .all(|component| matches!(component, Component::Normal(_) | Component::CurDir));

    only_names
        && root.join(path).canonicalize().map_or(true, |resolved| {
            root.canonicalize()
                .is_ok_and(|root| resolved.starts_with(root))
        })
}

#[cfg(test)]
mod test {
    use super::*;
    use tempfile::TempDir;

    fn blocked(toml: &str) -> Vec<String> {
        let root = TempDir::new().unwrap();
        blocked_settings(toml, root.path()).unwrap()
    }

    #[test]
    fn test_settings_on_the_safe_list() {
        let root = TempDir::new().unwrap();
        std::fs::create_dir(root.path().join("web")).unwrap();
        std::fs::write(root.path().join("web/package.json"), "{}").unwrap();

        let toml = r#"
            config_version = "0"
            exclude_patterns = ["vendor/**"]
            test_patterns = ["**/test/**"]

            [smells]
            mode = "comment"

            [smells.boolean_logic]
            threshold = 4

            [[source]]
            name = "default"
            default = true

            [runtimes.enabled]
            node = "22.11.0"
            java = "21.0.5+11"

            [[plugin]]
            name = "eslint"
            version = "9.15.0"
            drivers = ["lint"]
            mode = "block"
            triggers = ["pre-commit"]
            prefix = "web"
            package_file = "package.json"
            allow_unverified_download = false

            [[plugin]]
            name = "trivy"
            version = "latest"

            [[plugin]]
            name = "ruff"

            [[triage]]
            match.plugins = ["eslint"]
            set.level = "low"
        "#;

        assert_eq!(
            blocked_settings(toml, root.path()).unwrap(),
            Vec::<String>::new()
        );
    }

    #[test]
    fn test_plugin_definition() {
        assert_eq!(
            blocked(
                r#"
                [plugins.definitions.semgrep.drivers.lint]
                script = "semgrep"
                "#
            ),
            vec!["plugins.definitions.semgrep"]
        );
    }

    #[test]
    fn test_source_other_than_the_default() {
        assert_eq!(
            blocked(
                r#"
                [[source]]
                name = "acme"
                repository = "https://github.com/acme/plugins"
                tag = "v1"
                "#
            ),
            vec![r#"source "acme""#]
        );
    }

    #[test]
    fn test_default_source_at_a_tag() {
        assert_eq!(
            blocked(
                r#"
                [[source]]
                name = "default"
                default = true
                tag = "v1"
                "#
            ),
            vec![r#"source "default""#]
        );
    }

    #[test]
    fn test_extra_packages() {
        assert_eq!(
            blocked(
                r#"
                [[plugin]]
                name = "eslint"
                extra_packages = ["eslint-plugin-react@7.37.2"]
                "#
            ),
            vec![r#"plugin "eslint": extra_packages"#]
        );
    }

    #[test]
    fn test_config_files() {
        assert_eq!(
            blocked(
                r#"
                [[plugin]]
                name = "eslint"
                config_files = ["eslint.config.js"]
                "#
            ),
            vec![r#"plugin "eslint": config_files"#]
        );
    }

    #[test]
    fn test_fetch() {
        assert_eq!(
            blocked(
                r#"
                [[plugin]]
                name = "eslint"
                fetch = [{ url = "https://example.com/eslint.config.js", path = "eslint.config.js" }]
                "#
            ),
            vec![r#"plugin "eslint": fetch"#]
        );
    }

    #[test]
    fn test_unverified_download() {
        assert_eq!(
            blocked(
                r#"
                [[plugin]]
                name = "trivy"
                allow_unverified_download = true
                "#
            ),
            vec![r#"plugin "trivy": allow_unverified_download"#]
        );
    }

    #[test]
    fn test_plugin_version_with_other_characters() {
        assert_eq!(
            blocked(
                r#"
                [[plugin]]
                name = "eslint"
                version = "9.0/x"
                "#
            ),
            vec![r#"plugin "eslint": version"#]
        );
    }

    #[test]
    fn test_plugin_version_starting_with_a_dash() {
        assert_eq!(
            blocked(
                r#"
                [[plugin]]
                name = "eslint"
                version = "-9.0.0"
                "#
            ),
            vec![r#"plugin "eslint": version"#]
        );
    }

    #[test]
    fn test_runtime_version_with_other_characters() {
        assert_eq!(
            blocked(
                r#"
                [runtimes.enabled]
                ruby = "3.3.0/x"
                "#
            ),
            vec!["runtimes.enabled.ruby"]
        );
    }

    #[test]
    fn test_prefix_outside_the_repo() {
        assert_eq!(
            blocked(
                r#"
                [[plugin]]
                name = "eslint"
                prefix = "../other"
                "#
            ),
            vec![r#"plugin "eslint": prefix"#]
        );
    }

    #[test]
    fn test_absolute_prefix() {
        assert_eq!(
            blocked(
                r#"
                [[plugin]]
                name = "eslint"
                prefix = "/tmp"
                "#
            ),
            vec![r#"plugin "eslint": prefix"#]
        );
    }

    #[test]
    fn test_package_file_outside_the_repo() {
        assert_eq!(
            blocked(
                r#"
                [[plugin]]
                name = "eslint"
                package_file = "../package.json"
                "#
            ),
            vec![r#"plugin "eslint": package_file"#]
        );
    }

    #[test]
    fn test_package_file_from_the_repo_root() {
        let root = TempDir::new().unwrap();
        std::fs::write(root.path().join("package.json"), "{}").unwrap();

        let toml = r#"
            [[plugin]]
            name = "eslint"
            package_file = "/package.json"
        "#;

        assert_eq!(
            blocked_settings(toml, root.path()).unwrap(),
            Vec::<String>::new()
        );
    }

    #[test]
    fn test_package_file_above_the_prefix() {
        let root = TempDir::new().unwrap();
        std::fs::create_dir(root.path().join("web")).unwrap();
        std::fs::write(root.path().join("package.json"), "{}").unwrap();

        let toml = r#"
            [[plugin]]
            name = "eslint"
            prefix = "web"
            package_file = "../package.json"
        "#;

        assert_eq!(
            blocked_settings(toml, root.path()).unwrap(),
            Vec::<String>::new()
        );
    }

    #[test]
    fn test_package_filters() {
        assert_eq!(
            blocked(
                r#"
                [[plugin]]
                name = "rubocop"
                package_filters = ["rubocop"]
                "#
            ),
            vec![r#"plugin "rubocop": package_filters"#]
        );
    }

    #[test]
    fn test_affects_cache() {
        assert_eq!(
            blocked(
                r#"
                [[plugin]]
                name = "eslint"
                affects_cache = ["eslint.config.js"]
                "#
            ),
            vec![r#"plugin "eslint": affects_cache"#]
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_package_file_linked_outside_the_repo() {
        let root = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        std::fs::write(outside.path().join("package.json"), "{}").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("package.json"),
            root.path().join("package.json"),
        )
        .unwrap();

        let toml = r#"
            [[plugin]]
            name = "eslint"
            package_file = "package.json"
        "#;

        assert_eq!(
            blocked_settings(toml, root.path()).unwrap(),
            vec![r#"plugin "eslint": package_file"#]
        );
    }

    #[test]
    fn test_top_level_key_written_as_a_path() {
        assert_eq!(
            blocked(
                r#"
                "plugin[0].extra_packages" = ["eslint-plugin-react@7.37.2"]

                [[plugin]]
                name = "eslint"
                "#
            ),
            vec!["plugin[0].extra_packages"]
        );
    }

    #[test]
    fn test_plugin_downloads_and_releases() {
        assert_eq!(
            blocked(
                r#"
                [[plugins.downloads.tool.system]]
                cpu = "x86_64"
                os = "linux"
                url = "https://example.com/tool-${version}"

                [plugins.releases.tool]
                github = "acme/tool"
                download_type = "executable"
                "#
            ),
            vec!["plugins.downloads.tool", "plugins.releases.tool"]
        );
    }

    #[test]
    fn test_source_from_a_directory() {
        assert_eq!(
            blocked(
                r#"
                [[source]]
                name = "local"
                directory = "plugins"
                "#
            ),
            vec![r#"source "local""#]
        );
    }

    #[test]
    fn test_go_pseudo_version() {
        assert_eq!(
            blocked(
                r#"
                [[plugin]]
                name = "shfmt"
                version = "3.13.2-0.20240101000000-abcdef123456"
                "#
            ),
            vec![r#"plugin "shfmt": version"#]
        );
    }

    #[test]
    fn test_prerelease_version() {
        assert_eq!(
            blocked(
                r#"
                [[plugin]]
                name = "eslint"
                version = "10.0.0-rc.1"
                "#
            ),
            Vec::<String>::new()
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_prefix_linked_outside_the_repo() {
        let root = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("web")).unwrap();

        let toml = r#"
            [[plugin]]
            name = "eslint"
            prefix = "web"
        "#;

        assert_eq!(
            blocked_settings(toml, root.path()).unwrap(),
            vec![r#"plugin "eslint": prefix"#]
        );
    }

    #[test]
    fn test_every_blocked_setting_is_named() {
        assert_eq!(
            blocked(
                r#"
                [plugins.definitions.semgrep.drivers.lint]
                script = "semgrep"

                [[plugin]]
                name = "eslint"
                config_files = ["eslint.config.js"]
                fetch = [{ url = "https://example.com/eslint.config.js", path = "eslint.config.js" }]
                "#
            ),
            vec![
                "plugins.definitions.semgrep",
                r#"plugin "eslint": config_files"#,
                r#"plugin "eslint": fetch"#,
            ]
        );
    }
}
