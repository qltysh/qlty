mod auth_flow;
mod credentials;
use anyhow::{anyhow, bail, Error, Result};
use auth_flow::{launch_login_server, wait_for_login, AppState};
use console::style;
pub use credentials::{delete_token as clear_auth_token, is_missing as is_missing_login};
use credentials::{is_unavailable as is_storage_unavailable, read_token, write_token};
use qlty_check::Settings;
use qlty_cloud::InvalidTokenCharacterError;
use std::{env, io::IsTerminal as _, thread, time::Duration};
use tracing::{debug, info, warn};

const TOKEN_ENV_VAR: &str = "QLTY_TOKEN";
pub const LOGIN_EXPIRED: &str =
    "Your Qlty Cloud login expired or was deleted. Run `qlty auth login` to log in again.";
const NOT_LOGGED_IN: &str = "You aren't logged in to Qlty Cloud. Run `qlty auth login` to log in.";
const TOKEN_REJECTED: &str = "Qlty Cloud rejected this token. Create one at https://qlty.sh/user/settings/cli and try again.";
const NO_STORAGE: &str = "This machine has no credential storage for a Qlty Cloud login. Set QLTY_TOKEN to a token from https://qlty.sh/user/settings/cli instead.";
const NO_BROWSER: &str = "Couldn't open a browser to log in. Create a token at https://qlty.sh/user/settings/cli and pipe it into `qlty auth login --token -` instead.";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

pub fn load_auth_token() -> Result<String> {
    if let Some(token) = env_token() {
        // bypass validation when env var is set since this is an intentional override of credential lookup
        return Ok(token);
    }

    resolve_auth_token(saved_login(), validate_auth_token)
}

pub fn load_ai_fixes_token(settings: &mut Settings) {
    set_ai_fixes_token(settings, load_auth_token());
}

fn set_ai_fixes_token(settings: &mut Settings, token: Result<String>) {
    match token {
        Ok(token) => settings.auth_token = Some(token),
        Err(err) => {
            warn!("Failed to get auth token: {}", err);
            eprintln!("Running without AI fixes: {:#}", err);
            settings.ai = false;
        }
    }
}

pub fn print_ai_fixes_token_rejected() {
    eprintln!("{}", ai_fixes_token_rejected_message(env_token().is_some()));
}

fn ai_fixes_token_rejected_message(token_from_env: bool) -> &'static str {
    if token_from_env {
        "Qlty Cloud rejected the token in QLTY_TOKEN, so AI fixes were skipped."
    } else {
        "Qlty Cloud rejected your login, so AI fixes were skipped. Run `qlty auth login` to log in again."
    }
}

pub fn login_via_browser() -> Result<String> {
    auth_via_browser().map(|token| token.trim().to_string())
}

#[derive(Debug, PartialEq)]
pub enum SavedLogin {
    Token(String),
    Missing,
    NoStorage,
}

pub fn saved_login() -> Result<SavedLogin> {
    saved_login_from(read_token())
}

fn saved_login_from(read: Result<String>) -> Result<SavedLogin> {
    match read {
        Ok(token) => Ok(SavedLogin::Token(token.trim().to_string())),
        Err(err) if is_missing_login(&err) => Ok(SavedLogin::Missing),
        Err(err) if is_storage_unavailable(&err) => {
            debug!("No credential storage on this machine: {err:#}");
            Ok(SavedLogin::NoStorage)
        }
        Err(err) => Err(err),
    }
}

pub fn env_token() -> Option<String> {
    token_from_env_value(env::var(TOKEN_ENV_VAR).ok())
}

fn token_from_env_value(value: Option<String>) -> Option<String> {
    value
        .map(|token| token.trim().to_string())
        .filter(|token| !token.is_empty())
}

fn resolve_auth_token(
    saved_login: Result<SavedLogin>,
    validate_token: impl Fn(&str) -> Result<()>,
) -> Result<String> {
    let token = match saved_login? {
        SavedLogin::Token(token) => token,
        SavedLogin::Missing => bail!(NOT_LOGGED_IN),
        SavedLogin::NoStorage => bail!(NO_STORAGE),
    };
    match validate_token(&token) {
        Ok(()) => Ok(token),
        Err(err) if is_rejected_token(&err) => {
            warn!("Saved auth token was rejected: {err}");
            Err(anyhow!(LOGIN_EXPIRED))
        }
        Err(err) => Err(err
            .context("Couldn't reach Qlty Cloud to check your login. Your login is still saved.")),
    }
}

pub fn store_checked_token(token: &str) -> Result<()> {
    check_and_store_token(token, validate_auth_token, write_token)
}

fn check_and_store_token(
    token: &str,
    validate_token: impl Fn(&str) -> Result<()>,
    store_token: impl Fn(&str) -> Result<()>,
) -> Result<()> {
    let token = token.trim();
    match validate_token(token) {
        Ok(()) => store_token(token),
        Err(err) if is_rejected_token(&err) => bail!(TOKEN_REJECTED),
        Err(err) => {
            Err(err.context("Couldn't reach Qlty Cloud to check the token, so it wasn't saved"))
        }
    }
}

fn validate_auth_token(auth_token: &str) -> Result<()> {
    let client = qlty_cloud::Client::new(None, Some(auth_token.into()));
    client.get("/user")?.call()?;
    Ok(())
}

fn is_rejected_token(err: &Error) -> bool {
    err.is::<InvalidTokenCharacterError>()
        || matches!(
            err.downcast_ref::<ureq::Error>(),
            Some(ureq::Error::Status(401, _))
        )
}

fn auth_via_browser() -> Result<String> {
    let state = AppState::default();
    let (server, replies) = launch_login_server(state.clone())?;
    info!("Auth login server started on port {}", server.base_url);

    eprintln!(
        "Opening {} in your browser. Once you've logged in there, come back to the terminal.",
        style(&state.login_url).bold().green()
    );
    thread::sleep(Duration::from_millis(500));

    let hostname = whoami::fallible::hostname().ok();
    let open_url = state.login_page_url(&server.base_url, hostname.as_deref())?;
    info!("Opening browser to {}", open_url);
    open_login_page(&open_url, webbrowser::open, std::io::stderr().is_terminal())?;

    let token = wait_for_login(&replies, LOGIN_TIMEOUT)?;
    eprintln!("Login successful! Your credentials have been stored for future use.");
    Ok(token)
}

fn open_login_page(
    url: &str,
    open: impl Fn(&str) -> std::io::Result<()>,
    stderr_is_terminal: bool,
) -> Result<()> {
    if let Err(err) = open(url) {
        if !stderr_is_terminal {
            return Err(Error::from(err).context(NO_BROWSER));
        }
        warn!("Failed to open browser: {}", err);
        eprintln!(
            "Couldn't open a browser. Open this URL to log in, or run `qlty auth login --token` to paste a token instead:\n\n  {}\n",
            style(url).underlined()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{bail, Context};

    #[test]
    fn saved_login_token_is_trimmed() {
        assert_eq!(
            saved_login_from(Ok(" qltyp_saved\n".to_string())).unwrap(),
            SavedLogin::Token("qltyp_saved".to_string())
        );
    }

    #[test]
    fn saved_login_is_missing_when_credential_is_missing() {
        let read: Result<String> =
            Err(keyring::Error::NoEntry).context("Failed to get access token");
        assert_eq!(saved_login_from(read).unwrap(), SavedLogin::Missing);
    }

    #[test]
    fn saved_login_has_no_storage_when_credential_storage_cannot_open() {
        let read: Result<String> = Err(credentials::StorageUnavailable(
            keyring::Error::PlatformFailure(std::io::Error::other("keyctl blocked").into()),
        )
        .into());
        assert_eq!(saved_login_from(read).unwrap(), SavedLogin::NoStorage);
    }

    #[test]
    fn saved_login_errors_when_credential_storage_fails() {
        let read: Result<String> = Err(keyring::Error::NoStorageAccess(
            std::io::Error::other("keychain locked").into(),
        ))
        .context("Failed to get access token");
        assert!(saved_login_from(read).is_err());
    }

    fn unauthorized() -> Error {
        ureq::Error::Status(401, ureq::Response::new(401, "Unauthorized", "").unwrap()).into()
    }

    #[test]
    fn uses_saved_token_that_qlty_cloud_accepts() {
        let result =
            resolve_auth_token(Ok(SavedLogin::Token("qltyp_saved".to_string())), |_| Ok(()));
        assert_eq!(result.unwrap(), "qltyp_saved");
    }

    #[test]
    fn asks_to_log_in_without_saved_token() {
        let result = resolve_auth_token(Ok(SavedLogin::Missing), |_| Ok(()));
        assert_eq!(result.unwrap_err().to_string(), NOT_LOGGED_IN);
    }

    #[test]
    fn suggests_qlty_token_without_credential_storage() {
        let result = resolve_auth_token(Ok(SavedLogin::NoStorage), |_| Ok(()));
        assert_eq!(result.unwrap_err().to_string(), NO_STORAGE);
    }

    #[test]
    fn asks_to_log_in_again_when_saved_token_is_rejected() {
        let result = resolve_auth_token(Ok(SavedLogin::Token("qltyp_saved".to_string())), |_| {
            Err(unauthorized())
        });
        assert_eq!(result.unwrap_err().to_string(), LOGIN_EXPIRED);
    }

    #[test]
    fn keeps_saved_token_when_error_is_not_caused_by_token() {
        let result = resolve_auth_token(Ok(SavedLogin::Token("qltyp_saved".to_string())), |_| {
            bail!("relative URL without a base")
        });
        assert_eq!(
            result.unwrap_err().to_string(),
            "Couldn't reach Qlty Cloud to check your login. Your login is still saved."
        );
    }

    #[test]
    fn stores_trimmed_token_that_qlty_cloud_accepts() {
        let stored = std::cell::RefCell::new(Vec::new());
        check_and_store_token(
            " qltp_new\n",
            |_| Ok(()),
            |token| {
                stored.borrow_mut().push(token.to_string());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(stored.into_inner(), vec!["qltp_new".to_string()]);
    }

    #[test]
    fn checks_the_trimmed_token_with_qlty_cloud() {
        let checked = std::cell::RefCell::new(Vec::new());
        check_and_store_token(
            " qltp_new\n",
            |token| {
                checked.borrow_mut().push(token.to_string());
                Ok(())
            },
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(checked.into_inner(), vec!["qltp_new".to_string()]);
    }

    #[test]
    fn refuses_token_that_qlty_cloud_rejects() {
        let stored = std::cell::RefCell::new(Vec::new());
        let result = check_and_store_token(
            "qltp_bad",
            |_| Err(unauthorized()),
            |token| {
                stored.borrow_mut().push(token.to_string());
                Ok(())
            },
        );
        assert_eq!(result.unwrap_err().to_string(), TOKEN_REJECTED);
        assert!(stored.into_inner().is_empty());
    }

    #[test]
    fn saves_nothing_when_qlty_cloud_cannot_be_reached() {
        let stored = std::cell::RefCell::new(Vec::new());
        let result = check_and_store_token(
            "qltp_new",
            |_| bail!("connection refused"),
            |token| {
                stored.borrow_mut().push(token.to_string());
                Ok(())
            },
        );
        assert_eq!(
            result.unwrap_err().to_string(),
            "Couldn't reach Qlty Cloud to check the token, so it wasn't saved"
        );
        assert!(stored.into_inner().is_empty());
    }

    fn no_browser(_: &str) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no browser",
        ))
    }

    #[test]
    fn login_page_prints_url_at_terminal_when_browser_cannot_open() {
        assert!(open_login_page("https://qlty.sh/login", no_browser, true).is_ok());
    }

    #[test]
    fn login_page_suggests_token_without_terminal_when_browser_cannot_open() {
        assert_eq!(
            open_login_page("https://qlty.sh/login", no_browser, false)
                .unwrap_err()
                .to_string(),
            NO_BROWSER
        );
    }

    #[test]
    fn env_token_ignores_empty_value() {
        assert_eq!(token_from_env_value(Some(String::new())), None);
    }

    #[test]
    fn env_token_ignores_whitespace_value() {
        assert_eq!(token_from_env_value(Some(" \n".to_string())), None);
    }

    #[test]
    fn env_token_trims_value() {
        assert_eq!(
            token_from_env_value(Some(" qltyp_from_env\n".to_string())),
            Some("qltyp_from_env".to_string())
        );
    }

    #[test]
    fn turns_off_ai_fixes_without_token() {
        let mut settings = Settings {
            ai: true,
            ..Default::default()
        };
        set_ai_fixes_token(&mut settings, Err(Error::msg("no saved login")));
        assert!(!settings.ai);
    }

    #[test]
    fn keeps_ai_fixes_with_token() {
        let mut settings = Settings {
            ai: true,
            ..Default::default()
        };
        set_ai_fixes_token(&mut settings, Ok("qltyp_saved".to_string()));
        assert!(settings.ai);
    }

    #[test]
    fn stores_token_for_ai_fixes() {
        let mut settings = Settings {
            ai: true,
            ..Default::default()
        };
        set_ai_fixes_token(&mut settings, Ok("qltyp_saved".to_string()));
        assert_eq!(settings.auth_token, Some("qltyp_saved".to_string()));
    }

    #[test]
    fn rejected_ai_fixes_token_names_qlty_token() {
        assert_eq!(
            ai_fixes_token_rejected_message(true),
            "Qlty Cloud rejected the token in QLTY_TOKEN, so AI fixes were skipped."
        );
    }

    #[test]
    fn rejected_ai_fixes_token_suggests_login() {
        assert_eq!(
            ai_fixes_token_rejected_message(false),
            "Qlty Cloud rejected your login, so AI fixes were skipped. Run `qlty auth login` to log in again."
        );
    }

    #[test]
    fn forbidden_does_not_reject_token() {
        let forbidden: Error =
            ureq::Error::Status(403, ureq::Response::new(403, "Forbidden", "").unwrap()).into();
        assert!(!is_rejected_token(&forbidden));
    }

    #[test]
    fn token_with_invalid_header_character_is_rejected() {
        assert!(is_rejected_token(
            &qlty_cloud::bearer_authorization_header("qltyp_saved\r").unwrap_err()
        ));
    }
}
