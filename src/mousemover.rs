//! The app itself: listen to the tracker, and nudge the mouse whenever a whole
//! heartbeat interval goes by with nobody touching the machine.

use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::activity;
use crate::logging::go_time_now;
use crate::macos;
use crate::tracker::{self, Heartbeat, Tracker};

const HEARTBEAT_INTERVAL: u64 = 60;
const WORKER_INTERVAL: u64 = 10;

/// How long to wait for a move-and-verify round trip before giving up on it.
const MOVE_TIMEOUT: Duration = Duration::from_millis(100);

/// How far to nudge the pointer. The sign flips after every successful move, so
/// the pointer oscillates between two adjacent positions instead of walking off
/// the screen.
const MOVE_PIXELS: i32 = 10;

/// Consecutive failures before the app complains that it cannot move the mouse.
const FAILURES_BEFORE_ALERT: u32 = 10;

/// At most one "cannot move the mouse" alert per day.
const ALERT_COOLDOWN: Duration = Duration::from_secs(24 * 60 * 60);

/// Go's zero `time.Time`, which is what the original printed before the first
/// successful move.
const NEVER: &str = "0001-01-01 00:00:00 +0000 UTC";

#[derive(Debug)]
struct State {
    is_app_running: bool,
    is_sys_sleeping: bool,
    last_mouse_moved_time: String,
    did_not_move_count: u32,
    last_alert: Option<Instant>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            is_app_running: false,
            is_sys_sleeping: false,
            last_mouse_moved_time: NEVER.to_string(),
            did_not_move_count: 0,
            last_alert: None,
        }
    }
}

struct Running {
    tracker: tracker::Handle,
    thread: JoinHandle<()>,
}

pub struct MouseMover {
    state: Arc<Mutex<State>>,
    running: Option<Running>,
}

impl MouseMover {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(State::default())),
            running: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.state.lock().unwrap().is_app_running
    }

    /// Start the app. Idempotent.
    pub fn start(&mut self) {
        if self.is_running() {
            return;
        }
        // A fresh run starts from a clean slate, as in the Go version.
        self.state = Arc::new(Mutex::new(State::default()));
        self.state.lock().unwrap().is_app_running = true;

        let tracker = Tracker {
            heartbeat_interval: HEARTBEAT_INTERVAL,
            worker_interval: WORKER_INTERVAL,
        };
        let (heartbeats, handle) = tracker.start();

        let state = Arc::clone(&self.state);
        let thread = std::thread::spawn(move || run(state, heartbeats, move_and_check));

        self.running = Some(Running {
            tracker: handle,
            thread,
        });
    }

    /// Stop the app. Idempotent.
    pub fn quit(&mut self) {
        if !self.is_running() {
            return;
        }
        self.state.lock().unwrap().is_app_running = false;
        if let Some(mut running) = self.running.take() {
            // Stopping the tracker closes the heartbeat channel, which is what
            // ends the run loop below.
            running.tracker.quit();
            let _ = running.thread.join();
        }
    }
}

/// The main loop, parameterised over how a move is attempted so tests can drive
/// it without touching the real pointer.
fn run(
    state: Arc<Mutex<State>>,
    heartbeats: Receiver<Heartbeat>,
    move_and_check: impl Fn(i32) -> Option<bool>,
) {
    let mut move_pixel = MOVE_PIXELS;

    for heartbeat in heartbeats {
        if heartbeat.was_any_activity {
            log_info!("activity detected in the last {HEARTBEAT_INTERVAL} seconds.");
            log_info!("Activity type:");
            for (kind, times) in &heartbeat.activity_map {
                log_info!("activityType : {} times: {}", kind.name(), times.len());
            }

            let sleeping = heartbeat
                .activity_map
                .contains_key(&activity::Type::MachineSleep);
            let mut state = state.lock().unwrap();
            state.is_sys_sleeping = sleeping;
            if sleeping {
                log_info!("system sleep registered. Is system sleeping? : true");
            }
            continue;
        }

        if state.lock().unwrap().is_sys_sleeping {
            log_info!("system sleeping");
            continue;
        }

        match move_and_check(move_pixel) {
            Some(true) => {
                let mut state = state.lock().unwrap();
                state.last_mouse_moved_time = go_time_now();
                log_info!(
                    "Is system sleeping? : {} : moved mouse at : {}",
                    state.is_sys_sleeping,
                    state.last_mouse_moved_time
                );
                move_pixel = -move_pixel;
                state.did_not_move_count = 0;
            }
            Some(false) => {
                let mut state = state.lock().unwrap();
                state.did_not_move_count += 1;
                let message = format!(
                    "Mouse pointer cannot be moved at {}. Last moved at {}. Happened {} times. \
                     (Only notifies once every 24 hours.) See README for details.",
                    go_time_now(),
                    state.last_mouse_moved_time,
                    state.did_not_move_count
                );
                log_error!("{message}");
                if !macos::is_process_trusted() {
                    log_error!(
                        "amm is not trusted for accessibility, which is why the pointer will not move"
                    );
                }

                let due = state
                    .last_alert
                    .is_none_or(|alerted| alerted.elapsed() > ALERT_COOLDOWN);
                if state.did_not_move_count >= FAILURES_BEFORE_ALERT && due {
                    state.last_alert = Some(Instant::now());
                    drop(state);
                    std::thread::spawn(move || {
                        macos::alert("Error with Automatic Mouse Mover", &message, "Ok", "Cancel")
                    });
                }
            }
            None => {
                log_error!(
                    "timeout happened after {}ms while trying to move mouse",
                    MOVE_TIMEOUT.as_millis()
                );
            }
        }
    }

    log_info!("stopping mouse mover");
}

/// Nudge the pointer and read the position back to see whether it actually
/// went anywhere. Without Accessibility permission the posted event is dropped
/// and the pointer stays put, which is exactly the case worth reporting.
///
/// Returns `None` if the attempt did not finish within [`MOVE_TIMEOUT`].
fn move_and_check(move_pixel: i32) -> Option<bool> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let current = macos::mouse_position();
        macos::move_mouse(current.x + move_pixel, current.y + move_pixel);
        let moved = macos::mouse_position();
        let _ = tx.send(moved != current);
    });

    match rx.recv_timeout(MOVE_TIMEOUT) {
        Ok(moved) => Some(moved),
        Err(RecvTimeoutError::Timeout) => None,
        Err(RecvTimeoutError::Disconnected) => Some(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn spawn_run(
        move_and_check: impl Fn(i32) -> Option<bool> + Send + 'static,
    ) -> (Arc<Mutex<State>>, std::sync::mpsc::Sender<Heartbeat>) {
        let state = Arc::new(Mutex::new(State::default()));
        state.lock().unwrap().is_app_running = true;
        let (tx, rx) = channel();
        let thread_state = Arc::clone(&state);
        std::thread::spawn(move || run(thread_state, rx, move_and_check));
        (state, tx)
    }

    fn settle() {
        std::thread::sleep(Duration::from_millis(200));
    }

    fn heartbeat(kinds: &[activity::Type]) -> Heartbeat {
        let mut activity_map = std::collections::BTreeMap::new();
        for kind in kinds {
            activity_map.insert(*kind, vec![Instant::now()]);
        }
        Heartbeat {
            was_any_activity: !kinds.is_empty(),
            activity_map,
        }
    }

    #[test]
    fn moves_the_mouse_when_nothing_happened() {
        let (state, tx) = spawn_run(|_| Some(true));

        assert_eq!(state.lock().unwrap().last_mouse_moved_time, NEVER);
        tx.send(heartbeat(&[])).unwrap();
        settle();

        let state = state.lock().unwrap();
        assert_ne!(state.last_mouse_moved_time, NEVER);
        assert_eq!(state.did_not_move_count, 0);
    }

    #[test]
    fn counts_failures_when_the_mouse_will_not_move() {
        let (state, tx) = spawn_run(|_| Some(false));

        tx.send(heartbeat(&[])).unwrap();
        settle();

        let state = state.lock().unwrap();
        assert_eq!(state.last_mouse_moved_time, NEVER);
        assert_eq!(state.did_not_move_count, 1);
    }

    #[test]
    fn leaves_the_mouse_alone_when_there_was_activity() {
        let (state, tx) = spawn_run(|_| panic!("should not have tried to move the mouse"));

        tx.send(heartbeat(&[activity::Type::MouseClick])).unwrap();
        settle();

        assert_eq!(state.lock().unwrap().last_mouse_moved_time, NEVER);
    }

    #[test]
    fn does_not_move_the_mouse_while_the_machine_sleeps() {
        let (state, tx) = spawn_run(|_| Some(true));

        tx.send(heartbeat(&[activity::Type::MachineSleep])).unwrap();
        settle();
        assert!(state.lock().unwrap().is_sys_sleeping);

        // An idle heartbeat during sleep must not wake anything up.
        tx.send(heartbeat(&[])).unwrap();
        settle();
        assert_eq!(state.lock().unwrap().last_mouse_moved_time, NEVER);

        tx.send(heartbeat(&[activity::Type::MachineWake])).unwrap();
        settle();
        assert!(!state.lock().unwrap().is_sys_sleeping);

        tx.send(heartbeat(&[])).unwrap();
        settle();
        assert_ne!(state.lock().unwrap().last_mouse_moved_time, NEVER);
    }

    #[test]
    fn alternates_direction_after_every_successful_move() {
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        let (pixels_tx, pixels_rx) = channel();
        let (_state, tx) = spawn_run(move |pixels| {
            CALLS.fetch_add(1, Ordering::SeqCst);
            pixels_tx.send(pixels).unwrap();
            Some(true)
        });

        for _ in 0..3 {
            tx.send(heartbeat(&[])).unwrap();
        }
        settle();

        let pixels: Vec<i32> = pixels_rx.try_iter().collect();
        assert_eq!(pixels, vec![MOVE_PIXELS, -MOVE_PIXELS, MOVE_PIXELS]);
    }

    #[test]
    fn a_failed_move_does_not_flip_the_direction() {
        let (pixels_tx, pixels_rx) = channel();
        let (_state, tx) = spawn_run(move |pixels| {
            pixels_tx.send(pixels).unwrap();
            Some(false)
        });

        for _ in 0..2 {
            tx.send(heartbeat(&[])).unwrap();
        }
        settle();

        let pixels: Vec<i32> = pixels_rx.try_iter().collect();
        assert_eq!(pixels, vec![MOVE_PIXELS, MOVE_PIXELS]);
    }

    /// Exercises the real move against the real pointer, which needs
    /// Accessibility permission and visibly twitches the cursor — so it is opt
    /// in: `cargo test -- --ignored move_and_check`.
    #[test]
    #[ignore = "moves the actual mouse pointer"]
    fn the_real_move_and_check_moves_the_pointer() {
        let before = macos::mouse_position();
        assert_eq!(move_and_check(MOVE_PIXELS), Some(true));
        let after = macos::mouse_position();
        assert_eq!(
            (after.x - before.x, after.y - before.y),
            (MOVE_PIXELS, MOVE_PIXELS)
        );
        macos::move_mouse(before.x, before.y);
    }

    #[test]
    fn start_and_quit_are_idempotent() {
        let mut mover = MouseMover::new();
        assert!(!mover.is_running());

        mover.start();
        assert!(mover.is_running());
        mover.start();
        assert!(mover.is_running());

        mover.quit();
        assert!(!mover.is_running());
        mover.quit();
        assert!(!mover.is_running());

        // ...and it can be started again afterwards.
        mover.start();
        assert!(mover.is_running());
        mover.quit();
    }
}
