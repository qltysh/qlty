use crate::executor::InvocationResult;
use qlty_types::analysis::v1::{Issue, Location, Message};
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct FormattedFile {
    pub path: PathBuf,
    pub plugin_name: String,
}

#[derive(Clone, Debug)]
pub struct Results {
    pub messages: Vec<Message>,
    pub invocations: Vec<InvocationResult>,
    pub issues: Vec<Issue>,
    pub formatted: Vec<FormattedFile>,
    pub ai_token_rejected: bool,
}

#[derive(Hash, Eq, PartialEq, Debug, Clone)]
pub struct FixedResult {
    pub rule_key: String,
    pub location: Location,
}

impl Results {
    pub fn new(
        messages: Vec<Message>,
        invocations: Vec<InvocationResult>,
        issues: Vec<Issue>,
        formatted: Vec<FormattedFile>,
    ) -> Self {
        Self {
            messages,
            issues,
            formatted,
            invocations,
            ai_token_rejected: false,
        }
    }
}
