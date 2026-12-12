// Compiled into build.rs as well as the library, so it can use only build-dependencies.
use semver::{BuildMetadata, Version};

pub fn version_from_describe(describe: &str) -> Result<Version, semver::Error> {
    let trimmed = describe.trim();
    let without_v = trimmed.strip_prefix('v').unwrap_or(trimmed);

    match split_describe_suffix(without_v) {
        Some((tag, commits, sha)) => {
            let mut version = Version::parse(tag)?;
            version.build = BuildMetadata::new(&format!("{commits}.{sha}"))?;
            Ok(version)
        }
        None => Version::parse(without_v),
    }
}

// `git describe` names a commit past the tag as `<tag>-<commits since the tag>-g<abbreviated sha>`
fn split_describe_suffix(describe: &str) -> Option<(&str, &str, &str)> {
    let mut parts = describe.rsplitn(3, '-');
    let sha = parts.next()?;
    let commits = parts.next()?;
    let tag = parts.next()?;

    let is_sha =
        sha.len() > 1 && sha.starts_with('g') && sha[1..].chars().all(|c| c.is_ascii_hexdigit());
    let is_count = !commits.is_empty() && commits.chars().all(|c| c.is_ascii_digit());

    if is_sha && is_count {
        Some((tag, commits, sha))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_release_version() {
        assert_eq!(
            version_from_describe("0.681.0").unwrap().to_string(),
            "0.681.0"
        );
    }

    #[test]
    fn test_tag() {
        assert_eq!(
            version_from_describe("v0.681.0\n").unwrap().to_string(),
            "0.681.0"
        );
    }

    #[test]
    fn test_commits_after_tag() {
        assert_eq!(
            version_from_describe("v0.680.0-4-gd47a378e")
                .unwrap()
                .to_string(),
            "0.680.0+4.gd47a378e"
        );
    }

    #[test]
    fn test_commits_after_pre_release_tag() {
        assert_eq!(
            version_from_describe("v1.0.0-rc.1-12-gabc1234")
                .unwrap()
                .to_string(),
            "1.0.0-rc.1+12.gabc1234"
        );
    }

    #[test]
    fn test_pre_release_tag() {
        assert_eq!(
            version_from_describe("v1.0.0-rc-1").unwrap().to_string(),
            "1.0.0-rc-1"
        );
    }

    #[test]
    fn test_commits_after_tag_sorts_with_tag() {
        let tag = version_from_describe("v0.680.0").unwrap();
        let later = version_from_describe("v0.680.0-4-gd47a378e").unwrap();
        assert_eq!(later.cmp_precedence(&tag), std::cmp::Ordering::Equal);
    }

    #[test]
    fn test_invalid() {
        assert!(version_from_describe("main").is_err());
    }
}
