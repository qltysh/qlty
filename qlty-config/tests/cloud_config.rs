use qlty_config::{config::Builder, Workspace};
use std::{fs, path::Path, sync::Once};

fn enter_repo_with_cloud_config_and_no_qlty_toml() {
    static SETUP: Once = Once::new();
    SETUP.call_once(|| {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cloud_config_without_qlty_toml");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join(".git")).unwrap();
        std::env::set_current_dir(&root).unwrap();
        Builder::set_cloud_config_loader(|_| Some(String::new()));
    });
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
