use super::credentials::write_token;
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use http::Uri;
use serde::Deserialize;
use serde_json::json;
use serde_querystring::ParseMode;
use sha2::{Digest, Sha256};
use std::{
    fmt::Display,
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc, RwLock,
    },
    thread::spawn,
    time::Duration,
};
use thiserror::Error;
use tiny_http::{Header, Response, ResponseBox, Server};
use tracing::error;
use url::Url;
use uuid::Uuid;

const LOGIN_URL: &str = "https://qlty.sh/auth/cli";
const LOGIN_URL_ENV: &str = "QLTY_AUTH_LOGIN_URL";

#[derive(Error, Debug)]
pub enum LoginError {
    #[error("Login was canceled in the browser.")]
    Canceled,
    #[error("Login timed out after 5 minutes. Run the command again to start a new login.")]
    TimedOut,
}

#[derive(Deserialize, Debug)]
struct AuthFlowQueryParams {
    state: String,
    code: Option<String>,
    login_code: Option<String>,
    error: Option<String>,
    redirect_uri: Option<String>,
}

enum Reply {
    Token { token: String, redirect_uri: String },
    LoginCode { code: String, redirect_uri: String },
    Error(String),
}

type Exchange = fn(&AppState, &str) -> Result<String>;

#[derive(Clone)]
pub struct AppState {
    pub login_url: String,
    pub original_state: String,
    code_verifier: String,
    exchange: Exchange,
}

impl Default for AppState {
    fn default() -> Self {
        AppState {
            login_url: std::env::var(LOGIN_URL_ENV).unwrap_or(LOGIN_URL.to_string()),
            original_state: Uuid::new_v4().to_string(),
            code_verifier: URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>()),
            exchange: exchange_with_qlty_cloud,
        }
    }
}

impl AppState {
    pub fn login_page_url(&self, redirect_uri: &str, hostname: Option<&str>) -> Result<String> {
        let mut request = qlty_config::http::get(&self.login_url)?
            .query("redirect_uri", redirect_uri)
            .query("state", &self.original_state)
            .query("code_challenge", &code_challenge(&self.code_verifier))
            .query("code_challenge_method", "S256");
        if let Some(hostname) = hostname {
            request = request.query("hostname", hostname);
        }
        Ok(request.request_url()?.as_url().to_string())
    }
}

pub fn wait_for_login(replies: &Receiver<Result<String>>, timeout: Duration) -> Result<String> {
    match replies.recv_timeout(timeout) {
        Ok(reply) => reply,
        Err(RecvTimeoutError::Timeout) => Err(LoginError::TimedOut.into()),
        Err(RecvTimeoutError::Disconnected) => {
            bail!("The CLI stopped listening for the browser before the login finished")
        }
    }
}

fn code_challenge(code_verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()))
}

fn token_url(login_url: &str) -> Result<String> {
    let mut url =
        Url::parse(login_url).with_context(|| format!("Invalid login URL: {}", login_url))?;
    url.path_segments_mut()
        .map_err(|_| anyhow!("Invalid login URL: {}", login_url))?
        .pop_if_empty()
        .push("token");
    Ok(url.to_string())
}

fn exchange_with_qlty_cloud(state: &AppState, code: &str) -> Result<String> {
    let request = qlty_config::http::post(&token_url(&state.login_url)?)?;
    exchange_login_code(request, code, &state.code_verifier)
}

#[derive(Deserialize)]
struct ExchangeResponse {
    token: String,
}

fn exchange_login_code(request: ureq::Request, code: &str, code_verifier: &str) -> Result<String> {
    match request.send_json(json!({ "code": code, "code_verifier": code_verifier })) {
        Ok(response) => Ok(response
            .into_json::<ExchangeResponse>()
            .context("Qlty Cloud sent an unexpected reply to the login")?
            .token),
        Err(ureq::Error::Status(400, _)) => {
            bail!("Qlty Cloud didn't accept the login code. Start the login again.")
        }
        Err(err) => Err(err).context("Couldn't reach Qlty Cloud to finish the login"),
    }
}

pub struct ServerResponse {
    pub base_url: String,
    shutdown_send: Sender<()>,
    server: Arc<RwLock<Server>>,
}

impl Drop for ServerResponse {
    fn drop(&mut self) {
        self.server.read().unwrap().unblock();
        if let Err(e) = self.shutdown_send.send(()) {
            error!("Failed to send shutdown signal: {}", e);
        }
    }
}

impl Display for ServerResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.base_url)
    }
}

fn redirect_matches(expected: String, actual: String) -> bool {
    if let Ok(expected_uri) = expected.parse::<Uri>() {
        if let Ok(actual_uri) = actual.parse::<Uri>() {
            return expected_uri.scheme() == actual_uri.scheme()
                && expected_uri.host() == actual_uri.host()
                && expected_uri.port_u16() == actual_uri.port_u16();
        }
    }

    false
}

fn parse_reply(url: &str, state: &AppState) -> Result<Reply> {
    let uri = url.parse::<Uri>()?;
    let query = uri
        .query()
        .ok_or_else(|| anyhow!("No query parameters found in request"))?;
    let params = serde_querystring::from_str::<AuthFlowQueryParams>(query, ParseMode::UrlEncoded)
        .with_context(|| "invalid parameter")?;

    if params.state != state.original_state {
        bail!("State does not match original state");
    }

    if let Some(error) = params.error {
        return Ok(Reply::Error(error));
    }

    let redirect_uri = params
        .redirect_uri
        .ok_or_else(|| anyhow!("Missing redirect URI"))?;
    if !redirect_matches(state.login_url.clone(), redirect_uri.clone()) {
        bail!("Redirect URI does not match login URL");
    }

    // The new login sends a single-use code in `login_code`. The old login sends the token itself in `code`.
    match (params.login_code, params.code) {
        (Some(code), _) => Ok(Reply::LoginCode { code, redirect_uri }),
        (None, Some(token)) => Ok(Reply::Token {
            token,
            redirect_uri,
        }),
        (None, None) => bail!("Missing login code"),
    }
}

fn finish(
    reply: Reply,
    state: &AppState,
    store_token: impl Fn(&str) -> Result<()>,
) -> (ResponseBox, Result<String>) {
    let (token, redirect_uri) = match reply {
        Reply::Error(error) => {
            let err = if error == "access_denied" {
                LoginError::Canceled.into()
            } else {
                anyhow!("Login failed in the browser: {}", error)
            };
            let page = format!("{} You can close this tab.", err);
            return (Response::from_string(page).boxed(), Err(err));
        }
        Reply::Token {
            token,
            redirect_uri,
        } => (Ok(token), redirect_uri),
        Reply::LoginCode { code, redirect_uri } => ((state.exchange)(state, &code), redirect_uri),
    };

    let result = token.and_then(|token| {
        store_token(&token).context("Failed to store auth token in credential storage")?;
        Ok(token)
    });
    let response = match (&result, Header::from_bytes("Location", redirect_uri)) {
        (Ok(_), Ok(location)) => Response::empty(307).with_header(location).boxed(),
        (Ok(_), Err(())) => Response::from_string("Logged in. You can close this tab.").boxed(),
        (Err(err), _) => Response::from_string(format!("Error: {}", err))
            .with_status_code(400)
            .boxed(),
    };
    (response, result)
}

pub fn launch_login_server(state: AppState) -> Result<(ServerResponse, Receiver<Result<String>>)> {
    let server =
        Server::http("127.0.0.1:0").map_err(|e| anyhow!("Failed to start server: {}", e))?;

    let (shutdown_send, shutdown_recv): (Sender<()>, Receiver<()>) = mpsc::channel();
    let (reply_send, reply_recv) = mpsc::channel();
    let ip = server
        .server_addr()
        .to_ip()
        .ok_or_else(|| anyhow!("Failed to determine server address"))?;
    let base_url = format!("http://{}", ip);

    let server = Arc::new(RwLock::new(server));
    let server_copy = server.clone();
    spawn(move || run_login_server_loop(server, &state, shutdown_recv, reply_send));

    Ok((
        ServerResponse {
            base_url,
            shutdown_send,
            server: server_copy,
        },
        reply_recv,
    ))
}

fn run_login_server_loop(
    server: Arc<RwLock<Server>>,
    state: &AppState,
    shutdown_recv: Receiver<()>,
    reply_send: Sender<Result<String>>,
) {
    loop {
        match server.read().unwrap().recv() {
            Ok(request) => match parse_reply(request.url(), state) {
                Ok(reply) => {
                    let (response, result) = finish(reply, state, write_token);
                    if let Err(e) = request.respond(response) {
                        error!("Failed to send response: {}", e);
                    }
                    reply_send.send(result).ok();
                    // shutdown server
                    return;
                }
                Err(e) => {
                    let response =
                        Response::from_string(format!("Error: {}", e)).with_status_code(400);
                    request.respond(response).ok();
                    error!("Failed to process request: {}", e);
                }
            },
            Err(e) => error!("Failed to receive request: {}", e),
        }

        if shutdown_recv.try_recv().is_ok() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::credentials::{read_token, set_mock_entry};
    use keyring::{mock, set_default_credential_builder, Entry};
    use std::sync::Once;
    use std::thread;

    static INIT: Once = Once::new();

    fn stub_exchange(_: &AppState, code: &str) -> Result<String> {
        (code == "LOGINCODE")
            .then(|| "ABCDEFG".to_string())
            .ok_or_else(|| anyhow!("invalid_grant"))
    }

    impl AppState {
        fn test(original_state: &str) -> Self {
            INIT.call_once(|| {
                let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
                set_default_credential_builder(mock::default_credential_builder());
                set_mock_entry(Arc::new(
                    Entry::new("qlty-cli-test", "qlty-cli-test").unwrap(),
                ));
            });

            let mut state = AppState::default();
            state.original_state = original_state.to_string();
            state.login_url = "https://example.com".to_string();
            state.exchange = stub_exchange;
            state
        }
    }

    fn exchange_stub(status: u16, body: &'static str) -> (String, thread::JoinHandle<String>) {
        let server = Server::http("127.0.0.1:0").unwrap();
        let url = format!(
            "http://{}/auth/cli/token",
            server.server_addr().to_ip().unwrap()
        );
        let handle = thread::spawn(move || {
            let mut request = server.recv().unwrap();
            let mut received = String::new();
            request.as_reader().read_to_string(&mut received).unwrap();
            request
                .respond(Response::from_string(body).with_status_code(status))
                .unwrap();
            received
        });
        (url, handle)
    }

    #[test]
    fn test_auth_flow_get() {
        let state = AppState::test("123");
        let (server, _replies) = launch_login_server(state).unwrap();
        let resp = ureq::builder()
            .redirects(0)
            .build()
            .get(&server.base_url)
            .query("state", "123")
            .query("code", "ABCDEFG")
            .query("redirect_uri", "https://example.com")
            .call()
            .unwrap();

        assert_eq!(resp.status(), 307);
        assert_eq!(resp.header("Location").unwrap(), "https://example.com");
    }

    #[test]
    fn test_auth_flow_wrong_state() {
        let state = AppState::test("123");
        let (server, _replies) = launch_login_server(state).unwrap();
        assert!(ureq::get(&server.base_url)
            .query("state", "456")
            .query("code", "ABCDEFG")
            .query("redirect_uri", "https://example.com")
            .call()
            .is_err());
    }

    #[test]
    fn test_auth_flow_no_redirect_uri() {
        let state = AppState::test("123");
        let (server, _replies) = launch_login_server(state).unwrap();
        assert!(ureq::get(&server.base_url)
            .query("state", "123")
            .query("code", "ABCDEFG")
            .call()
            .is_err());
    }

    #[test]
    fn test_auth_flow_invalid_redirect_uri() {
        let state = AppState::test("123");
        let (server, _replies) = launch_login_server(state).unwrap();
        assert!(ureq::get(&server.base_url)
            .query("state", "123")
            .query("code", "ABCDEFG")
            .query("redirect_uri", "http://example.com")
            .call()
            .is_err());
    }

    #[test]
    fn test_auth_flow_server() {
        let state = AppState::test("123");
        let (server, _replies) = launch_login_server(state).unwrap();

        let response = ureq::builder()
            .redirects(0)
            .build()
            .get(&server.base_url)
            .query("state", "123")
            .query("code", "ABCDEFG")
            .query("redirect_uri", "https://example.com/?complete")
            .call()
            .unwrap();

        assert_eq!(response.status(), 307);
        assert_eq!(
            response.header("Location").unwrap(),
            "https://example.com/?complete"
        );

        thread::sleep(Duration::from_millis(100));

        // ensure server has shut-down
        assert!(ureq::get(&server.base_url)
            .timeout(Duration::from_millis(10))
            .call()
            .is_err());

        assert_eq!(read_token().unwrap(), "ABCDEFG");
    }

    #[test]
    fn test_auth_flow_old_login_replies_with_token() {
        let state = AppState::test("123");
        let (server, replies) = launch_login_server(state).unwrap();
        ureq::builder()
            .redirects(0)
            .build()
            .get(&server.base_url)
            .query("state", "123")
            .query("code", "ABCDEFG")
            .query("redirect_uri", "https://example.com/?complete")
            .call()
            .unwrap();

        assert_eq!(replies.recv().unwrap().unwrap(), "ABCDEFG");
    }

    #[test]
    fn test_auth_flow_login_code_is_exchanged_for_token() {
        let state = AppState::test("123");
        let (server, replies) = launch_login_server(state).unwrap();
        ureq::builder()
            .redirects(0)
            .build()
            .get(&server.base_url)
            .query("state", "123")
            .query("login_code", "LOGINCODE")
            .query("redirect_uri", "https://example.com/?complete")
            .call()
            .unwrap();

        assert_eq!(replies.recv().unwrap().unwrap(), "ABCDEFG");
    }

    #[test]
    fn test_auth_flow_refused_login_code_fails_login() {
        let state = AppState::test("123");
        let (server, replies) = launch_login_server(state).unwrap();
        let _ = ureq::get(&server.base_url)
            .query("state", "123")
            .query("login_code", "EXPIRED")
            .query("redirect_uri", "https://example.com/?complete")
            .call();

        assert!(replies.recv().unwrap().is_err());
    }

    #[test]
    fn test_auth_flow_cancel() {
        let state = AppState::test("123");
        let (server, replies) = launch_login_server(state).unwrap();
        ureq::get(&server.base_url)
            .query("state", "123")
            .query("error", "access_denied")
            .call()
            .unwrap();

        assert!(matches!(
            replies
                .recv()
                .unwrap()
                .unwrap_err()
                .downcast_ref::<LoginError>(),
            Some(LoginError::Canceled)
        ));
    }

    #[test]
    fn test_auth_flow_cancel_with_wrong_state_is_ignored() {
        let state = AppState::test("123");
        let (server, replies) = launch_login_server(state).unwrap();
        let _ = ureq::get(&server.base_url)
            .query("state", "456")
            .query("error", "access_denied")
            .call();

        assert!(replies.try_recv().is_err());
    }

    #[test]
    fn test_exchange_login_code_returns_token() {
        let (url, _received) = exchange_stub(
            200,
            r#"{"token":"qltyp_new","expires_at":"2027-03-05T00:00:00.000Z"}"#,
        );
        assert_eq!(
            exchange_login_code(ureq::post(&url), "LOGINCODE", "VERIFIER").unwrap(),
            "qltyp_new"
        );
    }

    #[test]
    fn test_exchange_login_code_sends_code_and_verifier() {
        let (url, received) = exchange_stub(200, r#"{"token":"qltyp_new"}"#);
        exchange_login_code(ureq::post(&url), "LOGINCODE", "VERIFIER").unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&received.join().unwrap()).unwrap(),
            json!({ "code": "LOGINCODE", "code_verifier": "VERIFIER" })
        );
    }

    #[test]
    fn test_exchange_login_code_refused() {
        let (url, _received) = exchange_stub(400, r#"{"error":"invalid_grant"}"#);
        assert!(exchange_login_code(ureq::post(&url), "LOGINCODE", "VERIFIER").is_err());
    }

    #[test]
    fn test_code_challenge() {
        assert_eq!(
            code_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn test_token_url() {
        assert_eq!(
            token_url("https://qlty.sh/auth/cli").unwrap(),
            "https://qlty.sh/auth/cli/token"
        );
    }

    #[test]
    fn test_login_page_url() {
        let state = AppState::test("123");
        let url = state
            .login_page_url("http://127.0.0.1:1234", Some("dana-laptop"))
            .unwrap();
        let params: Vec<(String, String)> = Url::parse(&url)
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect();
        assert_eq!(
            params,
            vec![
                (
                    "redirect_uri".to_string(),
                    "http://127.0.0.1:1234".to_string()
                ),
                ("state".to_string(), "123".to_string()),
                (
                    "code_challenge".to_string(),
                    code_challenge(&state.code_verifier)
                ),
                ("code_challenge_method".to_string(), "S256".to_string()),
                ("hostname".to_string(), "dana-laptop".to_string()),
            ]
        );
    }

    #[test]
    fn test_wait_for_login_times_out() {
        let (_send, replies) = mpsc::channel::<Result<String>>();
        assert!(matches!(
            wait_for_login(&replies, Duration::from_millis(10))
                .unwrap_err()
                .downcast_ref::<LoginError>(),
            Some(LoginError::TimedOut)
        ));
    }

    #[test]
    fn test_wait_for_login_fails_when_server_stops() {
        let (send, replies) = mpsc::channel::<Result<String>>();
        drop(send);
        assert!(wait_for_login(&replies, Duration::from_millis(10)).is_err());
    }

    #[test]
    fn test_finish_fails_when_token_cannot_be_saved() {
        let state = AppState::test("123");
        let reply = Reply::Token {
            token: "ABCDEFG".to_string(),
            redirect_uri: "https://example.com".to_string(),
        };
        let (_, result) = finish(reply, &state, |_| Err(anyhow!("keychain locked")));
        assert!(result.is_err());
    }

    #[test]
    fn test_auth_flow_browser_error_fails_login() {
        let state = AppState::test("123");
        let (server, replies) = launch_login_server(state).unwrap();
        ureq::get(&server.base_url)
            .query("state", "123")
            .query("error", "server_error")
            .call()
            .unwrap();

        assert_eq!(
            replies.recv().unwrap().unwrap_err().to_string(),
            "Login failed in the browser: server_error"
        );
    }

    #[test]
    fn test_parse_reply_without_code() {
        let state = AppState::test("123");
        assert_eq!(
            parse_reply(
                "/login/device?state=123&redirect_uri=https%3A%2F%2Fexample.com",
                &state
            )
            .err()
            .map(|err| err.to_string()),
            Some("Missing login code".to_string())
        );
    }

    #[test]
    fn test_redirect_matches() {
        assert!(redirect_matches(
            "https://example.com".to_string(),
            "https://example.com".to_string()
        ));
        assert!(redirect_matches(
            "https://example.com/a".to_string(),
            "https://example.com/b".to_string()
        ));
        assert!(!redirect_matches(
            "https://example.com".to_string(),
            "http://example.com".to_string()
        ));
        assert!(!redirect_matches(
            "https://example.com".to_string(),
            "https://example.com:8080".to_string()
        ));
        assert!(!redirect_matches(
            "https://example.com".to_string(),
            "https://not-example.com".to_string()
        ));
    }
}
