//! Freeing large values off the UI thread.
//!
//! Replacing a project index or a semantic database drops the old one, often
//! its last reference: hundreds of thousands of allocations freed inside one
//! frame. [`drop_in_background`] hands such values to a worker instead, which
//! also returns the freed pages to the system.
use std::sync::{mpsc, OnceLock};

type Garbage = Box<dyn Send>;

static QUEUE: OnceLock<Option<mpsc::Sender<Garbage>>> = OnceLock::new();

/// Drops `value` on a background thread (here when none can be started).
pub fn drop_in_background<T: Send + 'static>(value: T) {
    let queue = QUEUE.get_or_init(|| {
        let (sender, receiver) = mpsc::channel::<Garbage>();
        std::thread::Builder::new()
            .name("rustphp-drop".into())
            .spawn(move || {
                while let Ok(garbage) = receiver.recv() {
                    drop(garbage);
                    while let Ok(more) = receiver.try_recv() {
                        drop(more);
                    }
                    // What was freed (an old index, a database's caches) is
                    // mostly large: hand the pages back before the next
                    // build allocates its own.
                    rustphp_core::memory::release_free_memory();
                }
            })
            .ok()
            .map(|_| sender)
    });
    if let Some(queue) = queue {
        // A send fails only when the worker is gone: the value comes back
        // and is dropped here.
        let _ = queue.send(Box::new(value));
    }
}

#[cfg(test)]
mod tests {
    use super::drop_in_background;
    use std::sync::{mpsc, Arc};

    struct Probe(mpsc::Sender<std::thread::ThreadId>);
    impl Drop for Probe {
        fn drop(&mut self) {
            let _ = self.0.send(std::thread::current().id());
        }
    }

    #[test]
    fn values_are_dropped_on_another_thread() {
        let (sender, receiver) = mpsc::channel();
        drop_in_background(Arc::new(Probe(sender)));
        let dropped_on = receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("dropped");
        assert_ne!(dropped_on, std::thread::current().id());
    }
}
