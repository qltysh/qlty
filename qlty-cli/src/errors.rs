use crate::CommandSuccess;
use qlty_config::SetupError;
use std::io;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum CommandError {
    #[error("Config error")]
    Config,

    #[error("Lint error")]
    Lint,

    #[error("{message}")]
    InvalidOptions { message: String },

    /// A failure the user can act on: a one-line title and the advice
    /// printed under it.
    #[error("{title}")]
    Explained { title: String, detail: Vec<String> },

    #[error("Unknown error")]
    Unknown {
        #[from]
        source: anyhow::Error,
    },
}

impl CommandError {
    pub fn err(message: &str) -> Result<CommandSuccess, Self> {
        Err(Self::new(message))
    }

    pub fn new(message: &str) -> Self {
        CommandError::Unknown {
            source: anyhow::anyhow!(message.to_owned()),
        }
    }

    /// A fixed name for the kind of error. The message itself can hold file names, so
    /// telemetry sends this instead.
    pub fn category(&self) -> &'static str {
        match self {
            CommandError::InvalidOptions { .. } => "Invalid options",
            CommandError::Explained { .. } => "Explained error",
            CommandError::Config => "Config error",
            CommandError::Lint => "Lint error",
            CommandError::Unknown { source } => unknown_category(source),
        }
    }

    pub fn exit_code(&self) -> i32 {
        match self {
            CommandError::InvalidOptions { .. } => 1,
            CommandError::Explained { .. } => 1,
            CommandError::Config => 2,
            CommandError::Lint => 3,
            CommandError::Unknown { .. } => 99,
        }
    }
}

/// Most failures reach here without a type of their own, so the cause is looked up in the chain.
fn unknown_category(error: &anyhow::Error) -> &'static str {
    match error.downcast_ref::<SetupError>() {
        Some(SetupError::NotInRepository(_)) => "Not in a Git repository",
        Some(SetupError::NotAtRepositoryRoot(_)) => "Not at the repository root",
        Some(SetupError::NotSetUp(_)) => "Not set up",
        Some(SetupError::InvalidConfig(_)) => "Invalid config",
        None => error
            .chain()
            .find_map(cause_category)
            .unwrap_or("Unknown error"),
    }
}

fn cause_category(cause: &(dyn std::error::Error + 'static)) -> Option<&'static str> {
    if let Some(error) = cause.downcast_ref::<ureq::Error>() {
        Some(match error {
            ureq::Error::Status(..) => "HTTP error",
            ureq::Error::Transport(_) => "Network error",
        })
    } else if cause.is::<git2::Error>() {
        Some("Git error")
    } else {
        cause.downcast_ref::<io::Error>().map(|error| {
            // What a prompt returns when nobody can answer it.
            if error.to_string() == "not a terminal" {
                "No terminal"
            } else {
                "I/O error"
            }
        })
    }
}

impl From<ureq::Error> for CommandError {
    fn from(err: ureq::Error) -> CommandError {
        CommandError::Unknown { source: err.into() }
    }
}

impl From<std::io::Error> for CommandError {
    fn from(err: std::io::Error) -> CommandError {
        CommandError::Unknown { source: err.into() }
    }
}

impl From<serde_json::Error> for CommandError {
    fn from(error: serde_json::Error) -> Self {
        CommandError::Unknown {
            source: error.into(),
        }
    }
}

impl From<git2::Error> for CommandError {
    fn from(error: git2::Error) -> Self {
        CommandError::Unknown {
            source: error.into(),
        }
    }
}

impl From<qlty_slop_one::Error> for CommandError {
    fn from(error: qlty_slop_one::Error) -> Self {
        CommandError::Unknown {
            source: error.into(),
        }
    }
}

impl From<qlty_slop_one_trends::Error> for CommandError {
    fn from(error: qlty_slop_one_trends::Error) -> Self {
        CommandError::Unknown {
            source: error.into(),
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use anyhow::Context as _;

    fn category(error: impl Into<anyhow::Error>) -> &'static str {
        CommandError::from(error.into()).category()
    }

    #[test]
    fn not_in_a_repository() {
        let error = SetupError::NotInRepository(String::new());
        assert_eq!(category(error), "Not in a Git repository");
    }

    #[test]
    fn not_at_the_repository_root() {
        let error = SetupError::NotAtRepositoryRoot(String::new());
        assert_eq!(category(error), "Not at the repository root");
    }

    #[test]
    fn not_set_up() {
        let error = SetupError::NotSetUp(String::new());
        assert_eq!(category(error), "Not set up");
    }

    #[test]
    fn invalid_config_is_found_between_other_context() {
        let error = anyhow::anyhow!("line 1")
            .context(SetupError::InvalidConfig("src/secret.toml".to_string()))
            .context("while loading");

        assert_eq!(category(error), "Invalid config");
    }

    #[test]
    fn a_prompt_without_a_terminal() {
        let prompt = io::Error::new(io::ErrorKind::NotConnected, "not a terminal");
        assert_eq!(category(dialoguer::Error::from(prompt)), "No terminal");
    }

    #[test]
    fn a_missing_file() {
        let error = std::fs::read("/does/not/exist").context("reading");
        assert_eq!(category(error.unwrap_err()), "I/O error");
    }

    #[test]
    fn a_git_failure() {
        let error = git2::Repository::open("/does/not/exist").map(|_| ());
        assert_eq!(category(error.context("opening").unwrap_err()), "Git error");
    }

    #[test]
    fn a_refused_connection() {
        let error = ureq::get("http://127.0.0.1:1").call().map(|_| ());
        assert_eq!(
            category(error.context("fetching").unwrap_err()),
            "Network error"
        );
    }

    #[test]
    fn an_http_status() {
        let error = ureq::Error::Status(404, ureq::Response::new(404, "", "").unwrap());
        assert_eq!(category(error), "HTTP error");
    }

    #[test]
    fn anything_else_stays_unknown_and_never_sends_its_message() {
        assert_eq!(category(anyhow::anyhow!("src/secret.rs")), "Unknown error");
    }
}
