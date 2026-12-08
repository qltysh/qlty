use crate::{
    auth::{env_token, has_saved_login, load_or_retrieve_auth_token},
    Arguments, CommandError, CommandSuccess,
};
use anyhow::{Error, Result};
use clap::Args;
use qlty_cloud::Client;
#[derive(Args, Debug)]
pub struct Whoami {}

impl Whoami {
    pub fn execute(&self, _args: &Arguments) -> Result<CommandSuccess, CommandError> {
        match load_or_retrieve_auth_token() {
            Ok(token) => {
                let client = Client::new(None, Some(token));
                let response = user_response(client.get("/user")?.call(), env_token().is_some())?;
                let json = response.into_json::<serde_json::Value>()?;

                match json.get("email") {
                    Some(email_value) => match email_value.as_str() {
                        Some(email) => println!("{}", email),
                        None => return CommandError::err("Invalid email format"),
                    },
                    None => return CommandError::err("Email not found"),
                };
            }
            Err(err) => return Err(token_error(err, has_saved_login()).into()),
        }

        CommandSuccess::ok()
    }
}

fn token_error(err: Error, saved_login: bool) -> Error {
    if saved_login {
        err
    } else {
        err.context("No login is saved on this machine")
    }
}

fn user_response(
    result: Result<ureq::Response, ureq::Error>,
    token_from_env: bool,
) -> Result<ureq::Response, CommandError> {
    match result {
        Err(ureq::Error::Status(401, _)) if token_from_env => Err(CommandError::new(
            "Qlty Cloud rejected the token in QLTY_TOKEN",
        )),
        result => Ok(result?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unauthorized() -> Result<ureq::Response, ureq::Error> {
        Err(ureq::Error::Status(
            401,
            ureq::Response::new(401, "Unauthorized", "").unwrap(),
        ))
    }

    #[test]
    fn names_qlty_token_when_it_is_rejected() {
        assert!(matches!(
            user_response(unauthorized(), true),
            Err(CommandError::Unknown { source })
                if source.to_string() == "Qlty Cloud rejected the token in QLTY_TOKEN"
        ));
    }

    #[test]
    fn shows_login_error_when_login_is_saved() {
        let err = token_error(
            anyhow::anyhow!(
                "Couldn't reach Qlty Cloud to check your login. Your login is still saved."
            ),
            true,
        );
        assert_eq!(
            format!("{err:#}"),
            "Couldn't reach Qlty Cloud to check your login. Your login is still saved."
        );
    }

    #[test]
    fn shows_login_error_under_no_saved_login() {
        let err = token_error(anyhow::anyhow!("Login was canceled in the browser."), false);
        assert_eq!(
            format!("{err:#}"),
            "No login is saved on this machine: Login was canceled in the browser."
        );
    }

    #[test]
    fn keeps_http_error_when_saved_token_is_rejected() {
        assert!(matches!(
            user_response(unauthorized(), false),
            Err(CommandError::Unknown { source }) if source.is::<ureq::Error>()
        ));
    }
}
