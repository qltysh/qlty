use crate::{
    auth::{env_token, load_or_retrieve_auth_token},
    Arguments, CommandError, CommandSuccess,
};
use anyhow::Result;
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
            Err(_) => {
                return CommandError::err(
                    "No access token available. Please login with 'qlty auth login'",
                );
            }
        }

        CommandSuccess::ok()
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
    fn keeps_http_error_when_saved_token_is_rejected() {
        assert!(matches!(
            user_response(unauthorized(), false),
            Err(CommandError::Unknown { source }) if source.is::<ureq::Error>()
        ));
    }
}
