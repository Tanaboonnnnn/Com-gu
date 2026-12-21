//! App durable-run projection, separate from Gemini project jobs and live PTYs.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    Waiting,
    Suspended,
    NeedsReconciliation,
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationEvidence {
    ReadOnlyUnknown,
    ReceiptUnknown,
    MutationUnknown,
    Committed,
    AlreadyApplied,
    SafeToRetry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Checkpoint,
    Wait,
    Suspend,
    Complete,
    Cancel,
    Renew,
    Operation(OperationEvidence),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    Terminal,
    WrongOwner,
    NeedsReconciliation,
}

/// Interpret already-authorized store events; never dispatch or retry effects.
pub fn transition(state: State, owner_matches: bool, event: Event) -> Result<State, Rejection> {
    if matches!(state, State::Completed | State::Cancelled) {
        return Err(Rejection::Terminal);
    }
    if !owner_matches {
        return Err(Rejection::WrongOwner);
    }
    if state == State::NeedsReconciliation && !matches!(event, Event::Cancel | Event::Operation(_))
    {
        return Err(Rejection::NeedsReconciliation);
    }

    Ok(match event {
        Event::Checkpoint | Event::Renew => State::Running,
        Event::Wait => State::Waiting,
        Event::Suspend => State::Suspended,
        Event::Complete => State::Completed,
        Event::Cancel => State::Cancelled,
        Event::Operation(evidence) => match evidence {
            OperationEvidence::MutationUnknown => State::NeedsReconciliation,
            OperationEvidence::Committed | OperationEvidence::AlreadyApplied => State::Waiting,
            OperationEvidence::SafeToRetry => State::Suspended,
            OperationEvidence::ReadOnlyUnknown | OperationEvidence::ReceiptUnknown => state,
        },
    })
}

/// Project lease expiry during recovery without scheduling any effect.
pub fn expired_state(state: State, expires_at: u64, now: u64) -> State {
    let can_suspend = matches!(state, State::Running | State::Waiting | State::Suspended);
    if can_suspend && now >= expires_at {
        State::Suspended
    } else {
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_mutation_requires_evidence_and_is_not_cleared_on_expiry() {
        let state = transition(
            State::Running,
            true,
            Event::Operation(OperationEvidence::MutationUnknown),
        );
        assert_eq!(state, Ok(State::NeedsReconciliation));
        let state = expired_state(state.unwrap(), 10, 10);
        assert_eq!(state, State::NeedsReconciliation);
        assert_eq!(
            transition(state, true, Event::Renew),
            Err(Rejection::NeedsReconciliation)
        );
        assert_eq!(
            transition(
                state,
                true,
                Event::Operation(OperationEvidence::AlreadyApplied)
            ),
            Ok(State::Waiting)
        );
    }

    #[test]
    fn only_owner_advances_and_terminal_states_absorb_events() {
        assert_eq!(
            transition(State::Running, false, Event::Cancel),
            Err(Rejection::WrongOwner)
        );
        assert_eq!(
            transition(State::Completed, true, Event::Renew),
            Err(Rejection::Terminal)
        );
        assert_eq!(
            transition(State::Cancelled, true, Event::Checkpoint),
            Err(Rejection::Terminal)
        );
        assert_eq!(expired_state(State::Completed, 42, 43), State::Completed);
    }

    #[test]
    fn waiting_lease_expires_at_the_boundary() {
        assert_eq!(expired_state(State::Waiting, 20, 19), State::Waiting);
        assert_eq!(expired_state(State::Waiting, 20, 20), State::Suspended);
    }

    #[test]
    fn reconciliation_can_cancel_and_safe_retry_evidence_never_starts_a_run() {
        assert_eq!(
            transition(State::NeedsReconciliation, true, Event::Cancel),
            Ok(State::Cancelled)
        );
        assert_eq!(
            transition(
                State::NeedsReconciliation,
                true,
                Event::Operation(OperationEvidence::SafeToRetry)
            ),
            Ok(State::Suspended)
        );
        assert_eq!(
            transition(
                State::Waiting,
                true,
                Event::Operation(OperationEvidence::ReadOnlyUnknown)
            ),
            Ok(State::Waiting)
        );
    }
    #[test]
    fn unknown_observations_and_other_owners_do_not_clear_reconciliation() {
        let state = State::NeedsReconciliation;
        assert_eq!(
            transition(
                state,
                false,
                Event::Operation(OperationEvidence::AlreadyApplied)
            ),
            Err(Rejection::WrongOwner)
        );
        for evidence in [
            OperationEvidence::ReadOnlyUnknown,
            OperationEvidence::ReceiptUnknown,
        ] {
            assert_eq!(
                transition(state, true, Event::Operation(evidence)),
                Ok(state)
            );
        }
    }
}
