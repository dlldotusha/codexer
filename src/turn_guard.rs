use std::collections::{HashMap, HashSet};

const MAX_ENTRIES: usize = 4096;
const MAX_ID_BYTES: usize = 1024;

// All events must be delivered in wire order by a single owner. IDs are opaque.
#[derive(Default)]
pub(crate) struct TurnGuard {
    pending: HashMap<String, String>, // request ID -> thread ID
    active: HashSet<(String, String)>,
    completed: HashSet<(String, String)>,
    compactions: HashSet<String>,
    uncertain: bool,
}

impl TurnGuard {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    // After ambiguity, discard tracked data and remain non-idle permanently.
    // Recovery requires a new guard for a fresh server connection whose complete
    // state is known and for which no events from the old connection can arrive.
    fn poison(&mut self) {
        self.uncertain = true;
        self.pending.clear();
        self.active.clear();
        self.completed.clear();
        self.compactions.clear();
    }

    fn accepts(&mut self, ids: &[&str]) -> bool {
        if self.uncertain {
            return false;
        }
        if ids.iter().any(|id| id.len() > MAX_ID_BYTES) {
            self.poison();
            return false;
        }
        true
    }

    fn reserve_entry(&mut self) -> bool {
        if self.pending.len() + self.active.len() + self.completed.len() + self.compactions.len()
            >= MAX_ENTRIES
        {
            self.poison();
            return false;
        }
        true
    }

    fn prune_completed(&mut self, thread: &str) {
        if !self.pending.values().any(|value| value == thread) {
            self.completed.retain(|(owner, _)| owner != thread);
        }
    }

    // Call before writing turn/start to the server, including failed writes.
    pub(crate) fn start_sent(&mut self, request: &str, thread: &str) {
        if !self.accepts(&[request, thread]) {
            return;
        }
        if self.pending.contains_key(request) {
            self.poison();
        } else if self.reserve_entry() {
            self.pending.insert(request.to_owned(), thread.to_owned());
        }
    }

    // A successful response must contain the actual thread and turn IDs.
    pub(crate) fn start_ok(&mut self, request: &str, thread: &str, turn: &str) {
        if !self.accepts(&[request, thread, turn]) {
            return;
        }
        match self.pending.remove(request) {
            Some(expected) if expected == thread => {
                let key = (thread.to_owned(), turn.to_owned());
                if !self.completed.contains(&key)
                    && !self.active.contains(&key)
                    && self.reserve_entry()
                {
                    self.active.insert(key);
                }
                self.prune_completed(thread);
            }
            _ => self.poison(),
        }
    }

    pub(crate) fn start_error(&mut self, request: &str) {
        if !self.accepts(&[request]) {
            return;
        }
        match self.pending.remove(request) {
            Some(thread) => self.prune_completed(&thread),
            None => self.poison(),
        }
    }

    pub(crate) fn started(&mut self, thread: &str, turn: &str) {
        if !self.accepts(&[thread, turn]) {
            return;
        }
        let key = (thread.to_owned(), turn.to_owned());
        self.compactions.remove(thread);
        if self.completed.contains(&key) {
            // A late or duplicated started event must not resurrect a completed turn.
            return;
        }
        if !self.active.contains(&key) {
            // Child agents and native compaction may start without a client
            // turn/start request. Track their notifications as active work too.
            if self.reserve_entry() {
                self.active.insert(key);
            }
        }
    }

    pub(crate) fn compact_sent(&mut self, thread: &str) {
        if !self.accepts(&[thread]) {
            return;
        }
        if self.compactions.contains(thread) {
            self.poison();
        } else if self.reserve_entry() {
            self.compactions.insert(thread.to_owned());
        }
    }

    pub(crate) fn compact_error(&mut self, thread: &str) {
        if !self.accepts(&[thread]) {
            return;
        }
        self.compactions.remove(thread);
    }

    pub(crate) fn completed(&mut self, thread: &str, turn: &str) {
        if !self.accepts(&[thread, turn]) {
            return;
        }
        let key = (thread.to_owned(), turn.to_owned());
        if !self.active.remove(&key) && !self.completed.contains(&key) {
            self.poison();
            return;
        }
        if self.pending.values().any(|value| value == thread)
            && !self.completed.contains(&key)
            && self.reserve_entry()
        {
            self.completed.insert(key);
        }
    }

    // Also use on malformed or missing events, timeout, or an ambiguous write.
    pub(crate) fn disconnected(&mut self) {
        self.poison();
    }

    pub(crate) fn is_idle(&self) -> bool {
        !self.uncertain
            && self.pending.is_empty()
            && self.active.is_empty()
            && self.compactions.is_empty()
    }

    pub(crate) fn is_uncertain(&self) -> bool {
        self.uncertain
    }
}

#[cfg(test)]
mod tests {
    use super::TurnGuard;

    #[test]
    fn steer_response_after_completion_does_not_restore_active_turn() {
        let mut guard = TurnGuard::new();
        guard.start_sent("first", "thread");
        guard.start_ok("first", "thread", "turn");
        guard.started("thread", "turn");
        guard.start_sent("steer", "thread");
        guard.completed("thread", "turn");
        assert!(!guard.is_idle());
        guard.start_ok("steer", "thread", "turn");
        assert!(guard.is_idle());
    }

    #[test]
    fn start_response_then_events() {
        let mut g = TurnGuard::new();
        g.start_sent("1", "a");
        assert!(!g.is_idle());
        g.start_ok("1", "a", "x");
        g.started("a", "x");
        assert!(!g.is_idle());
        g.completed("a", "x");
        assert!(g.is_idle());
    }

    #[test]
    fn completed_before_response_does_not_resurrect() {
        let mut g = TurnGuard::new();
        g.start_sent("1", "a");
        g.started("a", "x");
        g.completed("a", "x");
        assert!(!g.is_idle());
        g.start_ok("1", "a", "x");
        assert!(g.is_idle());
        g.started("a", "x");
        assert!(!g.is_idle());
    }

    #[test]
    fn completion_without_started_before_response() {
        let mut g = TurnGuard::new();
        g.start_sent("1", "a");
        g.completed("a", "x");
        g.start_ok("1", "a", "x");
        assert!(!g.is_idle());
    }

    #[test]
    fn multiple_threads_and_pending_starts() {
        let mut g = TurnGuard::new();
        g.start_sent("1", "a");
        g.start_sent("2", "a");
        g.start_sent("3", "b");
        g.started("a", "x");
        g.start_ok("1", "a", "x");
        g.start_error("2");
        g.start_ok("3", "b", "y");
        g.completed("a", "x");
        assert!(!g.is_idle());
        g.completed("b", "y");
        assert!(g.is_idle());
    }

    #[test]
    fn ambiguity_never_becomes_idle() {
        let mut g = TurnGuard::new();
        g.start_sent("1", "a");
        g.start_sent("1", "b");
        g.start_error("1");
        assert!(!g.is_idle());
        let mut g = TurnGuard::new();
        g.start_sent("1", "a");
        g.start_ok("1", "b", "x");
        assert!(!g.is_idle());
        let mut g = TurnGuard::new();
        g.disconnected();
        assert!(!g.is_idle());
        let mut g = TurnGuard::new();
        g.completed("a", "x");
        assert!(!g.is_idle());
    }
    #[test]
    fn overflow_and_late_events_cannot_recover() {
        let mut g = TurnGuard::new();
        for i in 0..super::MAX_ENTRIES {
            g.start_sent(&i.to_string(), "a");
        }
        g.start_sent("overflow", "a");
        assert!(!g.is_idle());
        assert!(g.pending.is_empty() && g.active.is_empty() && g.completed.is_empty());
        for i in 0..super::MAX_ENTRIES {
            g.start_error(&i.to_string());
            g.started("a", &i.to_string());
            g.completed("a", &i.to_string());
        }
        assert!(!g.is_idle());
        assert!(g.pending.is_empty() && g.active.is_empty() && g.completed.is_empty());
    }

    #[test]
    fn sequential_turns_do_not_accumulate_history() {
        let mut g = TurnGuard::new();
        for i in 0..super::MAX_ENTRIES * 2 {
            let id = i.to_string();
            g.start_sent(&id, "a");
            g.start_ok(&id, "a", &id);
            g.started("a", &id);
            g.completed("a", &id);
            assert!(g.is_idle());
            assert!(g.completed.is_empty());
        }
        g.completed("a", "0");
        assert!(!g.is_idle());
    }

    #[test]
    fn parallel_starts_keep_history_until_last_response() {
        let mut g = TurnGuard::new();
        g.start_sent("1", "a");
        g.start_sent("2", "a");
        g.started("a", "x");
        g.completed("a", "x");
        g.started("a", "y");
        g.completed("a", "y");
        g.start_ok("2", "a", "y");
        assert_eq!(g.completed.len(), 2);
        assert!(!g.is_idle());
        g.start_ok("1", "a", "x");
        assert!(g.completed.is_empty());
        assert!(g.is_idle());
        g.started("a", "y");
        assert!(!g.is_idle());
    }

    #[test]
    fn oversized_id_and_unknown_events_poison() {
        let mut g = TurnGuard::new();
        g.start_sent(&"x".repeat(super::MAX_ID_BYTES + 1), "a");
        assert!(!g.is_idle());
        let mut g = TurnGuard::new();
        g.started("a", "unknown");
        assert!(!g.is_idle());
    }

    #[test]
    fn fresh_connection_recovers_but_old_guard_does_not() {
        let mut old = TurnGuard::new();
        old.disconnected();
        old.started("a", "x");
        old.completed("a", "x");
        assert!(!old.is_idle());
        // Only valid when a fresh server is known to have no in-flight turns
        // and events from the previous connection cannot reach this guard.
        let mut fresh = TurnGuard::new();
        assert!(fresh.is_idle());
        fresh.start_sent("1", "a");
        fresh.start_ok("1", "a", "x");
        fresh.completed("a", "x");
        assert!(fresh.is_idle());
    }

    #[test]
    fn compact_and_spontaneous_child_are_tracked() {
        let mut g = TurnGuard::new();
        g.compact_sent("a");
        assert!(!g.is_idle());
        g.started("a", "compact");
        g.started("child", "child-turn");
        g.completed("a", "compact");
        assert!(!g.is_idle());
        g.completed("child", "child-turn");
        assert!(g.is_idle());
        g.compact_sent("a");
        g.compact_error("a");
        assert!(g.is_idle());
    }
    #[test]
    fn late_old_completion_before_new_start_response() {
        let mut g = TurnGuard::new();
        g.start_sent("old-request", "a");
        g.start_ok("old-request", "a", "old-turn");
        g.completed("a", "old-turn");
        assert!(g.is_idle());
        g.start_sent("new-request", "a");
        g.completed("a", "old-turn");
        assert!(!g.is_idle());
        g.start_ok("new-request", "a", "new-turn");
        assert!(!g.is_idle());
        g.started("a", "new-turn");
        assert!(!g.is_idle());
        g.completed("a", "new-turn");
        assert!(!g.is_idle());
    }

    #[test]
    fn old_completion_during_pending_new_that_already_completed() {
        let mut g = TurnGuard::new();
        g.start_sent("old", "a");
        g.start_ok("old", "a", "old-turn");
        g.start_sent("new", "a");
        g.completed("a", "old-turn");
        g.started("a", "new-turn");
        g.completed("a", "new-turn");
        assert!(!g.is_idle());
        g.start_ok("new", "a", "new-turn");
        assert!(g.is_idle());
        g.completed("a", "old-turn");
        assert!(!g.is_idle());
    }

    #[test]
    fn late_old_event_and_two_reversed_responses() {
        let mut g = TurnGuard::new();
        g.start_sent("old", "a");
        g.start_ok("old", "a", "old-turn");
        g.completed("a", "old-turn");
        g.start_sent("one", "a");
        g.start_sent("two", "a");
        g.completed("a", "old-turn");
        g.started("a", "turn-two");
        g.completed("a", "turn-two");
        g.start_ok("two", "a", "turn-two");
        assert!(!g.is_idle());
        g.start_ok("one", "a", "turn-one");
        assert!(!g.is_idle());
        g.completed("a", "turn-one");
        assert!(!g.is_idle());
    }
}
