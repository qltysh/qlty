use std::sync::{Mutex, MutexGuard, PoisonError};

// Kept outside the command's result, because a command that ends in an error has already
// done work we want to count.
static USAGE: Mutex<Usage> = Mutex::new(Usage::new());

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitResult {
    Created { plugins: Vec<String> },
    AlreadySetUp,
}

/// What the running command did, for its telemetry event.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    pub init_result: Option<InitResult>,
    pub fixable_count: Option<usize>,
    pub fixed_count: Option<usize>,
    pub fixed_in_earlier_passes: usize,
}

impl Usage {
    const fn new() -> Self {
        Self {
            init_result: None,
            fixable_count: None,
            fixed_count: None,
            fixed_in_earlier_passes: 0,
        }
    }

    // A check runs again after someone accepts a fix or formatting at the prompt. Every
    // count is the last pass plus what `--fix` fixed before it, so they describe the same
    // issues.
    fn add_check_pass(&mut self, fixable: usize, fixed: Option<usize>) {
        let fixed_earlier = self.fixed_count.unwrap_or(0);

        self.fixed_in_earlier_passes = fixed_earlier;
        self.fixable_count = Some(fixed_earlier + fixable);
        self.fixed_count = fixed.map(|fixed| fixed_earlier + fixed);
    }
}

pub fn record_init(result: InitResult) {
    usage().init_result = Some(result);
}

/// `fixed` is `None` without `--fix`. Fixes applied while printing the results, at the prompt
/// or not, aren't counted, because some overwrite each other.
pub fn record_check_pass(fixable: usize, fixed: Option<usize>) {
    usage().add_check_pass(fixable, fixed);
}

pub fn current() -> Usage {
    usage().clone()
}

fn usage() -> MutexGuard<'static, Usage> {
    USAGE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn adds_up_fixes_across_passes() {
        let mut usage = Usage::default();

        usage.add_check_pass(3, Some(1));
        usage.add_check_pass(2, Some(2));

        assert_eq!(
            usage,
            Usage {
                fixable_count: Some(3),
                fixed_count: Some(3),
                fixed_in_earlier_passes: 1,
                ..Default::default()
            }
        );
    }

    #[test]
    fn counts_what_is_left_after_fixes_accepted_at_the_prompt() {
        let mut usage = Usage::default();

        usage.add_check_pass(5, None);
        usage.add_check_pass(1, None);

        assert_eq!((usage.fixable_count, usage.fixed_count), (Some(1), None));
    }
}
