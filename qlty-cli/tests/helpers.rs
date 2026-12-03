use duct::cmd;
use glob::glob;
use itertools::Itertools;
use qlty_analysis::join_path_string;
use std::{
    ffi::OsStr,
    fs,
    path::{Component, Path, PathBuf},
    time::Duration,
};
use trycmd::TestCases;

const MANIFEST_DIR: &str = env!("CARGO_MANIFEST_DIR");
const DEFAULT_TEST_TIMEOUT: u64 = 600;

const GIT_SETUP_SCRIPT: &str = r#"
  git init --initial-branch=main &&
  git add . &&
  git commit --no-gpg-sign --message initial
"#;

const GIT_DIFF_SETUP_SCRIPT: &str = r#"
  git init --initial-branch=main &&
  git add . &&
  git reset -- diff &&
  git commit --no-gpg-sign --message initial &&
  git checkout -b test_branch &&
  git add . &&
  git commit --no-gpg-sign --message initial
"#;

pub fn setup_and_run_diff_test_cases(glob: &str) {
    setup_and_run_test_cases_diff_flag(glob, true, true);
}

pub fn setup_and_run_test_cases(glob: &str) {
    setup_and_run_test_cases_diff_flag(glob, false, true);
}

pub fn setup_and_run_test_cases_without_git(glob: &str) {
    setup_and_run_test_cases_diff_flag(glob, false, false);
}

fn setup_and_run_test_cases_diff_flag(glob: &str, diff: bool, git: bool) {
    let (cases, fixtures) = detect_cases_and_fixtures(glob);

    let _repositories: Vec<_> = fixtures
        .iter()
        .map(|path: &PathBuf| RepositoryFixture::setup(path, diff, git))
        .collect();

    for case in cases {
        TestCases::new()
            .case(case.strip_prefix(MANIFEST_DIR).unwrap())
            .env("RUST_BACKTRACE", "0")
            .timeout(Duration::from_secs(DEFAULT_TEST_TIMEOUT));
    }
}

fn detect_cases_and_fixtures(path_glob: &str) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut cases = vec![];
    let mut fixtures = vec![];
    let full_path_glob = join_path_string!(MANIFEST_DIR, path_glob);

    for path in glob(&full_path_glob).unwrap() {
        let mut path = path.unwrap();
        let filename = path.file_name().unwrap();

        if filename != "qlty.toml"
            && !path
                .components()
                .contains(&Component::Normal(OsStr::new(".qlty")))
        {
            cases.push(path.clone());

            let basename = filename.to_str().unwrap().split('.').next().unwrap();
            let input_dir = format!("{}.in", basename);

            path.pop();
            let input_path = path.join(input_dir);
            let gitignore_path = input_path.join(".gitignore");

            if gitignore_path.exists() {
                fixtures.push(input_path);
            }
        }
    }

    (cases, fixtures)
}

#[derive(Debug)]
struct RepositoryFixture {
    path: PathBuf,
    diff_tests: bool,
    git_tests: bool,
}

impl RepositoryFixture {
    pub fn setup(path: &Path, diff_tests: bool, git_tests: bool) -> Self {
        let test_repository = Self {
            path: path.to_path_buf(),
            diff_tests,
            git_tests,
        };
        test_repository.create();
        test_repository
    }

    pub fn create(&self) {
        if self.git_dir().exists() || self.backup_dir().exists() {
            self.destroy();
        }

        self.restore_fixture_names(&self.path);

        if !self.git_tests {
            return;
        }

        let (shell, flag) = Self::get_shell_and_flag();

        let script = if self.diff_tests {
            GIT_DIFF_SETUP_SCRIPT
        } else {
            GIT_SETUP_SCRIPT
        };

        cmd!(shell, flag, script.to_string().trim().replace('\n', ""))
            .dir(&self.path)
            .env("GIT_COMMITTER_DATE", "2024-01-01T00:00:00+00:00")
            .env("GIT_COMMITTER_NAME", "TEST")
            .env("GIT_COMMITTER_EMAIL", "test@codeclimate.com")
            .env("GIT_AUTHOR_DATE", "2024-01-01T00:00:00+00:00")
            .env("GIT_AUTHOR_NAME", "TEST")
            .env("GIT_AUTHOR_EMAIL", "test@codeclimate.com")
            .read()
            .unwrap();
    }

    pub fn destroy(&self) {
        if self.git_dir().exists() {
            self.reset_git();
            fs::remove_dir_all(self.git_dir()).unwrap_or_default();
        }

        if self.backup_dir().exists() {
            self.restore_backups(&self.backup_dir());
            fs::remove_dir_all(self.backup_dir()).unwrap();
        }
    }

    fn restore_fixture_names(&self, directory: &Path) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let file_type = entry.file_type().unwrap();
            if file_type.is_dir() {
                self.restore_fixture_names(&path);
            } else if file_type.is_file() && path.extension() == Some(OsStr::new("fixture")) {
                let destination = path.with_extension("");
                assert!(!destination.exists());
                let backup = self
                    .backup_dir()
                    .join(path.strip_prefix(&self.path).unwrap());
                fs::create_dir_all(backup.parent().unwrap()).unwrap();
                fs::rename(&path, &backup).unwrap();
                fs::copy(backup, destination).unwrap();
            }
        }
    }

    fn restore_backups(&self, directory: &Path) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                self.restore_backups(&path);
            } else {
                let destination = self
                    .path
                    .join(path.strip_prefix(self.backup_dir()).unwrap());
                let working_file = destination.with_extension("");
                if working_file.exists() {
                    fs::remove_file(working_file).unwrap();
                }
                // Preserve fixtures restored or edited after an interrupted run.
                if !destination.exists() {
                    fs::create_dir_all(destination.parent().unwrap()).unwrap();
                    fs::rename(path, destination).unwrap();
                }
            }
        }
    }

    fn reset_git(&self) {
        if !self.git_tests {
            return;
        }

        if git2::Repository::open(&self.path)
            .unwrap()
            .is_empty()
            .unwrap()
        {
            return;
        }

        let (shell, flag) = Self::get_shell_and_flag();
        cmd!(shell, flag, "git reset --hard")
            .dir(&self.path)
            .read()
            .unwrap();
    }

    fn git_dir(&self) -> PathBuf {
        self.path.join(".git")
    }

    fn backup_dir(&self) -> PathBuf {
        self.path.with_extension("fixture-backup")
    }

    fn get_shell_and_flag() -> (&'static str, &'static str) {
        if cfg!(windows) {
            ("cmd", "/c")
        } else {
            ("sh", "-c")
        }
    }
}

impl Drop for RepositoryFixture {
    fn drop(&mut self) {
        self.destroy();
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, mem::forget, panic::catch_unwind};

    use super::RepositoryFixture;

    #[test]
    fn restores_nested_manifests_before_git_commit() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::create_dir(root.join("nested")).unwrap();
        fs::write(root.join("Gemfile.lock.fixture"), "root dependency\n").unwrap();
        fs::write(
            root.join("nested/Cargo.toml.fixture"),
            "nested dependency\n",
        )
        .unwrap();

        let _fixture = RepositoryFixture::setup(root, false, true);

        assert_eq!(
            fs::read_to_string(root.join("Gemfile.lock")).unwrap(),
            "root dependency\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("nested/Cargo.toml")).unwrap(),
            "nested dependency\n"
        );
        assert!(!root.join("nested/Cargo.toml.fixture").exists());
        assert!(git2::Repository::open(root)
            .unwrap()
            .head()
            .unwrap()
            .peel_to_tree()
            .unwrap()
            .get_path(std::path::Path::new("nested/Cargo.toml"))
            .is_ok());
    }

    #[test]
    fn restores_original_fixtures_on_drop() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::create_dir(root.join("nested")).unwrap();
        fs::write(root.join("Gemfile.lock.fixture"), "root dependency\n").unwrap();
        fs::write(
            root.join("nested/Cargo.toml.fixture"),
            "nested dependency\n",
        )
        .unwrap();
        let fixture = RepositoryFixture::setup(root, false, true);
        fs::write(root.join("nested/Cargo.toml"), "changed during test\n").unwrap();

        drop(fixture);

        assert_eq!(
            fs::read_to_string(root.join("Gemfile.lock.fixture")).unwrap(),
            "root dependency\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("nested/Cargo.toml.fixture")).unwrap(),
            "nested dependency\n"
        );
        assert!(!root.join("Gemfile.lock").exists());
        assert!(!root.join("nested/Cargo.toml").exists());
        assert!(!root.join(".git").exists());
    }

    #[test]
    fn recovers_fixtures_after_interruption() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::create_dir(root.join("nested")).unwrap();
        fs::write(root.join("nested/Cargo.toml.fixture"), "original\n").unwrap();
        forget(RepositoryFixture::setup(root, false, true));
        fs::write(root.join("nested/Cargo.toml"), "interrupted changes\n").unwrap();

        let fixture = RepositoryFixture::setup(root, false, true);
        drop(fixture);

        assert_eq!(
            fs::read_to_string(root.join("nested/Cargo.toml.fixture")).unwrap(),
            "original\n"
        );
        assert!(!root.join("nested/Cargo.toml").exists());
        assert!(!root.join(".git").exists());
    }

    #[test]
    fn recovers_pristine_fixtures_after_interruption_without_git() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::write(root.join("package.json.fixture"), "original\n").unwrap();
        forget(RepositoryFixture::setup(root, false, false));
        fs::write(root.join("package.json"), "interrupted changes\n").unwrap();

        let _fixture = RepositoryFixture::setup(root, false, false);

        assert_eq!(
            fs::read_to_string(root.join("package.json")).unwrap(),
            "original\n"
        );
    }

    #[test]
    fn preserves_fixtures_restored_after_interruption() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::write(root.join("Cargo.toml.fixture"), "original\n").unwrap();
        forget(RepositoryFixture::setup(root, false, true));
        fs::write(root.join("Cargo.toml.fixture"), "restored and edited\n").unwrap();

        let _fixture = RepositoryFixture::setup(root, false, true);

        assert_eq!(
            fs::read_to_string(root.join("Cargo.toml")).unwrap(),
            "restored and edited\n"
        );
    }

    #[test]
    fn restores_stored_names_after_failure_without_git() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::write(root.join("package.json.fixture"), "{}\n").unwrap();

        let result = catch_unwind(|| {
            let _fixture = RepositoryFixture::setup(root, false, false);
            assert!(root.join("package.json").exists());
            assert!(!root.join("package.json.fixture").exists());
            panic!("test failure");
        });

        assert_eq!(
            result.unwrap_err().downcast_ref::<&str>(),
            Some(&"test failure")
        );
        assert_eq!(
            fs::read_to_string(root.join("package.json.fixture")).unwrap(),
            "{}\n"
        );
        assert!(!root.join("package.json").exists());
        assert!(!root.join(".git").exists());
    }

    #[test]
    fn rejects_a_fixture_that_would_overwrite_an_existing_file() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::write(root.join("Cargo.toml.fixture"), "fixture\n").unwrap();
        fs::write(root.join("Cargo.toml"), "existing\n").unwrap();

        let result = catch_unwind(|| RepositoryFixture::setup(root, false, true));

        assert!(result.is_err());
        assert_eq!(
            fs::read_to_string(root.join("Cargo.toml")).unwrap(),
            "existing\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("Cargo.toml.fixture")).unwrap(),
            "fixture\n"
        );
        assert!(!root.join(".git").exists());
    }
}
