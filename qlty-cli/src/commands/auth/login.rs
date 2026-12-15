use crate::auth::{env_token, login_via_browser, store_auth_token};
use crate::{Arguments, CommandError, CommandSuccess};
use anyhow::{Context, Result};
use clap::Args;
use console::style;
use dialoguer::Input;
use std::io::{BufRead, IsTerminal};

#[derive(Args, Debug)]
pub struct Login {
    /// Log in with a CLI token from https://qlty.sh/user/settings/cli. Leave the value out, or use "-", to paste it or pipe it in
    #[arg(long, num_args = 0..=1, default_missing_value = "-")]
    pub token: Option<String>,
}

impl Login {
    pub fn execute(&self, _args: &Arguments) -> Result<CommandSuccess, CommandError> {
        if let Some(mut token) = self.token.clone() {
            if token.is_empty() || token == "-" {
                token = if std::io::stdin().is_terminal() {
                    eprintln!(
                        "Generate a token from {} and paste it here.",
                        style("https://qlty.sh/user/settings/cli")
                            .underlined()
                            .green()
                    );
                    Input::<String>::new()
                        .with_prompt("Token")
                        .interact_text()
                        .with_context(|| "Invalid input")?
                } else {
                    piped_token(std::io::stdin().lock())?
                };
            }

            store_auth_token(checked_token(&token)?)?;
            eprintln!("{}", style("Token saved successfully.").green());
            return CommandSuccess::ok();
        }
        browser_login(env_token(), login_via_browser)?;
        CommandSuccess::ok()
    }
}

fn browser_login(env_token: Option<String>, login: impl Fn() -> Result<String>) -> Result<()> {
    if env_token.is_some() {
        eprintln!(
            "QLTY_TOKEN is set, so the CLI uses it instead of a saved login. Unset QLTY_TOKEN to log in."
        );
        return Ok(());
    }
    login()?;
    Ok(())
}

fn piped_token(mut input: impl BufRead) -> Result<String> {
    let mut token = String::new();
    input
        .read_line(&mut token)
        .context("Couldn't read the token from standard input")?;
    Ok(token)
}

fn checked_token(token: &str) -> Result<&str, CommandError> {
    let token = token.trim();
    if !token.starts_with("qltp_") || token.len() < 32 {
        return Err(CommandError::new("Token is invalid"));
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn skips_browser_login_when_qlty_token_is_set() {
        let logins = Cell::new(0);
        browser_login(Some("qltyp_from_env".to_string()), || {
            logins.set(logins.get() + 1);
            Ok("qltyp_new".to_string())
        })
        .unwrap();
        assert_eq!(logins.get(), 0);
    }

    #[test]
    fn runs_browser_login_without_qlty_token() {
        let logins = Cell::new(0);
        browser_login(None, || {
            logins.set(logins.get() + 1);
            Ok("qltyp_new".to_string())
        })
        .unwrap();
        assert_eq!(logins.get(), 1);
    }

    fn fake_token(prefix: &str) -> String {
        format!("{prefix}{}", "x".repeat(40))
    }

    #[test]
    fn reads_first_line_of_piped_token() {
        let input = format!("{}\nnext\n", fake_token("qltp_"));
        assert_eq!(
            piped_token(input.as_bytes()).unwrap(),
            format!("{}\n", fake_token("qltp_"))
        );
    }

    #[test]
    fn checked_token_trims_line_endings() {
        let input = format!("{}\r\n", fake_token("qltp_"));
        assert_eq!(checked_token(&input).unwrap(), fake_token("qltp_"));
    }

    #[test]
    fn checked_token_rejects_short_token_padded_with_whitespace() {
        assert!(checked_token("qltp_xxxxxxxx          \n").is_err());
    }

    #[test]
    fn checked_token_rejects_token_without_qltp_prefix() {
        assert!(checked_token(&fake_token("qltcp_")).is_err());
    }
}
