//! In-flight background work of one server (pool jobs, index loads,
//! interpreter discovery).
//!
//! Some of that work writes into the server's cache directory (the PHP index
//! and the bundled stubs it materializes). A server waits for it when it is
//! dropped, so the cache is never written after its owner finished: in tests
//! the cache lies inside a temporary project, and a write after the
//! temporary directory was removed would recreate it and leak it.
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How long a finishing server waits for its background work.
pub(crate) const DRAIN_LIMIT: Duration = Duration::from_secs(30);

#[derive(Clone, Default)]
pub(crate) struct Background(Arc<(Mutex<usize>, Condvar)>);

/// Held by one unit of background work; finishing (or unwinding) releases it.
pub(crate) struct Guard(Background);

impl Background {
    pub(crate) fn track(&self) -> Guard {
        *self.0 .0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        Guard(self.clone())
    }

    /// Waits until no tracked work is running, at most `limit`. True when idle.
    pub(crate) fn wait_idle(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        let (count, idle) = &*self.0;
        let mut running = count.lock().unwrap_or_else(|e| e.into_inner());
        while *running > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                log::warn!(
                    "lsp: {} background jobs still running at shutdown",
                    *running
                );
                return false;
            }
            running = idle
                .wait_timeout(running, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        true
    }

    /// Spawns a named thread whose work is tracked.
    pub(crate) fn spawn(
        &self,
        name: &str,
        work: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<()> {
        let guard = self.track();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let _guard = guard;
                work();
            })
            .map(drop)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let (count, idle) = &*self.0 .0;
        let mut running = count.lock().unwrap_or_else(|e| e.into_inner());
        *running = running.saturating_sub(1);
        if *running == 0 {
            idle.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_spawned_work_and_times_out_on_stuck_work() {
        let background = Background::default();
        assert!(background.wait_idle(Duration::ZERO));
        let (tx, rx) = crossbeam_channel::bounded::<()>(0);
        background
            .spawn("background-test", move || {
                let _ = rx.recv();
            })
            .unwrap();
        assert!(!background.wait_idle(Duration::from_millis(50)));
        tx.send(()).unwrap();
        assert!(background.wait_idle(Duration::from_secs(10)));
        // A panicking job still releases its guard.
        background
            .spawn("background-panic", || panic!("job failed"))
            .unwrap();
        assert!(background.wait_idle(Duration::from_secs(10)));
    }
}
