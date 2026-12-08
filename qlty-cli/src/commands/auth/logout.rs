use crate::auth::{clear_auth_token, is_missing_login};
use crate::{Arguments, CommandError, CommandSuccess};
use anyhow::Result;
use clap::Args;
use console::style;

#[derive(Args, Debug)]
pub struct Logout {}

impl Logout {
    pub fn execute(&self, _args: &Arguments) -> Result<CommandSuccess, CommandError> {
        if removed_saved_login(clear_auth_token())? {
            eprintln!(
                "Removed the saved login from this machine. Its token keeps working until it expires or you delete it at {}",
                style("https://qlty.sh/user/settings/tokens").underlined()
            );
        } else {
            eprintln!("No login is saved on this machine.");
        }
        CommandSuccess::ok()
    }
}

fn removed_saved_login(result: Result<()>) -> Result<bool> {
    match result {
        Ok(()) => Ok(true),
        Err(err) if is_missing_login(&err) => Ok(false),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    #[test]
    fn reports_removed_login() {
        assert!(removed_saved_login(Ok(())).unwrap());
    }

    #[test]
    fn treats_missing_login_as_logged_out() {
        let result: Result<()> =
            Err(keyring::Error::NoEntry).context("Failed to delete access token");
        assert!(!removed_saved_login(result).unwrap());
    }

    #[test]
    fn fails_when_credential_storage_fails() {
        let result: Result<()> = Err(keyring::Error::NoStorageAccess(
            std::io::Error::other("keychain locked").into(),
        ))
        .context("Failed to delete access token");
        assert!(removed_saved_login(result).is_err());
    }
}
