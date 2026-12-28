use thiserror::Error;

/// A command could not start because of how the repository is set up. The message is what the
/// user sees. The variant lets telemetry name the cause without sending the message.
#[derive(Debug, Error)]
pub enum SetupError {
    #[error("{0}")]
    NotInRepository(String),

    #[error("{0}")]
    NotAtRepositoryRoot(String),

    #[error("{0}")]
    NotSetUp(String),

    #[error("{0}")]
    InvalidConfig(String),
}
