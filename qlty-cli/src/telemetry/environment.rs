use std::path::Path;

use qlty_coverage::ci;

/// CI services that coverage uploads don't detect.
const OTHER_CI_SERVICES: [(&str, &str); 7] = [
    ("GITLAB_CI", "GitLab"),
    ("TF_BUILD", "Azure Pipelines"),
    ("BITBUCKET_BUILD_NUMBER", "Bitbucket Pipelines"),
    ("TEAMCITY_VERSION", "TeamCity"),
    ("CODEBUILD_BUILD_ID", "AWS CodeBuild"),
    ("DRONE", "Drone"),
    ("APPVEYOR", "AppVeyor"),
];

const CONTAINER_FILES: [&str; 2] = [
    ".dockerenv",        // Docker
    "run/.containerenv", // Podman
];

const CONTAINER_VARIABLES: [&str; 3] = [
    "KUBERNETES_SERVICE_HOST",
    "ECS_CONTAINER_METADATA_URI_V4",
    "container", // Set by Podman and systemd-nspawn
];

/// The name of the CI service running the command, if we recognize it. Some services don't set
/// `CI`, so this can be present when the `CI` property is false.
pub fn ci_service() -> Option<String> {
    ci::current()
        .map(|ci| ci.ci_name())
        .or_else(|| other_ci_service(is_set).map(String::from))
}

/// Whether the command seems to run in a container. This only labels events, because some
/// containers can't be recognized and some people work in one every day.
pub fn in_container() -> bool {
    in_container_with(Path::new("/"), is_set)
}

fn is_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

fn other_ci_service(is_set: impl Fn(&str) -> bool) -> Option<&'static str> {
    OTHER_CI_SERVICES
        .iter()
        .find(|(variable, _)| is_set(variable))
        .map(|(_, name)| *name)
}

fn in_container_with(root: &Path, is_set: impl Fn(&str) -> bool) -> bool {
    CONTAINER_FILES.iter().any(|file| root.join(file).exists())
        || CONTAINER_VARIABLES.iter().any(|variable| is_set(variable))
}

#[cfg(test)]
mod test {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn nothing_set(_: &str) -> bool {
        false
    }

    #[test]
    fn names_a_ci_service_that_coverage_does_not_detect() {
        assert_eq!(
            other_ci_service(|name| name == "TF_BUILD"),
            Some("Azure Pipelines")
        );
    }

    #[test]
    fn has_no_ci_service_when_none_is_recognized() {
        assert_eq!(other_ci_service(nothing_set), None);
    }

    #[test]
    fn recognizes_a_docker_container() {
        let root = tempdir().unwrap();
        fs::write(root.path().join(".dockerenv"), "").unwrap();

        assert!(in_container_with(root.path(), nothing_set));
    }

    #[test]
    fn recognizes_a_podman_container() {
        let root = tempdir().unwrap();
        fs::create_dir(root.path().join("run")).unwrap();
        fs::write(root.path().join("run/.containerenv"), "").unwrap();

        assert!(in_container_with(root.path(), nothing_set));
    }

    #[test]
    fn recognizes_a_kubernetes_container() {
        let root = tempdir().unwrap();

        assert!(in_container_with(root.path(), |name| name == "KUBERNETES_SERVICE_HOST"));
    }

    #[test]
    fn a_machine_without_signs_of_a_container_is_not_one() {
        let root = tempdir().unwrap();

        assert!(!in_container_with(root.path(), nothing_set));
    }
}
