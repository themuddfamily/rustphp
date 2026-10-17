//! Lookup candidates computed off the UI thread: Python basic completion and
//! the render-context names of Django/Jinja templates, as PyCharm computes
//! completion off the event thread. A request returns to the UI at once (after
//! a short grace in which fast lookups still open in the same frame); its
//! result is applied when ready and refiltered by whatever was typed in the
//! meantime, and a request the editor has moved away from is cancelled.
use super::*;
use rustpy_core::{CancellationToken, TaskHandle, TaskManager};
use std::time::Duration;

/// Inference time one Python lookup may spend on candidate types.
const INFERENCE_BUDGET: Duration = Duration::from_millis(400);

/// Where a request was made: the candidates computed for it serve the editor
/// while the text before the identifier is unchanged and the identifier was
/// only extended (typed characters refilter them).
#[derive(Clone)]
struct Origin {
    document: rustpy_text::DocumentId,
    text: Arc<str>,
    start: usize,
    caret: usize,
    /// The analysis the candidates came from.
    world: Option<usize>,
}

impl Origin {
    fn serves(&self, document: rustpy_text::DocumentId, text: &str, caret: usize, world: Option<usize>) -> bool {
        self.document == document
            && self.world == world
            && extends(&self.text, self.start, self.caret, text, caret)
    }
}

/// Whether the identifier `old[start..old_caret]` grew into `new[start..new_caret]`
/// with the text before it unchanged.
pub(super) fn extends(old: &str, start: usize, old_caret: usize, new: &str, new_caret: usize) -> bool {
    let (Some(old_head), Some(new_head)) = (old.get(..start), new.get(..start)) else {
        return false;
    };
    let (Some(typed_before), Some(typed)) = (old.get(start..old_caret), new.get(start..new_caret)) else {
        return false;
    };
    old_head == new_head
        && typed.starts_with(typed_before)
        && typed.chars().all(rustpy_core::is_ident_continue)
}

struct Job<T> {
    origin: Origin,
    explicit: bool,
    second_press: bool,
    handle: TaskHandle<T>,
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.handle.cancel();
    }
}

pub(super) struct CompletionWorker {
    /// How long a request waits for its result before handing control back
    /// to the UI.
    pub grace: Duration,
    /// Test hook: a slow provider (the worker sleeps this long first).
    #[cfg(test)]
    pub delay: Duration,
    python: Option<Job<Vec<CompletionItem>>>,
    python_done: Option<(Origin, Vec<CompletionItem>)>,
    template: Option<(String, Job<Vec<String>>)>,
    template_done: Option<(String, Vec<String>)>,
    /// `second_press` of the request whose result is being applied.
    resume: Option<bool>,
}

impl Default for CompletionWorker {
    fn default() -> Self {
        Self {
            // Unit tests drive lookups synchronously unless they opt in.
            grace: if cfg!(test) {
                Duration::from_secs(60)
            } else {
                Duration::from_millis(30)
            },
            #[cfg(test)]
            delay: Duration::ZERO,
            python: None,
            python_done: None,
            template: None,
            template_done: None,
            resume: None,
        }
    }
}

impl CompletionWorker {
    /// Whether a request is still being computed.
    pub fn pending(&self) -> bool {
        self.python.is_some() || self.template.is_some()
    }

    pub fn cancel(&mut self) {
        self.python = None;
        self.template = None;
    }

    /// The `second_press` recorded with the request whose result is being
    /// applied now, if any.
    pub fn take_resume(&mut self) -> Option<bool> {
        self.resume.take()
    }

    fn spawn<T: Send + 'static>(
        &self,
        title: &str,
        work: impl FnOnce(&CancellationToken) -> T + Send + 'static,
    ) -> TaskHandle<T> {
        #[cfg(test)]
        let delay = self.delay;
        TaskManager::global()
            .task(title)
            .hidden()
            .spawn(move |progress| {
                #[cfg(test)]
                {
                    let until = std::time::Instant::now() + delay;
                    while std::time::Instant::now() < until {
                        progress.check()?;
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                progress.check()?;
                let result = work(progress.token());
                progress.check()?;
                Ok(result)
            })
    }
}

fn world(analysis: &Arc<Analysis>) -> Option<usize> {
    Some(Arc::as_ptr(analysis) as usize)
}

impl IdeApp {
    /// Python basic completion candidates for the identifier at
    /// `prefix_start..caret`: the latest result when it still serves the
    /// editor, else a background request. `None` while that request runs; its
    /// result reopens the lookup (see [`IdeApp::poll_completion_worker`]).
    pub(super) fn python_completion_candidates(
        &mut self,
        analysis: &Arc<Analysis>,
        file: &Arc<rustpy_semantic::FileInfo>,
        caret: TextSize,
        prefix_start: usize,
        explicit: bool,
        second_press: bool,
    ) -> Option<Vec<CompletionItem>> {
        let i = self.active?;
        let document = self.tabs[i].state.doc.identity();
        let caret_at = usize::from(caret).min(file.text.len());
        let world = world(analysis);
        let worker = &mut self.completion_worker;
        if let Some(job) = worker.python.as_mut() {
            if let Some(result) = job.handle.try_result() {
                let job = worker.python.take().unwrap();
                if let Ok(items) = result {
                    worker.python_done = Some((
                        job.origin.clone(),
                        items,
                    ));
                }
            }
        }
        if let Some((origin, items)) = &worker.python_done {
            if origin.start == prefix_start && origin.serves(document, &file.text, caret_at, world) {
                return Some(items.clone());
            }
        }
        if let Some(job) = &worker.python {
            if job.origin.start == prefix_start
                && job.origin.serves(document, &file.text, caret_at, world)
            {
                return None;
            }
        }
        worker.python = None;
        let origin = Origin {
            document,
            text: file.text.clone(),
            start: prefix_start,
            caret: caret_at,
            world,
        };
        let (db, source) = (analysis.clone(), file.clone());
        let mut handle = worker.spawn("Completing", move |token| {
            features::complete_bounded(&db, &source, caret, INFERENCE_BUDGET, Some(token.clone()))
        });
        if let Some(Ok(items)) = handle.wait_timeout(worker.grace) {
            worker.python_done = Some((origin, items.clone()));
            return Some(items);
        }
        worker.python = Some(Job {
            origin,
            explicit,
            second_press,
            handle,
        });
        None
    }

    /// Render-context names for the template `path` (from the project's views):
    /// the latest result for the same Python sources, else a background
    /// request (`None` while it runs).
    pub(super) fn template_context_candidates(
        &mut self,
        path: &Path,
        start: usize,
        explicit: bool,
    ) -> Option<Vec<String>> {
        let i = self.active?;
        let tab = &self.tabs[i];
        let document = tab.state.doc.identity();
        let text: Arc<str> = tab.state.doc.text().into();
        let caret = usize::from(tab.state.primary().head()).min(text.len());
        let key = {
            let revision = self
                .project
                .as_ref()
                .map_or(0, |project| project.analysis.revision_excluding(path));
            let buffers: Vec<_> = self
                .tabs
                .iter()
                .filter(|t| t.state.language == Language::Python)
                .map(|t| (t.state.path.clone(), t.state.doc.version()))
                .collect();
            format!("{}|{revision}|{buffers:?}", path.display())
        };
        if let Some((done, names)) = &self.completion_worker.template_done {
            if *done == key {
                return Some(names.clone());
            }
        }
        if let Some((pending, job)) = self.completion_worker.template.as_mut() {
            if *pending == key {
                match job.handle.try_result() {
                    Some(Ok(names)) => {
                        self.completion_worker.template = None;
                        self.completion_worker.template_done = Some((key, names.clone()));
                        return Some(names);
                    }
                    Some(Err(_)) => self.completion_worker.template = None,
                    None => return None,
                }
            }
        }
        self.completion_worker.template = None;
        let Some((query, files)) = self.template_context_analysis() else {
            return Some(Vec::new());
        };
        let target = path.to_path_buf();
        let worker = &mut self.completion_worker;
        let mut handle = worker.spawn("Completing template", move |_| {
            rustpy_semantic::template_context::names(&query, &files, &target)
        });
        if let Some(Ok(names)) = handle.wait_timeout(worker.grace) {
            worker.template_done = Some((key, names.clone()));
            return Some(names);
        }
        let origin = Origin {
            document,
            text,
            start,
            caret,
            world: None,
        };
        worker.template = Some((
            key,
            Job {
                origin,
                explicit,
                second_press: false,
                handle,
            },
        ));
        None
    }

    /// Every frame: applies finished background lookups to the editor they
    /// still serve and cancels the ones it moved away from. Returns whether a
    /// request is still running.
    pub(super) fn poll_completion_worker(&mut self) -> bool {
        if !self.completion_worker.pending() {
            return false;
        }
        let current = self.active.and_then(|i| self.tabs.get(i)).map(|tab| {
            (
                tab.state.doc.identity(),
                tab.state.doc.text(),
                usize::from(tab.state.primary().head()),
            )
        });
        let analysis = self.project.as_ref().map(|p| p.analysis.clone());
        let mut reopen = None;
        if let Some(job) = self.completion_worker.python.as_mut() {
            let world = analysis.as_ref().and_then(world);
            let serves = current.as_ref().is_some_and(|(document, text, caret)| {
                job.origin.serves(*document, text, *caret, world)
            });
            if !serves {
                self.completion_worker.python = None;
            } else if let Some(result) = job.handle.try_result() {
                let job = self.completion_worker.python.take().unwrap();
                if let Ok(items) = result {
                    reopen = Some((job.explicit, Some(job.second_press)));
                    let origin = job.origin.clone();
                    self.completion_worker.python_done = Some((origin, items));
                }
            }
        }
        if let Some((key, job)) = self.completion_worker.template.as_mut() {
            let serves = current.as_ref().is_some_and(|(document, text, caret)| {
                job.origin.serves(*document, text, *caret, None)
            });
            if !serves {
                self.completion_worker.template = None;
            } else if let Some(result) = job.handle.try_result() {
                let key = key.clone();
                let explicit = job.explicit;
                self.completion_worker.template = None;
                if let Ok(names) = result {
                    self.completion_worker.template_done = Some((key, names));
                    reopen = reopen.or(Some((explicit, None)));
                }
            }
        }
        if let Some((explicit, second_press)) = reopen {
            self.completion_worker.resume = second_press;
            self.open_completion(explicit);
            self.completion_worker.resume = None;
        }
        self.completion_worker.pending()
    }
}

#[cfg(test)]
#[path = "completion_worker_tests.rs"]
mod tests;
