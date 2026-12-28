use super::{InvocationResult, PlanResult};
use crate::planner::{plan::tool_label, InvocationPlan, Plan};
use qlty_config::config::OutputDestination;
use qlty_types::analysis::v1::ExitResult;
use std::collections::BTreeMap;
use std::fmt;

/// What one plugin did in a run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginResult {
    pub name: String,
    pub runs: usize,
    pub errored: usize,
    /// Counted before ignore rules, and includes issues read from the cache.
    pub issues: usize,
    /// Its tool, runtime, prepare script or fetched files couldn't be set up, so it didn't run.
    pub setup_failed: bool,
    /// One for each file and driver, so a plugin that lints and formats counts a file twice.
    pub cache_hits: usize,
}

/// Marks an error from setting up a plugin's tool, so it isn't counted as a run.
#[derive(Debug)]
pub(super) struct SetupFailed;

impl fmt::Display for SetupFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "The plugin's tool couldn't be set up")
    }
}

/// One entry for each plugin that applied to the run. Filled in as the run goes, because a
/// run that ends in an error has no `Results`.
#[derive(Debug, Default)]
pub(super) struct PluginResults(BTreeMap<String, PluginResult>);

impl PluginResults {
    pub fn new(plan: &Plan) -> Self {
        let mut results = Self::default();

        for invocation in &plan.invocations {
            results.entry(&invocation.plugin_name);
        }

        for hit in &plan.hits {
            let result = results.entry(&hit.plugin_name);
            result.cache_hits += 1;
            result.issues += hit.issues.len();
        }

        results
    }

    /// `label` names a tool as `Plan::tools` does. A runtime that can't be installed fails
    /// every plugin that needs it.
    pub fn add_failed_install(&mut self, label: &str, invocations: &[InvocationPlan]) {
        for invocation in invocations {
            let runtime = invocation.tool.runtime();
            let needs_tool = tool_label(invocation.tool.as_ref()) == label
                || runtime.is_some_and(|runtime| tool_label(runtime.as_ref()) == label);

            if needs_tool {
                self.add_failed_setup(&invocation.plugin_name);
            }
        }
    }

    pub fn add_failed_setup(&mut self, plugin_name: &str) {
        self.entry(plugin_name).setup_failed = true;
    }

    pub fn add_runs(&mut self, plan_results: &[PlanResult]) {
        for plan_result in plan_results {
            let result = self.entry(&plan_result.plan.plugin_name);

            match &plan_result.result {
                Ok(invocation) => {
                    result.runs += 1;
                    result.errored += usize::from(errored(invocation));
                    result.issues += final_issues_count(invocation);
                }
                Err(error) if error.is::<SetupFailed>() => result.setup_failed = true,
                Err(_) => {
                    result.runs += 1;
                    result.errored += 1;
                }
            }
        }
    }

    pub fn to_vec(&self) -> Vec<PluginResult> {
        self.0.values().cloned().collect()
    }

    fn entry(&mut self, name: &str) -> &mut PluginResult {
        self.0
            .entry(name.to_string())
            .or_insert_with(|| PluginResult {
                name: name.to_string(),
                ..Default::default()
            })
    }
}

// `Invocation::issues_count` is set before filters and the limit for each file, but the cache
// stores what is left after them.
fn final_issues_count(invocation: &InvocationResult) -> usize {
    invocation
        .file_results
        .iter()
        .flatten()
        .map(|file| file.issues.len())
        .sum()
}

// The exit results that Qlty Cloud counts as failures. `InvocationResult::status` differs: it
// also counts output that can't be parsed. A pass/fail plugin exits with an error to report an
// issue, so its exit result says nothing about whether it works.
fn errored(invocation: &InvocationResult) -> bool {
    let is_pass_fail = invocation.plan.driver.output == OutputDestination::PassFail;

    !is_pass_fail
        && matches!(
            ExitResult::try_from(invocation.invocation.exit_result),
            Ok(ExitResult::KnownError | ExitResult::UnknownError | ExitResult::OutputMissingError)
        )
}
