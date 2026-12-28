/// The coding agent that ran the command. Telemetry sends only these names, never the
/// value of an environment variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodingAgent {
    Amp,
    ClaudeCode,
    Codex,
    Copilot,
    Cursor,
    GeminiCli,
    Goose,
    OpenCode,
    Other,
}

const AGENT_VARIABLES: [(&str, CodingAgent); 11] = [
    ("AMP_CURRENT_THREAD_ID", CodingAgent::Amp),
    ("CURSOR_AGENT", CodingAgent::Cursor),
    ("CODEX_SANDBOX", CodingAgent::Codex),
    ("CODEX_CI", CodingAgent::Codex),
    ("CODEX_THREAD_ID", CodingAgent::Codex),
    ("GEMINI_CLI", CodingAgent::GeminiCli),
    ("COPILOT_AGENT", CodingAgent::Copilot),
    ("COPILOT_CLI", CodingAgent::Copilot),
    ("COPILOT_AGENT_SESSION_ID", CodingAgent::Copilot),
    ("OPENCODE", CodingAgent::OpenCode),
    ("CLAUDECODE", CodingAgent::ClaudeCode),
];

impl CodingAgent {
    pub fn detect() -> Option<Self> {
        Self::detect_with(|name| std::env::var(name).ok())
    }

    pub fn name(self) -> &'static str {
        match self {
            CodingAgent::Amp => "amp",
            CodingAgent::ClaudeCode => "claude-code",
            CodingAgent::Codex => "codex",
            CodingAgent::Copilot => "copilot",
            CodingAgent::Cursor => "cursor",
            CodingAgent::GeminiCli => "gemini-cli",
            CodingAgent::Goose => "goose",
            CodingAgent::OpenCode => "opencode",
            CodingAgent::Other => "other",
        }
    }

    // An agent that starts another passes its variables on, and some agents also set Claude
    // Code's variable, so Claude Code counts only when nothing names another agent.
    fn detect_with(variable: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let set = |name: &str| variable(name).filter(|value| is_on(value));
        let ai_agent = set("AI_AGENT");
        let named = [ai_agent.clone(), set("AGENT")]
            .into_iter()
            .flatten()
            .filter_map(|value| Self::from_value(&value));
        let from_variables = AGENT_VARIABLES
            .iter()
            .filter(|(name, _)| set(name).is_some())
            .map(|(_, agent)| *agent);
        let found: Vec<_> = named.chain(from_variables).collect();

        // Only AI_AGENT: other software uses AGENT for unrelated things.
        let unknown_name = ai_agent
            .as_deref()
            .is_some_and(|value| !is_bare_flag(value) && Self::from_value(value).is_none());

        found
            .iter()
            .copied()
            .find(|agent| *agent != CodingAgent::ClaudeCode)
            .or(unknown_name.then_some(CodingAgent::Other))
            .or(found.first().copied())
            .or(ai_agent.map(|_| CodingAgent::Other))
    }

    // Values can carry a version, such as Claude Code's "claude-code_2-1-355_agent".
    fn from_value(value: &str) -> Option<Self> {
        let value = value.trim().to_lowercase().replace('_', "-");
        let names = |prefix: &str| {
            value
                .strip_prefix(prefix)
                .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric()))
        };

        [
            ("amp", CodingAgent::Amp),
            ("claude", CodingAgent::ClaudeCode),
            ("codex", CodingAgent::Codex),
            ("copilot", CodingAgent::Copilot),
            ("github-copilot", CodingAgent::Copilot),
            ("cursor", CodingAgent::Cursor),
            ("gemini", CodingAgent::GeminiCli),
            ("goose", CodingAgent::Goose),
            ("opencode", CodingAgent::OpenCode),
        ]
        .into_iter()
        .find(|(prefix, _)| names(prefix))
        .map(|(_, agent)| agent)
    }
}

fn is_bare_flag(value: &str) -> bool {
    matches!(value.trim().to_lowercase().as_str(), "1" | "true")
}

fn is_on(value: &str) -> bool {
    !matches!(value.trim().to_lowercase().as_str(), "" | "0" | "false")
}

#[cfg(test)]
mod test {
    use super::*;

    fn detect(variables: &[(&str, &str)]) -> Option<CodingAgent> {
        CodingAgent::detect_with(|name| {
            variables
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        })
    }

    #[test]
    fn no_agent() {
        assert_eq!(detect(&[]), None);
    }

    #[test]
    fn claude_code_with_a_version_in_ai_agent() {
        assert_eq!(
            detect(&[("AI_AGENT", "claude-code_2-1-355_agent")]),
            Some(CodingAgent::ClaudeCode)
        );
    }

    #[test]
    fn claude_code_from_its_own_variable() {
        assert_eq!(
            detect(&[("CLAUDECODE", "1")]),
            Some(CodingAgent::ClaudeCode)
        );
    }

    #[test]
    fn agent_that_also_sets_claude_codes_variable() {
        assert_eq!(
            detect(&[("AGENT", "amp"), ("CLAUDECODE", "1")]),
            Some(CodingAgent::Amp)
        );
    }

    #[test]
    fn agent_started_by_claude_code() {
        assert_eq!(
            detect(&[
                ("AI_AGENT", "claude-code_2-1-355_agent"),
                ("CLAUDECODE", "1"),
                ("CODEX_SANDBOX", "seatbelt"),
            ]),
            Some(CodingAgent::Codex)
        );
    }

    #[test]
    fn unknown_ai_agent_is_other() {
        assert_eq!(
            detect(&[("AI_AGENT", "secret-internal-bot")]),
            Some(CodingAgent::Other)
        );
    }

    #[test]
    fn unknown_agent_that_also_sets_claude_codes_variable_is_other() {
        assert_eq!(
            detect(&[("AI_AGENT", "new-agent"), ("CLAUDECODE", "1")]),
            Some(CodingAgent::Other)
        );
    }

    #[test]
    fn unnamed_ai_agent_with_claude_codes_variable() {
        assert_eq!(
            detect(&[("AI_AGENT", "1"), ("CLAUDECODE", "1")]),
            Some(CodingAgent::ClaudeCode)
        );
    }

    #[test]
    fn name_that_only_starts_like_a_known_agent_is_other() {
        assert_eq!(detect(&[("AI_AGENT", "ampere")]), Some(CodingAgent::Other));
    }

    #[test]
    fn unnamed_ai_agent_falls_back_to_the_agents_own_variable() {
        assert_eq!(
            detect(&[("AI_AGENT", "1"), ("CURSOR_AGENT", "1")]),
            Some(CodingAgent::Cursor)
        );
    }

    #[test]
    fn unknown_agent_variable_is_ignored() {
        assert_eq!(detect(&[("AGENT", "jenkins-node-4")]), None);
    }

    #[test]
    fn variable_turned_off_is_ignored() {
        assert_eq!(detect(&[("CLAUDECODE", "0")]), None);
    }
}
