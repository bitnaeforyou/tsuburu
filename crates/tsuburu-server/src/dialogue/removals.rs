//! At most one detached removal of withdrawn export files at a time.
//!
//! Every mark that may withdraw a file asks for a removal, and a backup
//! restore writes one mark per history entry. One removal per ask would park
//! hundreds of blocking tasks on the export lock and starve every other
//! blocking task. One sweep reads the record and the marks as they are when
//! it starts, so a sweep that starts after the last mark covers every mark
//! before it: an ask that finds a removal pending only asks it to sweep once
//! more.

use std::sync::{Arc, Mutex, PoisonError};

use super::exported::{self, Exclusive};

/// Whether a removal is pending, and whether it must sweep once more.
#[derive(Debug, Default)]
pub(crate) struct Removals {
    queue: Mutex<Queue>,
}

#[derive(Debug, Default)]
struct Queue {
    pending: bool,
    rerun: bool,
}

impl Removals {
    /// Runs `sweep` under the export lock on a blocking thread, unless a
    /// removal is pending: that one then sweeps once more when it is done.
    /// Returns without waiting either way.
    pub(crate) fn request(self: &Arc<Self>, sweep: impl Fn(&Exclusive) + Send + 'static) {
        if !self.claim() {
            return;
        }
        let removals = Arc::clone(self);
        drop(tokio::task::spawn_blocking(move || removals.run(&sweep)));
    }

    /// Whether the caller starts the removal; otherwise the pending one is
    /// asked to sweep again.
    fn claim(&self) -> bool {
        let mut queue = self.lock();
        if queue.pending {
            queue.rerun = true;
            return false;
        }
        queue.pending = true;
        true
    }

    fn run(&self, sweep: &impl Fn(&Exclusive)) {
        // A sweep that panics must not leave the removal pending for good.
        let _unwinding = ClearOnPanic(self);
        loop {
            let held = exported::exclusive();
            // Once the lock is held and before the sweep reads anything: a
            // mark that asked before now is in what this sweep reads.
            self.lock().rerun = false;
            sweep(&held);
            drop(held);
            if !self.rerun_asked() {
                return;
            }
        }
    }

    /// Whether an ask came in while the last sweep ran; if not, the removal
    /// is over, in the same step, so an ask after it starts a new one.
    fn rerun_asked(&self) -> bool {
        let mut queue = self.lock();
        if queue.rerun {
            return true;
        }
        queue.pending = false;
        false
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        // Two flags, each set or cleared in one step: a panic leaves no
        // half-written state behind.
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    fn is_pending(&self) -> bool {
        self.lock().pending
    }
}

/// Only on a panic: a removal that ended normally already cleared `pending`,
/// and a later ask may have set it again since.
struct ClearOnPanic<'a>(&'a Removals);

impl Drop for ClearOnPanic<'_> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let mut queue = self.0.lock();
        queue.pending = false;
        queue.rerun = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    async fn until_idle(removals: &Removals) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while removals.is_pending() {
            assert!(Instant::now() < deadline, "the removal never ended");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Hundreds of marks while an export holds the lock, as a backup restore
    /// of the history writes them, start one sweep and one more after it,
    /// and the last sweep sees the last mark.
    #[tokio::test]
    async fn many_marks_in_a_row_start_at_most_two_sweeps_and_the_last_is_swept() {
        const MARKS: usize = 500;
        let removals = Arc::new(Removals::default());
        let marks = Arc::new(AtomicUsize::new(0));
        let sweeps = Arc::new(AtomicUsize::new(0));
        let last_seen = Arc::new(AtomicUsize::new(0));
        let held = exported::exclusive();

        for _ in 0..MARKS {
            marks.fetch_add(1, Ordering::SeqCst);
            let (marks, sweeps, last_seen) =
                (Arc::clone(&marks), Arc::clone(&sweeps), Arc::clone(&last_seen));
            removals.request(move |_held| {
                sweeps.fetch_add(1, Ordering::SeqCst);
                last_seen.store(marks.load(Ordering::SeqCst), Ordering::SeqCst);
            });
        }
        assert_eq!(sweeps.load(Ordering::SeqCst), 0, "swept while the export held the lock");
        drop(held);
        until_idle(&removals).await;

        let swept = sweeps.load(Ordering::SeqCst);
        assert!((1..=2).contains(&swept), "{swept} sweeps for {MARKS} marks");
        assert_eq!(last_seen.load(Ordering::SeqCst), MARKS, "the last mark was not swept");
    }

    /// A mark that lands while a sweep runs gets one more sweep, and an ask
    /// after the removal ended starts a new one.
    #[tokio::test]
    async fn a_mark_during_a_sweep_is_swept_again_and_a_later_one_starts_anew() {
        let removals = Arc::new(Removals::default());
        let sweeps = Arc::new(AtomicUsize::new(0));
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let first = {
            let sweeps = Arc::clone(&sweeps);
            move |_held: &Exclusive| {
                if sweeps.fetch_add(1, Ordering::SeqCst) == 0 {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                }
            }
        };
        removals.request(first);
        tokio::task::spawn_blocking(move || entered_rx.recv().unwrap()).await.unwrap();

        removals.request(|_held| unreachable!("a pending removal runs its own sweep"));
        release_tx.send(()).unwrap();
        until_idle(&removals).await;
        assert_eq!(sweeps.load(Ordering::SeqCst), 2);

        let again = Arc::clone(&sweeps);
        removals.request(move |_held| {
            again.fetch_add(1, Ordering::SeqCst);
        });
        until_idle(&removals).await;
        assert_eq!(sweeps.load(Ordering::SeqCst), 3);
    }

    /// A sweep that panics ends the removal, so the next mark starts one.
    #[tokio::test]
    async fn a_sweep_that_panics_does_not_stop_later_removals() {
        let removals = Arc::new(Removals::default());
        removals.request(|_held| panic!("a sweep that fails hard"));
        until_idle(&removals).await;

        let swept = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&swept);
        removals.request(move |_held| {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        until_idle(&removals).await;
        assert_eq!(swept.load(Ordering::SeqCst), 1);
    }
}
