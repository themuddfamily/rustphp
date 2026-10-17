//! Dumb mode (PyCharm's `DumbService`): while the symbol indexes are being
//! built, features that need complete indexes either wait — the action is
//! refused with a status-bar notice offering "Run when indexing finishes" —
//! or run with their results flagged as possibly incomplete.

use crate::actions::Action;

/// How an action behaves while indexing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DumbPolicy {
    /// Does not depend on the indexes (dumb-aware).
    Available,
    /// Runs on what is indexed so far; results are flagged as incomplete.
    Partial,
    /// Not available until indexing finishes; can be queued to run then.
    Wait,
}

/// The policy of `action` (actions not listed are dumb-aware).
pub fn policy(action: Action) -> DumbPolicy {
    use Action::*;
    match action {
        GoToClass | GoToSymbol => DumbPolicy::Partial,
        FindUsages | ShowUsages | GotoImplementation | TypeHierarchy | MethodHierarchy
        | CallHierarchy | Rename | RefactorThis | MoveRefactoring | MoveSymbol | RenameModule
        | SafeDelete | ChangeSignature | Inline | PullMembersUp | PushMembersDown
        | ExtractSuperclass => DumbPolicy::Wait,
        _ => DumbPolicy::Available,
    }
}

/// What to do with an action fired now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    Run,
    /// Run, telling the user the results may be incomplete.
    RunPartial,
    /// Refused; [`DumbMode::notice`] offers to queue it.
    Blocked,
}

/// The refused action offered for "Run when indexing finishes", and the
/// actions queued to run then.
#[derive(Debug, Default)]
pub struct DumbMode {
    notice: Option<Action>,
    queued: Vec<Action>,
}

impl DumbMode {
    /// Decides about `action` fired while the indexes are `dumb` (being built).
    pub fn gate(&mut self, action: Action, dumb: bool) -> Gate {
        if !dumb {
            return Gate::Run;
        }
        match policy(action) {
            DumbPolicy::Available => Gate::Run,
            DumbPolicy::Partial => Gate::RunPartial,
            DumbPolicy::Wait => {
                self.notice = Some(action);
                Gate::Blocked
            }
        }
    }

    /// The last refused action, while it can still be queued.
    pub fn notice(&self) -> Option<Action> {
        self.notice
    }

    pub fn dismiss(&mut self) {
        self.notice = None;
    }

    /// "Run when indexing finishes" for the refused action.
    pub fn queue_notice(&mut self) {
        if let Some(action) = self.notice.take() {
            if !self.queued.contains(&action) {
                self.queued.push(action);
            }
        }
    }

    pub fn queued(&self) -> &[Action] {
        &self.queued
    }

    /// Once indexing finished: the queued actions to run now, in order (and
    /// the notice is retired). Nothing while still `dumb`.
    pub fn take_ready(&mut self, dumb: bool) -> Vec<Action> {
        if dumb {
            return Vec::new();
        }
        self.notice = None;
        std::mem::take(&mut self.queued)
    }
}

/// The status-bar text for a refused action.
pub fn unavailable_text(action: Action) -> String {
    format!(
        "{} is not available while indexing is in progress",
        action.text().trim_end_matches('…')
    )
}

/// The status-bar text for an action run on incomplete indexes.
pub fn partial_text(action: Action) -> String {
    format!(
        "{}: indexing is in progress, results may be incomplete",
        action.text().trim_end_matches('…')
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_mode_runs_everything() {
        let mut dumb = DumbMode::default();
        for action in [Action::FindUsages, Action::GoToClass, Action::Rename, Action::Save] {
            assert_eq!(dumb.gate(action, false), Gate::Run);
        }
        assert_eq!(dumb.notice(), None);
    }

    #[test]
    fn index_dependent_actions_wait_or_run_partially_while_indexing() {
        let mut dumb = DumbMode::default();
        assert_eq!(dumb.gate(Action::Save, true), Gate::Run);
        assert_eq!(dumb.gate(Action::GoToClass, true), Gate::RunPartial);
        assert_eq!(dumb.gate(Action::GoToSymbol, true), Gate::RunPartial);
        for action in [
            Action::FindUsages,
            Action::GotoImplementation,
            Action::TypeHierarchy,
            Action::MethodHierarchy,
            Action::CallHierarchy,
            Action::Rename,
            Action::MoveRefactoring,
            Action::SafeDelete,
            Action::ChangeSignature,
        ] {
            assert_eq!(dumb.gate(action, true), Gate::Blocked, "{action:?}");
            assert_eq!(dumb.notice(), Some(action));
        }
        assert_eq!(
            unavailable_text(Action::FindUsages),
            "Find Usages is not available while indexing is in progress"
        );
        assert_eq!(
            partial_text(Action::GoToClass),
            "Go to Class: indexing is in progress, results may be incomplete"
        );
    }

    #[test]
    fn queued_actions_run_once_indexing_finishes() {
        let mut dumb = DumbMode::default();
        assert_eq!(dumb.gate(Action::FindUsages, true), Gate::Blocked);
        dumb.queue_notice();
        assert_eq!(dumb.notice(), None);
        assert_eq!(dumb.gate(Action::TypeHierarchy, true), Gate::Blocked);
        dumb.queue_notice();
        // Queued once, however often it is asked for.
        assert_eq!(dumb.gate(Action::FindUsages, true), Gate::Blocked);
        dumb.queue_notice();
        assert_eq!(dumb.queued(), [Action::FindUsages, Action::TypeHierarchy]);
        // Still indexing: nothing runs yet.
        assert!(dumb.take_ready(true).is_empty());
        // A refused action that was not queued is dropped with its notice.
        assert_eq!(dumb.gate(Action::Rename, true), Gate::Blocked);
        assert_eq!(
            dumb.take_ready(false),
            [Action::FindUsages, Action::TypeHierarchy]
        );
        assert_eq!(dumb.notice(), None);
        assert!(dumb.queued().is_empty());
        // Replayed in smart mode, they run.
        assert_eq!(dumb.gate(Action::FindUsages, false), Gate::Run);
    }

    #[test]
    fn dismissed_notice_queues_nothing() {
        let mut dumb = DumbMode::default();
        dumb.gate(Action::GotoImplementation, true);
        dumb.dismiss();
        dumb.queue_notice();
        assert!(dumb.queued().is_empty());
    }
}
