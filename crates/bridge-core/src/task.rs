//! Pure task transition rules. I/O and native side effects remain outside the state machine.
use bridge_protocol::TaskState;

pub fn permits(from: TaskState, to: TaskState) -> bool {
    use TaskState::*;
    matches!(
        (from, to),
        (Queued, Dispatching | Cancelled | TimedOut | Failed)
            | (Dispatching, Running | Reconciling | OutcomeUnknown)
            | (
                Running,
                WaitingForApproval
                    | Succeeded
                    | Failed
                    | Cancelled
                    | TimedOut
                    | Reconciling
                    | OutcomeUnknown
            )
            | (
                WaitingForApproval,
                Running | Succeeded | Failed | Cancelled | TimedOut | Reconciling | OutcomeUnknown
            )
            | (
                Reconciling,
                OutcomeUnknown | Succeeded | Failed | Cancelled | TimedOut
            )
            | (OutcomeUnknown, Reconciling)
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_and_uncertain_tasks_cannot_be_redispatched() {
        for state in [
            TaskState::Succeeded,
            TaskState::Failed,
            TaskState::Cancelled,
            TaskState::TimedOut,
            TaskState::OutcomeUnknown,
            TaskState::Reconciling,
        ] {
            assert!(!permits(state, TaskState::Queued));
            assert!(!permits(state, TaskState::Dispatching));
        }
        assert!(!permits(TaskState::Dispatching, TaskState::Succeeded));
        assert!(permits(TaskState::Dispatching, TaskState::Reconciling));
    }
}
