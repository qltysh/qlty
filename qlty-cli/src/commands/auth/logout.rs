use crate::auth::clear_auth_token;
use crate::{Arguments, CommandError, CommandSuccess};
use anyhow::Result;
use clap::Args;
use console::style;

#[derive(Args, Debug)]
pub struct Logout {}

impl Logout {
    pub fn execute(&self, _args: &Arguments) -> Result<CommandSuccess, CommandError> {
        clear_auth_token()?;
        eprintln!(
            "Removed the saved login from this machine. Its token keeps working until it expires or you delete it at {}",
            style("https://qlty.sh/user/settings/tokens").underlined()
        );
        CommandSuccess::ok()
    }
}
