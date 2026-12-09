use crate::planner::Plan;
use crate::source_reader::SourceReader;
use crate::ui::ProgressBar as _;
use crate::{executor::staging_area::StagingArea, Progress};
use anyhow::Result;
use itertools::Itertools;
use lazy_static::lazy_static;
use qlty_cloud::Client;
use qlty_config::issue_transformer::IssueTransformer;
use qlty_types::analysis::v1::{Issue, Suggestion};
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tracing::{debug, info, warn};
use ureq::json;

const MAX_FIXES: usize = 500;
const MAX_FIXES_PER_FILE: usize = 30;
const MAX_CONCURRENT_FIXES: usize = 10;
const MAX_BATCH_SIZE: usize = 15;

lazy_static! {
    static ref API_THREAD_POOL: ThreadPool = ThreadPoolBuilder::new()
        .num_threads(MAX_CONCURRENT_FIXES)
        .build()
        .unwrap();
}

#[derive(Clone, Debug)]
pub struct Fixer {
    progress: Progress,
    staging_area: StagingArea,
    r#unsafe: bool,
    attempts_per_file: Arc<Mutex<HashMap<String, AtomicUsize>>>,
    total_attempts: Arc<AtomicUsize>,
    auth_token: String,
    token_rejected: Arc<AtomicBool>,
}

impl IssueTransformer for Fixer {
    fn transform_batch(&self, issues: Vec<Issue>) -> Vec<Issue> {
        issues
            .iter()
            .cloned()
            .into_group_map_by(|issue| issue.path())
            .iter()
            .map(|(path, issues)| {
                if let Some(path) = path {
                    issues
                        .chunks(MAX_BATCH_SIZE)
                        .flat_map(|chunk| self.fix_issue(path, chunk))
                        .collect_vec()
                } else {
                    issues.clone()
                }
            })
            .collect_vec()
            .concat()
    }

    fn clone_box(&self) -> Box<dyn IssueTransformer> {
        Box::new(self.clone())
    }
}

impl Fixer {
    pub fn new(plan: &Plan, progress: Progress) -> Self {
        // If auth_token is missing, use empty string as a fallback
        let auth_token = plan.auth_token.clone().unwrap_or_default();

        Self {
            progress,
            staging_area: plan.staging_area.clone(),
            r#unsafe: plan.allow_unsafe,
            attempts_per_file: Arc::new(Mutex::new(HashMap::new())),
            total_attempts: Arc::new(AtomicUsize::new(0)),
            auth_token,
            token_rejected: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn token_rejected(&self) -> bool {
        self.token_rejected.load(Ordering::Relaxed)
    }

    fn reached_max_fixes(&self, path: &String, issues: &[Issue]) -> bool {
        if self.total_attempts.load(Ordering::Relaxed) + issues.len() >= MAX_FIXES {
            debug!(
                "Skipping all issue due to max attempts of {} reached",
                MAX_FIXES
            );
            return true;
        }

        let mut attempts_per_file = self.attempts_per_file.lock().unwrap();
        let file_attempts = attempts_per_file
            .entry(path.clone())
            .or_insert(AtomicUsize::new(0));
        if file_attempts.load(Ordering::Relaxed) >= MAX_FIXES_PER_FILE {
            warn!(
                "Skipping more issues in file with too many attempts: {}",
                path
            );
            return true;
        }

        false
    }

    fn update_max_fixes(&self, path: &String, issues: &[Issue]) {
        self.total_attempts
            .fetch_add(issues.len(), Ordering::Relaxed);
        self.attempts_per_file
            .lock()
            .unwrap()
            .get(path)
            .map(|a| a.fetch_add(issues.len(), Ordering::Relaxed));
    }

    fn fix_issue(&self, path: &String, issues: &[Issue]) -> Vec<Issue> {
        self.fix_issue_with(path, issues, |path, issues| self.try_fix(path, issues))
    }

    fn fix_issue_with(
        &self,
        path: &String,
        issues: &[Issue],
        try_fix: impl Fn(&String, &[Issue]) -> Result<Vec<Issue>>,
    ) -> Vec<Issue> {
        if self.token_rejected() || self.reached_max_fixes(path, issues) {
            return issues.to_vec();
        }

        let tasks = issues
            .iter()
            .map(|issue| {
                let task = self.progress.task("Generating AI Fix:", "");

                let trimmed_message = if issue.message.chars().count() > 80 {
                    let trimmed: String = issue.message.chars().take(80).collect();
                    format!("{}...", trimmed)
                } else {
                    issue.message.clone()
                };
                task.set_dim_message(&trimmed_message);
                task
            })
            .collect_vec();

        let issues = match try_fix(path, issues) {
            Ok(issues) => {
                self.update_max_fixes(path, &issues);
                for issue in issues.iter() {
                    if issue.suggestions.is_empty() {
                        debug!(
                            "No AI fix generated for issue: {}:{}",
                            &issue.tool, &issue.rule_key
                        );
                    } else {
                        info!("Generated AI autofix for issue: {:?}", &issue.suggestions);
                    }
                }
                issues
            }
            Err(error) => {
                if matches!(
                    error.downcast_ref::<ureq::Error>(),
                    Some(ureq::Error::Status(401, _))
                ) {
                    self.token_rejected.store(true, Ordering::Relaxed);
                }
                warn!("Failed to generate AI autofix: {:?}", error);
                issues.to_vec()
            }
        };

        self.progress.increment(issues.len() as u64);
        tasks.iter().for_each(|task| task.clear());
        issues
    }

    fn try_fix(&self, path: &String, issues: &[Issue]) -> Result<Vec<Issue>> {
        let client = Client::new(None, Some(self.auth_token.clone()));
        let content = self.staging_area.read(path.clone().into())?;
        let request = client.post("/fixes/batch")?;
        let response = API_THREAD_POOL.scope(|_| {
            request.send_json(json!({
                "issues": issues,
                "files": [{ "path": path, "content": content }],
                "options": {
                    "unsafe": self.r#unsafe
                },
            }))
        })?;
        debug!(
            "Response [/fixes/batch] (N={}): {:?}",
            issues.len(),
            &response
        );

        let suggestion_groups: Vec<Vec<Suggestion>> = response.into_json()?;
        debug!("Suggestions: {:?}", suggestion_groups);

        let issues = issues
            .iter()
            .zip(suggestion_groups)
            .map(|(issue, suggestions)| {
                let mut issue = issue.clone();
                issue.suggestions = suggestions;
                issue
            })
            .collect_vec();

        Ok(issues)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::staging_area::Mode;
    use anyhow::Error;
    use std::cell::Cell;
    use std::path::PathBuf;

    fn fixer() -> Fixer {
        Fixer {
            progress: Progress::new(false, 0),
            staging_area: StagingArea::new(PathBuf::new(), PathBuf::new(), Mode::Source),
            r#unsafe: false,
            attempts_per_file: Arc::new(Mutex::new(HashMap::new())),
            total_attempts: Arc::new(AtomicUsize::new(0)),
            auth_token: "qltyp_saved".to_string(),
            token_rejected: Arc::new(AtomicBool::new(false)),
        }
    }

    fn status(code: u16) -> Error {
        ureq::Error::Status(code, ureq::Response::new(code, "", "").unwrap()).into()
    }

    #[test]
    fn stops_sending_batches_after_token_is_rejected() {
        let fixer = fixer();
        let batches = Cell::new(0);
        let send = |_: &String, _: &[Issue]| {
            batches.set(batches.get() + 1);
            Err(status(401))
        };
        fixer.fix_issue_with(&"a.rs".to_string(), &[Issue::default()], send);
        fixer.fix_issue_with(&"a.rs".to_string(), &[Issue::default()], send);
        assert_eq!(batches.get(), 1);
    }

    #[test]
    fn keeps_sending_batches_after_server_error() {
        let fixer = fixer();
        let batches = Cell::new(0);
        let send = |_: &String, _: &[Issue]| {
            batches.set(batches.get() + 1);
            Err(status(500))
        };
        fixer.fix_issue_with(&"a.rs".to_string(), &[Issue::default()], send);
        fixer.fix_issue_with(&"a.rs".to_string(), &[Issue::default()], send);
        assert_eq!(batches.get(), 2);
    }

    #[test]
    fn rejected_token_is_shared_with_clones() {
        let fixer = fixer();
        fixer
            .clone()
            .fix_issue_with(&"a.rs".to_string(), &[Issue::default()], |_, _| {
                Err(status(401))
            });
        assert!(fixer.token_rejected());
    }
}
