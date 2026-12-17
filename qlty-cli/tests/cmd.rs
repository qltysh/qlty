use crate::helpers::{
    setup_and_run_diff_test_cases, setup_and_run_test_cases, setup_and_run_test_cases_without_git,
};
use indoc::indoc;
use qlty_config::Library;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use trycmd::TestCases;

struct CacheCleanup(PathBuf);

impl Drop for CacheCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_qlty(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_qlty"))
        .current_dir(root)
        .env("QLTY_TELEMETRY", "off")
        .args(args)
        .output()
        .unwrap()
}

fn command_output(output: &Output) -> String {
    format!(
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn run_qlty_with_no_cloud_config(value: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_qlty"))
        .env("QLTY_TELEMETRY", "off")
        .env("QLTY_NO_CLOUD_CONFIG", value)
        .args(["version", "--no-upgrade-check"])
        .output()
        .unwrap()
}

#[test]
fn no_cloud_config_variable_accepts_1() {
    assert!(run_qlty_with_no_cloud_config("1").status.success());
}

#[test]
fn no_cloud_config_variable_accepts_an_empty_value() {
    assert!(run_qlty_with_no_cloud_config("").status.success());
}

#[cfg(unix)]
#[test]
fn non_unicode_argument_does_not_panic() {
    use std::os::unix::ffi::OsStrExt;

    let output = Command::new(env!("CARGO_BIN_EXE_qlty"))
        .env("QLTY_TELEMETRY", "off")
        .arg(std::ffi::OsStr::from_bytes(b"caf\xe9.rs"))
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn version_tests() {
    TestCases::new().case("tests/cmd/version/**/*.toml");
}

#[test]
fn help_tests() {
    TestCases::new().case("tests/cmd/help/**/*.toml");
}

#[test]
fn metrics_tests() {
    setup_and_run_test_cases("tests/cmd/metrics/**/*.toml");
}

#[test]
fn duplication_tests() {
    setup_and_run_test_cases("tests/cmd/duplication/**/*.toml");
}

#[test]
fn check_tests() {
    // only run .toml files in check directory
    // prevent running toml files from *.in
    setup_and_run_test_cases("tests/cmd/check/*.toml");
}

fn write_cache_repro_fixture(root: &Path) {
    fs::create_dir_all(root.join(".qlty")).unwrap();
    fs::write(
        root.join(".gitignore"),
        ".qlty/logs\n.qlty/out\n.qlty/results\n.qlty/sources\n.qlty/tmp\n",
    )
    .unwrap();
    fs::write(root.join("sample.js"), "const answer = 42;\n").unwrap();
    fs::write(
        root.join(".qlty/qlty.toml"),
        indoc! {r#"
            config_version = "0"

            [plugins.definitions.cache-repro]
            file_types = ["javascript"]
            known_good_version = "1.0.0"

            [plugins.definitions.cache-repro.drivers.lint]
            script = "echo sample.js:1 LINT: reproducible lint issue"
            success_codes = [0]
            output = "stdout"
            output_format = "regex"
            output_regex = '((?P<path>.*):(?P<line>-?\d+) (?P<code>\S+): (?P<message>.+))'
            output_level = "high"
            cache_results = true

            [plugins.definitions.cache-repro.drivers.format]
            script = "exit 0"
            success_codes = [0]
            output = "rewrite"
            driver_type = "formatter"

            [[plugin]]
            name = "cache-repro"
            version = "1.0.0"
        "#},
    )
    .unwrap();
}

#[test]
fn filtered_check_does_not_pollute_unfiltered_issue_cache() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    write_cache_repro_fixture(root);

    let _repository = qlty_test_utilities::git::init(root);
    let cache_directory = Library::new(root).unwrap().cache_directory().unwrap();
    let _cache_cleanup = CacheCleanup(cache_directory);

    let filtered = run_qlty(
        root,
        &[
            "check",
            "--all",
            "--filter=cache-repro:fmt",
            "--no-upgrade-check",
            "--no-progress",
        ],
    );
    assert!(filtered.status.success(), "{}", command_output(&filtered));

    let unfiltered = run_qlty(
        root,
        &[
            "check",
            "--all",
            "--no-formatters",
            "--no-upgrade-check",
            "--no-progress",
        ],
    );
    assert_eq!(
        unfiltered.status.code(),
        Some(1),
        "an unfiltered check reused the filtered cache entry\n{}",
        command_output(&unfiltered)
    );
    assert!(
        command_output(&unfiltered).contains("reproducible lint issue"),
        "{}",
        command_output(&unfiltered)
    );
}

#[test]
fn skipped_check_does_not_pollute_unskipped_issue_cache() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    write_cache_repro_fixture(root);

    let _repository = qlty_test_utilities::git::init(root);
    let cache_directory = Library::new(root).unwrap().cache_directory().unwrap();
    let _cache_cleanup = CacheCleanup(cache_directory);

    let skipped = run_qlty(
        root,
        &[
            "check",
            "--all",
            "--no-formatters",
            "--skip=cache-repro:LINT",
            "--no-upgrade-check",
            "--no-progress",
        ],
    );
    assert!(skipped.status.success(), "{}", command_output(&skipped));

    let unskipped = run_qlty(
        root,
        &[
            "check",
            "--all",
            "--no-formatters",
            "--no-upgrade-check",
            "--no-progress",
        ],
    );
    assert_eq!(
        unskipped.status.code(),
        Some(1),
        "a plain check reused the skipped cache entry\n{}",
        command_output(&unskipped)
    );
    assert!(
        command_output(&unskipped).contains("reproducible lint issue"),
        "{}",
        command_output(&unskipped)
    );
}

#[test]
fn cached_diff_check_prints_the_same_output_as_uncached() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    write_cache_repro_fixture(root);

    let _repository = qlty_test_utilities::git::init(root);
    let cache_directory = Library::new(root).unwrap().cache_directory().unwrap();
    let _cache_cleanup = CacheCleanup(cache_directory);
    fs::write(root.join("sample.js"), "const answer = 43;\n").unwrap();

    let args = [
        "check",
        "--no-formatters",
        "--no-upgrade-check",
        "--no-progress",
    ];
    let uncached = run_qlty(root, &args);
    let cached = run_qlty(root, &args);

    assert_eq!(command_output(&uncached), command_output(&cached));
}

#[test]
fn fmt_tests() {
    setup_and_run_test_cases("tests/cmd/fmt/*.toml");
}

#[test]
#[ignore] // ignore tests that may require network connection
fn network_tests() {
    // only run .toml files in check/network/*/ directory
    // Run check and fmt network in sequence
    setup_and_run_test_cases("tests/cmd/network/*/*.toml");
}

#[test]
fn smells_tests() {
    setup_and_run_test_cases("tests/cmd/smells/**/*.toml");
}

#[test]
fn slop_one_tests() {
    setup_and_run_test_cases("tests/cmd/slop_one/**/*.toml");
}

#[test]
fn sources_tests() {
    setup_and_run_test_cases("tests/cmd/sources/**/*.toml");
}

#[test]
fn coverage_tests() {
    setup_and_run_test_cases("tests/cmd/coverage/**/*.toml");
}

#[cfg(unix)]
#[test]
fn coverage_publish_uses_cached_source_when_fetch_fails() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().join("home");
    let source = fixture.path().join("source");
    let project = fixture.path().join("project");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(project.join(".qlty")).unwrap();
    fs::create_dir_all(project.join("src")).unwrap();

    fs::write(
        source.join("source.toml"),
        "config_version = \"0\"\n\n[coverage]\nignores = [\"src/ignored.js\"]\n",
    )
    .unwrap();
    let _source_repository = qlty_test_utilities::git::init(&source);

    fs::write(
        project.join(".qlty/qlty.toml"),
        format!(
            "config_version = \"0\"\n\n[[source]]\nname = \"shared\"\nrepository = \"file://{}\"\nbranch = \"main\"\n",
            source.display()
        ),
    )
    .unwrap();
    fs::write(project.join(".gitignore"), ".qlty/sources\n.qlty/logs\n").unwrap();
    fs::write(project.join("src/kept.js"), "kept();\n").unwrap();
    fs::write(project.join("src/ignored.js"), "ignored();\n").unwrap();
    fs::write(
        project.join("lcov.info"),
        "SF:src/kept.js\nDA:1,1\nend_of_record\nSF:src/ignored.js\nDA:1,0\nend_of_record\n",
    )
    .unwrap();
    let _project_repository = qlty_test_utilities::git::init(&project);

    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_qlty"))
            .current_dir(&project)
            .env("HOME", &home)
            .env("QLTY_TELEMETRY", "off")
            .env("QLTY_COVERAGE_TOKEN", "123")
            .env_remove("GITHUB_ACTIONS")
            .args(args)
            .output()
            .unwrap()
    };

    let fetched = run(&["sources", "fetch", "--no-upgrade-check"]);
    assert!(fetched.status.success(), "{}", command_output(&fetched));
    fs::remove_dir_all(project.join(".qlty/sources")).unwrap();
    fs::rename(&source, fixture.path().join("unreachable")).unwrap();

    let published = run(&[
        "coverage",
        "publish",
        "--dry-run",
        "--no-validate",
        "--override-commit-sha",
        "822641a8a442eab5981096a0d734ac180aa40106",
        "--override-build-id",
        "123",
        "--override-branch",
        "main",
        "lcov.info",
    ]);

    assert!(published.status.success(), "{}", command_output(&published));
    assert!(
        command_output(&published).contains("1 unique code file path\n"),
        "{}",
        command_output(&published)
    );
}

#[test]
fn without_git_tests() {
    setup_and_run_test_cases_without_git("tests/cmd/without_git/**/*.toml");
}

#[test]
fn build_tests() {
    setup_and_run_test_cases("tests/cmd/build/**/*.toml");
}

#[test]
fn build_ignores_unprefixed_generated_config() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    fs::create_dir(root.join(".qlty")).unwrap();
    fs::write(root.join(".qlty/qlty.toml"), "config_version = \"0\"").unwrap();
    let _repo = qlty_test_utilities::git::init(root);

    let output = Command::new(env!("CARGO_BIN_EXE_qlty"))
        .current_dir(root)
        .env("QLTY_TELEMETRY", "off")
        .env("GENERATED_CONFIG", "true")
        .env_remove("QLTY_CONFIG_GENERATED")
        .args(["build", "--output-path", "report", "--no-upgrade-check"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", command_output(&output));
    let metadata: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("report/metadata.json")).unwrap()).unwrap();
    assert!(metadata
        .as_object()
        .unwrap()
        .get("configGenerated")
        .is_none());
}

#[test]
fn init_tests() {
    setup_and_run_test_cases("tests/cmd/init/*.toml");
}

#[test]
fn config_migrate_tests() {
    setup_and_run_test_cases("tests/cmd/config/migrate/*.toml");
}

#[test]
#[ignore] // ignore tests that require network connection
fn init_network_tests() {
    setup_and_run_test_cases("tests/cmd/init/network/*.toml");
}

#[test]
fn git_based_check_tests() {
    setup_and_run_diff_test_cases("tests/cmd/check/diff_tests/*.toml");
}

fn install_githooks(args: &[&str]) -> String {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    fs::create_dir_all(root.join(".qlty")).unwrap();
    fs::write(root.join(".qlty/qlty.toml"), "config_version = \"0\"\n").unwrap();
    let _repository = qlty_test_utilities::git::init(root);
    let output = run_qlty(root, &[&["githooks", "install"], args].concat());
    assert!(output.status.success());
    fs::read_to_string(root.join(".qlty/hooks/pre-push.sh")).unwrap()
}

#[test]
fn deinit_from_a_subdirectory_is_rejected() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    fs::create_dir_all(root.join(".qlty")).unwrap();
    fs::create_dir_all(root.join("sub/.qlty")).unwrap();
    fs::write(root.join(".qlty/qlty.toml"), "config_version = \"0\"\n").unwrap();
    let _repository = qlty_test_utilities::git::init(root);
    let output = run_qlty(&root.join("sub"), &["deinit", "--yes"]);
    assert!(!output.status.success());
    assert!(root.join("sub/.qlty").exists());
}

#[test]
fn githooks_install_leaves_slop_one_out_by_default() {
    assert!(!install_githooks(&[]).contains("slop-one"));
}

#[test]
fn githooks_install_with_slop_one_adds_it_to_the_pre_push_hook() {
    assert!(install_githooks(&["--slop-one"])
        .contains("qlty slop-one --trigger pre-push --upstream-from-pre-push"));
}
