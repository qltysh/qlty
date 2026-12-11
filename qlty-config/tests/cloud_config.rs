use qlty_config::{config::Builder, Workspace};
use std::{fs, sync::LazyLock};
use tempfile::TempDir;

static REPO_WITH_CLOUD_CONFIG_AND_NO_QLTY_TOML: LazyLock<TempDir> = LazyLock::new(|| {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    std::env::set_current_dir(dir.path()).unwrap();
    Builder::set_cloud_config_loader(|_| Some(String::new()));
    dir
});

fn enter_repo_with_cloud_config_and_no_qlty_toml() {
    LazyLock::force(&REPO_WITH_CLOUD_CONFIG_AND_NO_QLTY_TOML);
}

#[test]
fn test_require_initialized_accepts_a_cloud_config() {
    enter_repo_with_cloud_config_and_no_qlty_toml();

    assert!(Workspace::require_initialized().is_ok());
}

#[test]
fn test_config_description_names_qlty_cloud() {
    enter_repo_with_cloud_config_and_no_qlty_toml();

    assert_eq!(
        Builder::config_description(&Workspace::new().unwrap()),
        "the project's analysis config in Qlty Cloud"
    );
}

#[test]
fn test_require_qlty_toml_ignores_the_cloud_config() {
    enter_repo_with_cloud_config_and_no_qlty_toml();

    assert_eq!(
        Workspace::require_qlty_toml().unwrap_err().to_string(),
        "Qlty must be set up in this repository. Try: qlty init"
    );
}
