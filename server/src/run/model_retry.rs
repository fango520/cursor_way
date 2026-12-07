//! Defines retry policy for one logical model call.

use std::time::Duration;

use super::ModelCycleFailure;

pub(super) const MAX_MODEL_RETRIES: u32 = 1;
pub(super) const MODEL_RETRY_DELAY: Duration = Duration::from_secs(5);

pub(super) fn should_retry(failure: &ModelCycleFailure, retries: u32) -> bool {
    failure.retryable && !failure.has_partial_output() && retries < MAX_MODEL_RETRIES
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::{ModelCycleFailure, RunFailure};

    fn failure(retryable: bool) -> ModelCycleFailure {
        ModelCycleFailure {
            failure: RunFailure::Provider("failed".into()),
            partial_text: String::new(),
            partial_reasoning: String::new(),
            started_tool: false,
            usage: None,
            retryable,
        }
    }

    #[test]
    fn permits_one_retry_before_output() {
        let retryable = failure(true);
        assert!(should_retry(&retryable, 0));
        assert!(!should_retry(&retryable, 1));
        assert!(!should_retry(
            &ModelCycleFailure {
                started_tool: true,
                ..retryable
            },
            0
        ));
    }

    #[test]
    fn terminal_failures_never_retry() {
        assert!(!should_retry(&failure(false), 0));
    }
}
