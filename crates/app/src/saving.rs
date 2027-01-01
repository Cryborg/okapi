//! Keeps what the window keeps, off the interface's thread: a write syncs
//! the disk, which the window must never wait for. One thread per kind of
//! value writes them in order, only the latest of those waiting (the others
//! are passed by it), and says what became of each write (whether it kept
//! its value, or more when the writer says more).

use std::cell::Cell;
use std::io;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How long each writer is waited for, as the window closes, to finish its
/// last write.
pub(crate) const LAST_WRITE_WAIT: Duration = Duration::from_secs(2);
/// How often it looks whether that write is done.
const LAST_WRITE_POLL: Duration = Duration::from_millis(10);
/// How long after a value is handed whether it was kept is looked at: a
/// write is done well within it.
pub(crate) const WRITE_CHECK: Duration = Duration::from_millis(300);

/// Writes a value; what became of it, by default whether it is kept (the
/// write traces why not).
pub type Write<T, O = bool> = Box<dyn Fn(&T) -> O + Send>;

/// What the writes done since the last look said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LastWrite<O = bool> {
    /// None was done.
    Nothing,
    /// What the last one said: by default, whether it kept its value.
    Said(O),
    /// The thread is gone: no write will be done any more.
    Gone,
}

/// The thread that writes the values.
pub(crate) struct Saver<T, O = bool> {
    values: Option<Sender<T>>,
    /// What each write said, and how many values handed it covered (those
    /// it passed, and its own).
    kept: Receiver<(O, usize)>,
    /// The values handed whose write has not been said yet.
    unsaid: Cell<usize>,
    thread: Option<JoinHandle<()>>,
    /// The thread's name, which its traces carry.
    name: &'static str,
}

impl<T: Send + 'static, O: Copy + PartialEq + std::fmt::Debug + Send + 'static> Saver<T, O> {
    /// Starts the thread `name`, writing through `write`, in the span it is
    /// started in.
    pub(crate) fn start(name: &'static str, write: Write<T, O>) -> io::Result<Self> {
        let (values, waiting) = mpsc::channel();
        let (said, kept) = mpsc::channel();
        let span = tracing::Span::current();
        let thread = thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || span.in_scope(|| run(name, &waiting, &said, &write)))?;
        Ok(Self {
            values: Some(values),
            kept,
            unsaid: Cell::new(0),
            thread: Some(thread),
            name,
        })
    }

    /// Hands `value` to the thread; false when the thread is gone.
    pub(crate) fn save(&self, value: T) -> bool {
        let handed = self
            .values
            .as_ref()
            .is_some_and(|values| values.send(value).is_ok());
        if handed {
            self.unsaid.set(self.unsaid.get() + 1);
        }
        handed
    }

    /// What the writes done since the last look said.
    pub(crate) fn last_write(&self) -> LastWrite<O> {
        let mut last = LastWrite::Nothing;
        loop {
            match self.kept.try_recv() {
                Ok((kept, covered)) => {
                    self.unsaid.set(self.unsaid.get().saturating_sub(covered));
                    last = LastWrite::Said(kept);
                }
                Err(TryRecvError::Empty) => return last,
                // What was said before it went comes first.
                Err(TryRecvError::Disconnected) if last != LastWrite::Nothing => return last,
                Err(TryRecvError::Disconnected) => {
                    // Nothing more will be said: no one waits for it.
                    self.unsaid.set(0);
                    return LastWrite::Gone;
                }
            }
        }
    }

    /// Whether a value handed has not been said written yet, as
    /// [`Self::last_write`] last saw.
    pub(crate) fn writing(&self) -> bool {
        self.unsaid.get() > 0
    }

    /// Waits a little for every value handed to be written, then what
    /// those writes said ([`Self::last_write`]): what reads the file next
    /// reads them, unless a write is stuck beyond the wait (traced).
    pub(crate) fn settle(&self) -> LastWrite<O> {
        let started = Instant::now();
        let mut last = LastWrite::Nothing;
        loop {
            match self.last_write() {
                LastWrite::Nothing => {}
                LastWrite::Gone => return LastWrite::Gone,
                said @ LastWrite::Said(_) => last = said,
            }
            if self.unsaid.get() == 0 {
                return last;
            }
            if started.elapsed() >= LAST_WRITE_WAIT {
                tracing::warn!(writer = self.name, waited = ?LAST_WRITE_WAIT, unsaid = self.unsaid.get(), "writer still busy: what reads the file now may not see the last value");
                return last;
            }
            thread::sleep(LAST_WRITE_POLL);
        }
    }

    /// Lets the thread write the last value handed to it, and waits for it
    /// a little.
    pub(crate) fn shut_down(&mut self) {
        self.values = None;
        let Some(thread) = self.thread.take() else {
            return;
        };
        let started = Instant::now();
        while !thread.is_finished() && started.elapsed() < LAST_WRITE_WAIT {
            thread::sleep(LAST_WRITE_POLL);
        }
        if thread.is_finished() {
            if thread.join().is_err() {
                tracing::error!(writer = self.name, "writer panicked");
            }
        } else {
            tracing::warn!(writer = self.name, waited = ?LAST_WRITE_WAIT, "writer still busy: abandoned, its last value may not be kept");
        }
    }
}

/// Writes the latest of the values waiting, until no one can hand one any
/// more; the last one handed is written even then.
fn run<T, O: std::fmt::Debug>(
    name: &'static str,
    waiting: &Receiver<T>,
    said: &Sender<(O, usize)>,
    write: &Write<T, O>,
) {
    while let Ok(mut value) = waiting.recv() {
        let mut passed = 0_usize;
        while let Ok(newer) = waiting.try_recv() {
            value = newer;
            passed += 1;
        }
        if passed > 0 {
            tracing::debug!(writer = name, passed, "values passed by a newer one");
        }
        let kept = write(&value);
        tracing::debug!(writer = name, ?kept, "write done");
        // The window gone, there is no one to tell.
        let _ = said.send((kept, passed + 1));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use okapi_store::{DashboardLayout, DashboardWidget, WidgetSize};

    use super::*;

    const NAME: &str = "okapi-test-save";

    fn layout(widgets: usize) -> DashboardLayout {
        DashboardLayout {
            widgets: (0..widgets)
                .map(|_| DashboardWidget {
                    kind: "system".to_owned(),
                    size: WidgetSize::Small,
                })
                .collect(),
        }
    }

    /// A write that notes each layout by its length, says it started, and
    /// waits for `go` before each one.
    fn noting(
        go: Receiver<()>,
        started: Sender<()>,
    ) -> (Write<DashboardLayout>, Arc<Mutex<Vec<usize>>>) {
        let written = Arc::new(Mutex::new(Vec::new()));
        let noted = Arc::clone(&written);
        let go = Mutex::new(go);
        let started = Mutex::new(started);
        let write: Write<DashboardLayout> = Box::new(move |layout| {
            started.lock().unwrap().send(()).unwrap();
            go.lock().unwrap().recv().unwrap();
            noted.lock().unwrap().push(layout.widgets.len());
            true
        });
        (write, written)
    }

    #[test]
    fn the_latest_waiting_layout_passes_those_before_it() {
        let (go, gone) = mpsc::channel();
        let (start, started) = mpsc::channel();
        let (write, written) = noting(gone, start);
        let mut saver = Saver::start(NAME, write).unwrap();
        assert!(saver.save(layout(1)));
        // The first is being written while two more wait.
        started.recv().unwrap();
        assert!(saver.save(layout(2)));
        assert!(saver.save(layout(3)));
        go.send(()).unwrap();
        go.send(()).unwrap();
        saver.shut_down();
        assert_eq!(*written.lock().unwrap(), [1, 3]);
        assert_eq!(saver.last_write(), LastWrite::Said(true));
    }

    #[test]
    fn settling_waits_for_every_value_handed_even_those_passed() {
        let (go, gone) = mpsc::channel();
        let (start, started) = mpsc::channel();
        let (write, written) = noting(gone, start);
        let saver = Saver::start(NAME, write).unwrap();
        assert!(saver.save(layout(1)));
        started.recv().unwrap();
        assert!(saver.save(layout(2)));
        assert!(saver.save(layout(3)));
        // The first write says it is done; the third, passing the second,
        // is still to come.
        go.send(()).unwrap();
        let mut waited = 0;
        while saver.unsaid.get() == 3 {
            saver.last_write();
            thread::sleep(LAST_WRITE_POLL);
            waited += 1;
            assert!(waited < 1000, "the first write never said");
        }
        assert_eq!(saver.unsaid.get(), 2);
        started.recv().unwrap();
        go.send(()).unwrap();
        assert_eq!(saver.settle(), LastWrite::Said(true));
        assert_eq!(*written.lock().unwrap(), [1, 3]);
        assert_eq!(saver.unsaid.get(), 0);
        assert_eq!(
            saver.settle(),
            LastWrite::Nothing,
            "nothing left to wait for"
        );
    }

    #[test]
    fn settling_gives_up_on_a_write_stuck_beyond_the_wait() {
        let (_go, gone) = mpsc::channel();
        let (start, started) = mpsc::channel();
        let (write, _written) = noting(gone, start);
        let saver = Saver::start(NAME, write).unwrap();
        assert!(saver.save(layout(1)));
        started.recv().unwrap();
        let begun = Instant::now();
        assert_eq!(saver.settle(), LastWrite::Nothing);
        assert!(begun.elapsed() >= LAST_WRITE_WAIT);
        assert_eq!(saver.unsaid.get(), 1);
    }

    #[test]
    fn the_last_layout_handed_is_written_as_the_window_closes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().to_path_buf();
        let mut saver = Saver::start(
            NAME,
            Box::new(move |layout: &DashboardLayout| layout.save(&path).is_ok()),
        )
        .unwrap();
        assert!(saver.save(layout(2)));
        saver.shut_down();
        let kept = DashboardLayout::load(directory.path()).unwrap().unwrap();
        assert_eq!(kept.layout, layout(2));
    }

    #[test]
    fn a_write_that_fails_is_said_and_the_next_one_too() {
        let directory = tempfile::tempdir().unwrap();
        let not_a_directory = directory.path().join("file");
        std::fs::write(&not_a_directory, "").unwrap();
        let target = Arc::new(Mutex::new(not_a_directory));
        let written_to = Arc::clone(&target);
        let saver = Saver::start(
            NAME,
            Box::new(move |layout: &DashboardLayout| {
                layout.save(&written_to.lock().unwrap()).is_ok()
            }),
        )
        .unwrap();
        assert!(saver.save(layout(1)));
        let said = |saver: &Saver<DashboardLayout>| {
            for _ in 0..1000 {
                if let LastWrite::Said(kept) = saver.last_write() {
                    return kept;
                }
                thread::sleep(LAST_WRITE_POLL);
            }
            panic!("no write said");
        };
        assert!(!said(&saver));
        *target.lock().unwrap() = directory.path().to_path_buf();
        assert!(saver.save(layout(2)));
        assert!(said(&saver));
    }

    #[test]
    fn a_write_said_before_the_thread_died_is_said_first() {
        use std::sync::atomic::{AtomicU8, Ordering};

        let calls = Arc::new(AtomicU8::new(0));
        let counted = Arc::clone(&calls);
        let saver = Saver::start(
            NAME,
            Box::new(move |_: &DashboardLayout| {
                assert_eq!(
                    counted.fetch_add(1, Ordering::SeqCst),
                    0,
                    "the writer dies at its second write"
                );
                false
            }),
        )
        .unwrap();
        assert!(saver.save(layout(1)));
        let first_done = (0..1000).any(|_| {
            thread::sleep(LAST_WRITE_POLL);
            calls.load(Ordering::SeqCst) == 1
        });
        assert!(first_done);
        assert!(saver.save(layout(2)));
        let died = (0..1000).any(|_| {
            thread::sleep(LAST_WRITE_POLL);
            saver.thread.as_ref().is_some_and(JoinHandle::is_finished)
        });
        assert!(died);
        assert_eq!(saver.last_write(), LastWrite::Said(false));
        assert_eq!(saver.last_write(), LastWrite::Gone);
        assert!(!saver.writing(), "nothing more to wait for");
    }

    #[test]
    fn a_thread_gone_is_said() {
        let saver = Saver::start(
            NAME,
            Box::new(|_: &DashboardLayout| panic!("the writer dies")),
        )
        .unwrap();
        assert!(saver.save(layout(1)));
        let gone = (0..1000).any(|_| {
            thread::sleep(LAST_WRITE_POLL);
            saver.last_write() == LastWrite::Gone
        });
        assert!(gone);
    }
}
