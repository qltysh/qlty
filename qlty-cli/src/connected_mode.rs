use std::{fmt, io, path::Path, sync::mpsc, sync::OnceLock, thread, time::Duration};

use anyhow::Result;
use console::style;
use qlty_cloud::InvalidTokenCharacterError;
use qlty_config::{
    config::{safe_list, Builder},
    Workspace,
};
use serde::Deserialize;
use tracing::{debug, info, warn};
use url::Url;

use crate::auth::{env_token, saved_login, SavedLogin, LOGIN_EXPIRED};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const UNREACHABLE: &str = "Qlty Cloud couldn't be reached.";
const UNREADABLE: &str = "The CLI couldn't read Qlty Cloud's answer.";
const LOGIN_UNREADABLE: &str = "The saved Qlty Cloud login couldn't be read.";

static CLOSING_NOTE: OnceLock<String> = OnceLock::new();
static SETTINGS_URL: OnceLock<String> = OnceLock::new();

pub fn install() {
    Builder::set_cloud_config_loader(cloud_config);
}

pub fn print_closing_note() {
    if let Some(note) = CLOSING_NOTE.get() {
        eprintln!("{note}");
    }
}

pub fn settings_url() -> Option<&'static str> {
    SETTINGS_URL.get().map(String::as_str)
}

pub fn print_local_file_unused_note() {
    let Some((workspace, repository)) = Workspace::new().ok().and_then(|workspace| {
        origin_repository(&workspace).map(|repository| (workspace, repository))
    }) else {
        return;
    };

    if let Some(Answer::Config { settings_url, .. }) =
        answer(&repository, &workspace.root, saved_login())
    {
        eprintln!("{}", local_file_unused_note(&repository, &settings_url));
    }
}

fn cloud_config(workspace: &Workspace) -> Option<String> {
    let repository = origin_repository(workspace)?;
    let has_qlty_toml = matches!(workspace.config_exists(), Ok(true));

    let login = saved_login();
    if matches!(login, Ok(SavedLogin::Missing)) {
        if let Some(hint) = login_hint(&repository, has_qlty_toml, env_token().is_some()) {
            CLOSING_NOTE.set(hint).ok();
        }
    }

    match answer(&repository, &workspace.root, login)? {
        Answer::Config { toml, settings_url } => {
            info!("Using the analysis config from Qlty Cloud for {repository}");
            eprintln!(
                "{}",
                using_notice(&repository, &settings_url, has_qlty_toml)
            );
            SETTINGS_URL.set(settings_url).ok();
            Some(toml)
        }
        Answer::NoCloudConfig => None,
        Answer::Unavailable(reason) => {
            warn!("Couldn't get the analysis config from Qlty Cloud for {repository}: {reason}");
            print_warning(unavailable_message(&repository, &reason, has_qlty_toml));
            None
        }
        Answer::Blocked {
            settings,
            settings_url,
        } => {
            warn!(
                "Not using the analysis config from Qlty Cloud for {repository}, which sets {}",
                settings.join(", ")
            );
            print_warning(blocked_message(
                &repository,
                &settings,
                &settings_url,
                has_qlty_toml,
            ));
            None
        }
    }
}

fn print_warning(message: String) {
    let warning = format!("{} {message}", style("WARNING:").bold().yellow());
    eprintln!("{warning}");
    CLOSING_NOTE.set(warning).ok();
}

fn using_notice(repository: &GitHubRepository, settings_url: &str, has_qlty_toml: bool) -> String {
    if has_qlty_toml {
        format!("Using {repository}'s analysis config from Qlty Cloud instead of .qlty/qlty.toml: {settings_url}")
    } else {
        format!("Using {repository}'s analysis config from Qlty Cloud: {settings_url}")
    }
}

fn local_file_unused_note(repository: &GitHubRepository, settings_url: &str) -> String {
    format!("{repository} uses its analysis config from Qlty Cloud, so .qlty/qlty.toml doesn't affect `qlty check`. Edit the config in Qlty Cloud: {settings_url}")
}

fn login_hint(
    repository: &GitHubRepository,
    has_qlty_toml: bool,
    token_from_env: bool,
) -> Option<String> {
    (!has_qlty_toml && !token_from_env).then(|| {
        format!("If your team manages {repository}'s analysis config in Qlty Cloud, run `qlty auth login` to use it.")
    })
}

fn unavailable_message(repository: &GitHubRepository, reason: &str, has_qlty_toml: bool) -> String {
    if has_qlty_toml {
        format!("Couldn't get {repository}'s analysis config from Qlty Cloud, so this run uses .qlty/qlty.toml. {reason}")
    } else {
        format!("Couldn't get {repository}'s analysis config from Qlty Cloud. {reason}")
    }
}

fn blocked_message(
    repository: &GitHubRepository,
    settings: &[String],
    settings_url: &str,
    has_qlty_toml: bool,
) -> String {
    let fallback = if has_qlty_toml {
        ", so this run uses .qlty/qlty.toml"
    } else {
        ""
    };
    format!(
        "Couldn't use {repository}'s analysis config from Qlty Cloud{fallback}. The CLI doesn't run these settings from Qlty Cloud: {}. Remove them from the config in Qlty Cloud, or move the config to .qlty/qlty.toml: {settings_url}",
        settings.join(", ")
    )
}

fn answer(
    repository: &GitHubRepository,
    root: &Path,
    saved_login: Result<SavedLogin>,
) -> Option<Answer> {
    match saved_login {
        Ok(SavedLogin::Token(token)) => Some(checked(fetch(repository, &token), root)),
        Ok(SavedLogin::Missing | SavedLogin::NoStorage) => None,
        Err(err) => {
            debug!("The saved login couldn't be read: {err:#}");
            Some(Answer::Unavailable(LOGIN_UNREADABLE.to_string()))
        }
    }
}

fn checked(answer: Answer, root: &Path) -> Answer {
    let Answer::Config { toml, settings_url } = answer else {
        return answer;
    };

    match safe_list::blocked_settings(&toml, root) {
        Ok(settings) if !settings.is_empty() => Answer::Blocked {
            settings,
            settings_url,
        },
        // A config that doesn't parse fails later with the builder's own error.
        _ => Answer::Config { toml, settings_url },
    }
}

// Git applies url.<base>.insteadOf to remote.url(), so a mirror rewrite hides the GitHub URL.
fn origin_repository(workspace: &Workspace) -> Option<GitHubRepository> {
    let repo = workspace.repo().ok()?;
    let configured = repo.config().ok()?.get_string("remote.origin.url").ok();
    let rewritten = repo
        .find_remote("origin")
        .ok()
        .and_then(|remote| remote.url().map(str::to_string));

    [configured, rewritten]
        .into_iter()
        .flatten()
        .find_map(|url| GitHubRepository::from_remote_url(&url))
}

#[derive(Debug, PartialEq)]
struct GitHubRepository {
    owner: String,
    name: String,
}

impl GitHubRepository {
    fn from_remote_url(remote: &str) -> Option<Self> {
        let url = remote_to_url(remote)?;
        let host = url.host_str()?.to_ascii_lowercase();
        if !matches!(host.as_str(), "github.com" | "ssh.github.com") {
            return None;
        }

        let segments: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
        let [owner, name] = segments.as_slice() else {
            return None;
        };
        let name = name.strip_suffix(".git").unwrap_or(name);

        (is_github_name(owner) && is_github_name(name)).then(|| Self {
            owner: owner.to_string(),
            name: name.to_string(),
        })
    }
}

impl fmt::Display for GitHubRepository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

fn remote_to_url(remote: &str) -> Option<Url> {
    if remote.contains("://") {
        return Url::parse(remote).ok();
    }

    let (host, path) = remote.split_once(':')?;
    Url::parse(&format!("ssh://{host}/{path}")).ok()
}

fn is_github_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[derive(Debug, PartialEq)]
enum Answer {
    Config {
        toml: String,
        settings_url: String,
    },
    Blocked {
        settings: Vec<String>,
        settings_url: String,
    },
    NoCloudConfig,
    Unavailable(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnalysisConfigResponse {
    #[serde(deserialize_with = "Option::deserialize")]
    toml: Option<String>,
    settings_url: String,
}

fn fetch(repository: &GitHubRepository, token: &str) -> Answer {
    let client = qlty_cloud::Client::new(None, Some(token.to_string()));
    let path = format!(
        "/gh/{}/projects/{}/analysis_config",
        repository.owner, repository.name
    );

    let request = match client.get(&path) {
        Ok(request) => request.timeout(REQUEST_TIMEOUT),
        Err(err) if err.is::<InvalidTokenCharacterError>() => {
            return Answer::Unavailable(LOGIN_EXPIRED.to_string());
        }
        Err(err) => {
            debug!("Couldn't build the analysis config request: {err:#}");
            return Answer::Unavailable(UNREACHABLE.to_string());
        }
    };

    // ureq's timeout can't interrupt DNS, and its 30-second connect timeout overrides it.
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || sender.send(interpret(request.call())).ok());
    receiver.recv_timeout(REQUEST_TIMEOUT).unwrap_or_else(|_| {
        debug!("Qlty Cloud didn't answer within {REQUEST_TIMEOUT:?}");
        Answer::Unavailable(UNREACHABLE.to_string())
    })
}

fn interpret(result: Result<ureq::Response, ureq::Error>) -> Answer {
    match result {
        Ok(response) => match response.into_json::<AnalysisConfigResponse>() {
            Ok(AnalysisConfigResponse {
                toml: Some(toml),
                settings_url,
            }) => Answer::Config { toml, settings_url },
            Ok(AnalysisConfigResponse { toml: None, .. }) => Answer::NoCloudConfig,
            Err(err) => body_read_failure(err),
        },
        Err(ureq::Error::Status(404, _)) => {
            debug!("Qlty Cloud has no project this login can read for the origin remote");
            Answer::NoCloudConfig
        }
        Err(ureq::Error::Status(401, _)) => Answer::Unavailable(LOGIN_EXPIRED.to_string()),
        Err(ureq::Error::Status(status, response)) if status < 500 => Answer::Unavailable(
            error_detail(response)
                .unwrap_or_else(|| format!("Qlty Cloud refused the request (HTTP {status}).")),
        ),
        Err(err) => {
            debug!("Couldn't reach Qlty Cloud for the analysis config: {err}");
            Answer::Unavailable(UNREACHABLE.to_string())
        }
    }
}

fn body_read_failure(err: io::Error) -> Answer {
    debug!("Couldn't read the analysis config answer: {err}");
    if err.kind() == io::ErrorKind::TimedOut {
        Answer::Unavailable(UNREACHABLE.to_string())
    } else {
        Answer::Unavailable(UNREADABLE.to_string())
    }
}

fn error_detail(response: ureq::Response) -> Option<String> {
    let body = response.into_json::<serde_json::Value>().ok()?;
    body["errors"][0]["detail"].as_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository(owner: &str, name: &str) -> Option<GitHubRepository> {
        Some(GitHubRepository {
            owner: owner.to_string(),
            name: name.to_string(),
        })
    }

    fn ok(body: &str) -> Result<ureq::Response, ureq::Error> {
        Ok(ureq::Response::new(200, "OK", body).unwrap())
    }

    fn status(code: u16, body: &str) -> Result<ureq::Response, ureq::Error> {
        Err(ureq::Error::Status(
            code,
            ureq::Response::new(code, "Error", body).unwrap(),
        ))
    }

    #[test]
    fn test_https_remote() {
        assert_eq!(
            GitHubRepository::from_remote_url("https://github.com/acme/app.git"),
            repository("acme", "app")
        );
    }

    #[test]
    fn test_https_remote_with_credentials_and_trailing_slash() {
        assert_eq!(
            GitHubRepository::from_remote_url("https://x-access-token:secret@github.com/acme/app/"),
            repository("acme", "app")
        );
    }

    #[test]
    fn test_scp_style_remote() {
        assert_eq!(
            GitHubRepository::from_remote_url("git@github.com:acme/app.git"),
            repository("acme", "app")
        );
    }

    #[test]
    fn test_ssh_remote_over_port_443() {
        assert_eq!(
            GitHubRepository::from_remote_url("ssh://git@ssh.github.com:443/acme/my.app.git"),
            repository("acme", "my.app")
        );
    }

    #[test]
    fn test_remote_host_in_capitals() {
        assert_eq!(
            GitHubRepository::from_remote_url("git@GitHub.com:acme/app.git"),
            repository("acme", "app")
        );
    }

    #[test]
    fn test_remote_on_another_host() {
        assert_eq!(
            GitHubRepository::from_remote_url("git@gitlab.com:acme/app.git"),
            None
        );
    }

    #[test]
    fn test_remote_on_a_lookalike_host() {
        assert_eq!(
            GitHubRepository::from_remote_url("https://github.com.example.org/acme/app"),
            None
        );
    }

    #[test]
    fn test_remote_with_extra_path_segments() {
        assert_eq!(
            GitHubRepository::from_remote_url("https://github.com/acme/app/tree/main"),
            None
        );
    }

    #[test]
    fn test_remote_with_a_dot_dot_name() {
        assert_eq!(
            GitHubRepository::from_remote_url("https://github.com/acme/%2E%2E"),
            None
        );
    }

    #[test]
    fn test_origin_behind_a_mirror_rewrite() {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        repo.remote("origin", "https://github.com/acme/app.git")
            .unwrap();
        repo.config()
            .unwrap()
            .set_str(
                "url.https://mirror.example.org/github/.insteadOf",
                "https://github.com/",
            )
            .unwrap();

        assert_eq!(
            origin_repository(&Workspace::for_root(dir.path()).unwrap()),
            repository("acme", "app")
        );
    }

    #[test]
    fn test_origin_written_as_an_alias() {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        repo.config()
            .unwrap()
            .set_str("url.https://github.com/.insteadOf", "gh:")
            .unwrap();
        repo.remote("origin", "gh:acme/app").unwrap();

        assert_eq!(
            origin_repository(&Workspace::for_root(dir.path()).unwrap()),
            repository("acme", "app")
        );
    }

    #[test]
    fn test_notice_with_a_qlty_toml() {
        assert_eq!(
            using_notice(&repository("acme", "app").unwrap(), "https://qlty.sh/s", true),
            "Using acme/app's analysis config from Qlty Cloud instead of .qlty/qlty.toml: https://qlty.sh/s"
        );
    }

    #[test]
    fn test_notice_without_a_qlty_toml() {
        assert_eq!(
            using_notice(
                &repository("acme", "app").unwrap(),
                "https://qlty.sh/s",
                false
            ),
            "Using acme/app's analysis config from Qlty Cloud: https://qlty.sh/s"
        );
    }

    #[test]
    fn test_local_file_unused_note() {
        assert_eq!(
            local_file_unused_note(&repository("acme", "app").unwrap(), "https://qlty.sh/s"),
            "acme/app uses its analysis config from Qlty Cloud, so .qlty/qlty.toml doesn't affect `qlty check`. Edit the config in Qlty Cloud: https://qlty.sh/s"
        );
    }

    #[test]
    fn test_unavailable_with_a_qlty_toml() {
        assert_eq!(
            unavailable_message(&repository("acme", "app").unwrap(), UNREACHABLE, true),
            "Couldn't get acme/app's analysis config from Qlty Cloud, so this run uses .qlty/qlty.toml. Qlty Cloud couldn't be reached."
        );
    }

    #[test]
    fn test_unavailable_without_a_qlty_toml() {
        assert_eq!(
            unavailable_message(&repository("acme", "app").unwrap(), UNREACHABLE, false),
            "Couldn't get acme/app's analysis config from Qlty Cloud. Qlty Cloud couldn't be reached."
        );
    }

    #[test]
    fn test_login_hint_without_a_qlty_toml() {
        assert_eq!(
            login_hint(&repository("acme", "app").unwrap(), false, false),
            Some("If your team manages acme/app's analysis config in Qlty Cloud, run `qlty auth login` to use it.".to_string())
        );
    }

    #[test]
    fn test_no_login_hint_with_a_qlty_toml() {
        assert_eq!(
            login_hint(&repository("acme", "app").unwrap(), true, false),
            None
        );
    }

    #[test]
    fn test_no_login_hint_with_qlty_token() {
        assert_eq!(
            login_hint(&repository("acme", "app").unwrap(), false, true),
            None
        );
    }

    #[test]
    fn test_no_saved_login() {
        assert_eq!(
            answer(
                &repository("acme", "app").unwrap(),
                Path::new("."),
                Ok(SavedLogin::Missing)
            ),
            None
        );
    }

    #[test]
    fn test_no_credential_storage() {
        assert_eq!(
            answer(
                &repository("acme", "app").unwrap(),
                Path::new("."),
                Ok(SavedLogin::NoStorage)
            ),
            None
        );
    }

    #[test]
    fn test_saved_login_that_cannot_be_read() {
        assert_eq!(
            answer(
                &repository("acme", "app").unwrap(),
                Path::new("."),
                Err(anyhow::anyhow!("keychain locked"))
            ),
            Some(Answer::Unavailable(LOGIN_UNREADABLE.to_string()))
        );
    }

    fn config_answer(toml: &str) -> Answer {
        Answer::Config {
            toml: toml.to_string(),
            settings_url: "https://qlty.sh/s".to_string(),
        }
    }

    #[test]
    fn test_web_config_with_a_blocked_setting() {
        let root = tempfile::TempDir::new().unwrap();
        let toml = "[[plugin]]\nname = \"eslint\"\nconfig_files = [\"eslint.config.js\"]\n";

        assert_eq!(
            checked(config_answer(toml), root.path()),
            Answer::Blocked {
                settings: vec![r#"plugin "eslint": config_files"#.to_string()],
                settings_url: "https://qlty.sh/s".to_string(),
            }
        );
    }

    #[test]
    fn test_web_config_on_the_safe_list() {
        let root = tempfile::TempDir::new().unwrap();
        let toml = "[[plugin]]\nname = \"eslint\"\nversion = \"9.15.0\"\n";

        assert_eq!(
            checked(config_answer(toml), root.path()),
            config_answer(toml)
        );
    }

    #[test]
    fn test_web_config_that_does_not_parse() {
        let root = tempfile::TempDir::new().unwrap();

        assert_eq!(
            checked(config_answer("[[plugin]\n"), root.path()),
            config_answer("[[plugin]\n")
        );
    }

    #[test]
    fn test_blocked_with_a_qlty_toml() {
        assert_eq!(
            blocked_message(
                &repository("acme", "app").unwrap(),
                &[
                    "plugins.definitions.semgrep".to_string(),
                    r#"plugin "eslint": fetch"#.to_string()
                ],
                "https://qlty.sh/s",
                true
            ),
            r#"Couldn't use acme/app's analysis config from Qlty Cloud, so this run uses .qlty/qlty.toml. The CLI doesn't run these settings from Qlty Cloud: plugins.definitions.semgrep, plugin "eslint": fetch. Remove them from the config in Qlty Cloud, or move the config to .qlty/qlty.toml: https://qlty.sh/s"#
        );
    }

    #[test]
    fn test_blocked_without_a_qlty_toml() {
        assert_eq!(
            blocked_message(
                &repository("acme", "app").unwrap(),
                &[r#"plugin "eslint": fetch"#.to_string()],
                "https://qlty.sh/s",
                false
            ),
            r#"Couldn't use acme/app's analysis config from Qlty Cloud. The CLI doesn't run these settings from Qlty Cloud: plugin "eslint": fetch. Remove them from the config in Qlty Cloud, or move the config to .qlty/qlty.toml: https://qlty.sh/s"#
        );
    }

    #[test]
    fn test_local_path_remote() {
        assert_eq!(GitHubRepository::from_remote_url("/srv/git/app.git"), None);
    }

    #[test]
    fn test_answer_with_a_web_config() {
        assert_eq!(
            interpret(ok(
                r#"{"toml":"[[plugin]]\nname = \"eslint\"\n","settingsUrl":"https://qlty.sh/s"}"#
            )),
            Answer::Config {
                toml: "[[plugin]]\nname = \"eslint\"\n".to_string(),
                settings_url: "https://qlty.sh/s".to_string(),
            }
        );
    }

    #[test]
    fn test_answer_with_an_empty_web_config() {
        assert_eq!(
            interpret(ok(r#"{"toml":"","settingsUrl":"https://qlty.sh/s"}"#)),
            Answer::Config {
                toml: String::new(),
                settings_url: "https://qlty.sh/s".to_string(),
            }
        );
    }

    #[test]
    fn test_answer_without_a_web_config() {
        assert_eq!(
            interpret(ok(r#"{"toml":null,"settingsUrl":"https://qlty.sh/s"}"#)),
            Answer::NoCloudConfig
        );
    }

    #[test]
    fn test_answer_without_a_toml_field() {
        assert_eq!(
            interpret(ok(r#"{"settingsUrl":"https://qlty.sh/s"}"#)),
            Answer::Unavailable(UNREADABLE.to_string())
        );
    }

    #[test]
    fn test_answer_that_cannot_be_read() {
        assert_eq!(
            interpret(ok("<html>")),
            Answer::Unavailable(UNREADABLE.to_string())
        );
    }

    #[test]
    fn test_answer_that_times_out_while_reading() {
        assert_eq!(
            body_read_failure(io::Error::new(
                io::ErrorKind::TimedOut,
                "timed out reading response"
            )),
            Answer::Unavailable(UNREACHABLE.to_string())
        );
    }

    #[test]
    fn test_not_found() {
        assert_eq!(interpret(status(404, "{}")), Answer::NoCloudConfig);
    }

    #[test]
    fn test_bad_request_without_a_reason() {
        assert_eq!(
            interpret(status(400, "Bad Request")),
            Answer::Unavailable("Qlty Cloud refused the request (HTTP 400).".to_string())
        );
    }

    #[test]
    fn test_unauthorized() {
        assert_eq!(
            interpret(status(401, "{}")),
            Answer::Unavailable(LOGIN_EXPIRED.to_string())
        );
    }

    #[test]
    fn test_forbidden_with_a_reason() {
        assert_eq!(
            interpret(status(
                403,
                r#"{"errors":[{"status":"403","title":"Forbidden","detail":"This access token was blocked from the acme workspace by one of its admins."}]}"#
            )),
            Answer::Unavailable(
                "This access token was blocked from the acme workspace by one of its admins."
                    .to_string()
            )
        );
    }

    #[test]
    fn test_token_that_cannot_be_sent() {
        rustls::crypto::aws_lc_rs::default_provider()
            .install_default()
            .ok();
        assert_eq!(
            fetch(&repository("acme", "app").unwrap(), "qltyp_bad\ntoken"),
            Answer::Unavailable(LOGIN_EXPIRED.to_string())
        );
    }

    #[test]
    fn test_server_error() {
        assert_eq!(
            interpret(status(502, "Bad Gateway")),
            Answer::Unavailable(UNREACHABLE.to_string())
        );
    }
}
