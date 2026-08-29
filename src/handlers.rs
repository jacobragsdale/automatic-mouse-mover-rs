//! Activity handlers.
//!
//! Each handler owns a thread and is *pulled*: the tracker's worker tick calls
//! `trigger`, and the handler answers on the activity channel if it saw
//! something. `trigger` never blocks — if a handler is still busy with the
//! previous tick the tick is simply dropped, matching the Go version's
//! non-blocking sends on unbuffered channels.

use std::sync::mpsc::{Sender, SyncSender, TrySendError, sync_channel};
use std::thread::JoinHandle;

use crate::activity::{self, SystemState};
use crate::macos;

pub struct Handler {
    kind: activity::Type,
    /// A rendezvous channel: `try_send` succeeds only while the handler thread
    /// is parked waiting for a tick.
    ticker: Option<SyncSender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Handler {
    /// Spawn a handler that reports `kind` whenever `check` returns true.
    /// `check` keeps whatever state it needs to compare against between ticks.
    fn spawn(
        kind: activity::Type,
        activity_tx: Sender<activity::Instance>,
        mut check: impl FnMut() -> bool + Send + 'static,
    ) -> Self {
        let (ticker, ticks) = sync_channel::<()>(0);
        let thread = std::thread::spawn(move || {
            // Ends when the tracker drops the sender in `close`.
            for () in ticks {
                if check() && activity_tx.send(activity::Instance::new(kind)).is_err() {
                    return;
                }
            }
        });
        Self {
            kind,
            ticker: Some(ticker),
            thread: Some(thread),
        }
    }

    pub fn kind(&self) -> activity::Type {
        self.kind
    }

    /// Ask the handler to check now. Does nothing while the machine is asleep,
    /// and does nothing if the handler is still busy.
    pub fn trigger(&self, state: SystemState) {
        if state.is_system_sleep {
            return;
        }
        if let Some(ticker) = &self.ticker {
            match ticker.try_send(()) {
                Ok(()) | Err(TrySendError::Full(())) => {}
                Err(TrySendError::Disconnected(())) => {}
            }
        }
    }

    /// Stop the handler and wait for its thread to finish.
    pub fn close(&mut self) {
        drop(self.ticker.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Reports activity when the mouse cursor sits somewhere new.
pub fn mouse_cursor_handler(activity_tx: Sender<activity::Instance>) -> Handler {
    let mut last = macos::mouse_position();
    Handler::spawn(
        activity::Type::MouseCursorMovement,
        activity_tx,
        move || {
            let current = macos::mouse_position();
            if current == last {
                return false;
            }
            last = current;
            true
        },
    )
}

/// Reports activity when a left click happened since the previous check.
pub fn mouse_click_handler(activity_tx: Sender<activity::Instance>) -> Handler {
    let mut last_checked = std::time::Instant::now();
    Handler::spawn(activity::Type::MouseClick, activity_tx, move || {
        let since_check = last_checked.elapsed().as_secs_f64();
        last_checked = std::time::Instant::now();
        macos::seconds_since_last_left_click() < since_check
    })
}

/// Reports activity when the focused window's title changes — the app was
/// switched, a new tab was opened, a document was renamed, and so on.
pub fn screen_change_handler(activity_tx: Sender<activity::Instance>) -> Handler {
    let mut last = macos::frontmost_window_title();
    Handler::spawn(activity::Type::ScreenChange, activity_tx, move || {
        let current = macos::frontmost_window_title();
        if current == last {
            return false;
        }
        last = current;
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::Duration;

    /// Give a freshly spawned handler thread time to park on its tick channel;
    /// a tick that arrives before it is waiting is deliberately dropped.
    fn parked() {
        std::thread::sleep(Duration::from_millis(50));
    }

    #[test]
    fn reports_only_when_the_check_says_something_happened() {
        let (tx, rx) = channel();
        let happened = Arc::new(AtomicBool::new(false));
        let check_happened = Arc::clone(&happened);
        let mut handler = Handler::spawn(activity::Type::MouseClick, tx, move || {
            check_happened.load(Ordering::SeqCst)
        });
        parked();

        handler.trigger(SystemState::default());
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(200)).err(),
            Some(RecvTimeoutError::Timeout),
            "a quiet check should report nothing"
        );

        happened.store(true, Ordering::SeqCst);
        handler.trigger(SystemState::default());
        let reported = rx
            .recv_timeout(Duration::from_millis(200))
            .expect("should have reported activity");
        assert_eq!(reported.kind, activity::Type::MouseClick);

        handler.close();
    }

    #[test]
    fn does_nothing_while_the_machine_sleeps() {
        let (tx, rx) = channel();
        let mut handler = Handler::spawn(activity::Type::ScreenChange, tx, || true);
        parked();

        handler.trigger(SystemState {
            is_system_sleep: true,
        });
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(200)).err(),
            Some(RecvTimeoutError::Timeout)
        );

        handler.close();
    }
}
