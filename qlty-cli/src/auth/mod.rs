mod auth_flow;
mod credentials;
use anyhow::{Error, Result};
use auth_flow::{launch_login_server, wait_for_login, AppState};
use console::style;
pub use credentials::{
    delete_token as clear_auth_token, is_missing as is_missing_login,
    write_token as store_auth_token,
};
use credentials::{is_unavailable as is_storage_unavailable, read_token};
use qlty_check::Settings;
use qlty_cloud::InvalidTokenCharacterError;
use std::{env, io::IsTerminal as _, thread, time::Duration};
use tracing::{debug, info, warn};

const TOKEN_ENV_VAR: &str = "QLTY_TOKEN";
pub const LOGIN_EXPIRED: &str =
    "Your Qlty Cloud login expired or was deleted. Run `qlty auth login` to log in again.";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BrowserFallback {
    Fail,
    PrintUrl,
}

pub fn load_or_retrieve_auth_token() -> Result<String> {
    if let Some(token) = env_token() {
        // bypass validation when env var is set since this is an intentional override of credential lookup
        return Ok(token);
    }

    resolve_auth_token(
        || read_token().map(|token| token.trim().to_string()),
        validate_auth_token,
        || auth_via_browser(BrowserFallback::Fail).map(|token| token.trim().to_string()),
    )
}

pub fn load_ai_fixes_token(settings: &mut Settings) {
    set_ai_fixes_token(settings, load_or_retrieve_auth_token());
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
    auth_via_browser(BrowserFallback::PrintUrl).map(|token| token.trim().to_string())
}

pub fn has_saved_login() -> bool {
    saved_login(read_token())
}

pub fn saved_token() -> Result<Option<String>> {
    saved_token_from(read_token())
}

fn saved_token_from(read: Result<String>) -> Result<Option<String>> {
    match read {
        Ok(token) => Ok(Some(token.trim().to_string())),
        Err(err) if is_missing_login(&err) => Ok(None),
        Err(err) if is_storage_unavailable(&err) => {
            debug!("No credential storage, so no saved login: {err:#}");
            Ok(None)
        }
        Err(err) => Err(err),
    }
}

fn saved_login(read: Result<String>) -> bool {
    !matches!(read, Err(err) if is_missing_login(&err))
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
    read_token: impl Fn() -> Result<String>,
    validate_token: impl Fn(&str) -> Result<()>,
    login: impl Fn() -> Result<String>,
) -> Result<String> {
    if let Ok(token) = read_token() {
        match validate_token(&token) {
            Ok(()) => return Ok(token),
            Err(err) if is_rejected_token(&err) => {
                warn!("Saved auth token was rejected, attempting to re-authenticate");
                eprintln!(
                    "Your Qlty Cloud login expired or was deleted. Log in again to replace it."
                );
            }
            Err(err) => {
                return Err(err.context(
                    "Couldn't reach Qlty Cloud to check your login. Your login is still saved.",
                ))
            }
        }
    }

    let token = login()?;
    validate_token(&token)?;
    Ok(token)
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

fn auth_via_browser(fallback: BrowserFallback) -> Result<String> {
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
    open_login_page(
        &open_url,
        webbrowser::open,
        fallback,
        std::io::stderr().is_terminal(),
    )?;

    let token = wait_for_login(&replies, LOGIN_TIMEOUT)?;
    eprintln!("Login successful! Your credentials have been stored for future use.");
    Ok(token)
}

fn open_login_page(
    url: &str,
    open: impl Fn(&str) -> std::io::Result<()>,
    fallback: BrowserFallback,
    stderr_is_terminal: bool,
) -> Result<()> {
    if let Err(err) = open(url) {
        // Only an explicit login waits for someone to open the URL by hand. Other callers can run unattended, such as in CI.
        if fallback == BrowserFallback::Fail || !stderr_is_terminal {
            return Err(Error::from(err).context("Couldn't open a browser to log in"));
        }
        warn!("Failed to open browser: {}", err);
        eprintln!(
            "Couldn't open a browser. Open this URL to log in:\n\n  {}\n",
            style(url).underlined()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{bail, Context};
    use std::cell::Cell;

    #[test]
    fn saved_login_when_token_is_read() {
        assert!(saved_login(Ok("qltyp_saved".to_string())));
    }

    #[test]
    fn no_saved_login_when_credential_is_missing() {
        let read: Result<String> =
            Err(keyring::Error::NoEntry).context("Failed to get access token");
        assert!(!saved_login(read));
    }

    #[test]
    fn saved_login_when_credential_storage_fails() {
        let read: Result<String> = Err(keyring::Error::NoStorageAccess(
            std::io::Error::other("keychain locked").into(),
        ))
        .context("Failed to get access token");
        assert!(saved_login(read));
    }

    #[test]
    fn saved_token_is_trimmed() {
        assert_eq!(
            saved_token_from(Ok(" qltyp_saved\n".to_string())).unwrap(),
            Some("qltyp_saved".to_string())
        );
    }

    #[test]
    fn no_saved_token_when_credential_is_missing() {
        let read: Result<String> =
            Err(keyring::Error::NoEntry).context("Failed to get access token");
        assert_eq!(saved_token_from(read).unwrap(), None);
    }

    #[test]
    fn no_saved_token_without_credential_storage() {
        let read: Result<String> = Err(credentials::StorageUnavailable(
            keyring::Error::PlatformFailure(std::io::Error::other("keyctl blocked").into()),
        )
        .into());
        assert_eq!(saved_token_from(read).unwrap(), None);
    }

    #[test]
    fn saved_token_errors_when_credential_storage_fails() {
        let read: Result<String> = Err(keyring::Error::NoStorageAccess(
            std::io::Error::other("keychain locked").into(),
        ))
        .context("Failed to get access token");
        assert!(saved_token_from(read).is_err());
    }

    fn unauthorized() -> Error {
        ureq::Error::Status(401, ureq::Response::new(401, "Unauthorized", "").unwrap()).into()
    }

    #[test]
    fn keeps_saved_token_when_error_is_not_caused_by_token() {
        let logins = Cell::new(0);
        let result = resolve_auth_token(
            || Ok("qltyp_saved".to_string()),
            |_| bail!("relative URL without a base"),
            || {
                logins.set(logins.get() + 1);
                Ok("qltyp_new".to_string())
            },
        );
        assert!(result.is_err());
        assert_eq!(logins.get(), 0);
    }

    #[test]
    fn replaces_rejected_saved_token_with_new_login() {
        let result = resolve_auth_token(
            || Ok("qltyp_saved".to_string()),
            |token| {
                (token != "qltyp_saved")
                    .then_some(())
                    .ok_or_else(unauthorized)
            },
            || Ok("qltyp_new".to_string()),
        );
        assert_eq!(result.unwrap(), "qltyp_new");
    }

    #[test]
    fn fails_when_new_login_is_rejected() {
        let result = resolve_auth_token(
            || bail!("no saved token"),
            |_| Err(unauthorized()),
            || Ok("qltyp_new".to_string()),
        );
        assert!(result.is_err());
    }

    fn no_browser(_: &str) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no browser",
        ))
    }

    #[test]
    fn login_page_prints_url_at_terminal_when_browser_cannot_open() {
        assert!(open_login_page(
            "https://qlty.sh/login",
            no_browser,
            BrowserFallback::PrintUrl,
            true
        )
        .is_ok());
    }

    #[test]
    fn login_page_fails_without_terminal_when_browser_cannot_open() {
        assert!(open_login_page(
            "https://qlty.sh/login",
            no_browser,
            BrowserFallback::PrintUrl,
            false
        )
        .is_err());
    }

    #[test]
    fn login_page_fails_at_terminal_when_caller_cannot_wait() {
        assert!(open_login_page(
            "https://qlty.sh/login",
            no_browser,
            BrowserFallback::Fail,
            true
        )
        .is_err());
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
