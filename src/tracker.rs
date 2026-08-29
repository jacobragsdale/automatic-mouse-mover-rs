//! Watches the machine for signs of a human being at it.
//!
//! Two clocks run side by side. The *worker* clock ticks every
//! `worker_interval` and asks every handler whether anything happened; the
//! *heartbeat* clock ticks every `heartbeat_interval` and reports what the
//! handlers found since the previous heartbeat. The worker clock is offset a
//! hair early so a check always lands just before the heartbeat that reports it.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::activity::{self, SystemState};
use crate::handlers;

const PRE_HEARTBEAT: Duration = Duration::from_millis(100);

const MIN_HEARTBEAT_INTERVAL: u64 = 60;
const MAX_HEARTBEAT_INTERVAL: u64 = 300;
const DEFAULT_HEARTBEAT_INTERVAL: u64 = 60;

const MIN_WORKER_INTERVAL: u64 = 4;
const MAX_WORKER_INTERVAL: u64 = MIN_HEARTBEAT_INTERVAL;
const DEFAULT_WORKER_INTERVAL: u64 = MIN_HEARTBEAT_INTERVAL;

/// What the tracker reports once per heartbeat interval.
pub struct Heartbeat {
    pub was_any_activity: bool,
    pub activity_map: BTreeMap<activity::Type, Vec<Instant>>,
}

enum Message {
    Activity(activity::Instance),
    Quit,
}

/// Where the machine sleep/wake observer posts to, for as long as a tracker is
/// running. Sleep and wake are pushed by AppKit rather than polled, so they
/// arrive from outside the handler set.
static SLEEP_SINK: Mutex<Option<Sender<Message>>> = Mutex::new(None);

/// Report that the machine went to sleep or woke up. Called from the main
/// thread by the workspace notification observer; a no-op when stopped.
pub fn report_machine_sleep(is_sleeping: bool) {
    let kind = if is_sleeping {
        activity::Type::MachineSleep
    } else {
        activity::Type::MachineWake
    };
    let state = SystemState {
        is_system_sleep: is_sleeping,
    };
    if let Some(sink) = SLEEP_SINK.lock().unwrap().as_ref() {
        let _ = sink.send(Message::Activity(activity::Instance::with_state(
            kind, state,
        )));
    }
}

pub struct Tracker {
    pub heartbeat_interval: u64,
    pub worker_interval: u64,
}

/// Handle to a running tracker; dropping it does not stop the tracker, `quit` does.
pub struct Handle {
    quit_tx: Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl Handle {
    /// Stop the tracker and wait for it and its handlers to finish.
    pub fn quit(&mut self) {
        let _ = self.quit_tx.send(Message::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Tracker {
    /// Start tracking. The returned receiver yields one heartbeat per interval
    /// and closes once the tracker has stopped.
    pub fn start(&self) -> (Receiver<Heartbeat>, Handle) {
        let (heartbeat_interval, worker_interval) = self.validated_intervals();
        let (heartbeat_tx, heartbeat_rx) = channel::<Heartbeat>();
        let (message_tx, message_rx) = channel::<Message>();

        *SLEEP_SINK.lock().unwrap() = Some(message_tx.clone());

        let activity_tx = {
            let message_tx = message_tx.clone();
            let (activity_tx, activity_rx) = channel::<activity::Instance>();
            // Handlers speak in activities; forward them onto the tracker's
            // single inbox so the loop has one thing to wait on.
            std::thread::spawn(move || {
                for reported in activity_rx {
                    if message_tx.send(Message::Activity(reported)).is_err() {
                        return;
                    }
                }
            });
            activity_tx
        };

        let thread = std::thread::spawn(move || {
            let mut handlers = vec![
                handlers::mouse_click_handler(activity_tx.clone()),
                handlers::mouse_cursor_handler(activity_tx.clone()),
                handlers::screen_change_handler(activity_tx),
            ];

            let mut state = SystemState::default();
            let mut activity_map: BTreeMap<activity::Type, Vec<Instant>> = BTreeMap::new();

            let worker_period = worker_interval - PRE_HEARTBEAT;
            let mut next_worker = Instant::now() + worker_period;
            let mut next_heartbeat = Instant::now() + heartbeat_interval;

            loop {
                let deadline = next_worker.min(next_heartbeat);
                let wait = deadline.saturating_duration_since(Instant::now());

                match message_rx.recv_timeout(wait) {
                    Ok(Message::Activity(reported)) => {
                        if let Some(new_state) = reported.state {
                            state = new_state;
                        }
                        activity_map
                            .entry(reported.kind)
                            .or_default()
                            .push(reported.at);
                    }
                    Ok(Message::Quit) | Err(RecvTimeoutError::Disconnected) => {
                        log_info!("stopping activity tracker");
                        for handler in &mut handlers {
                            handler.close();
                            log_info!("stopping {} handler", handler.kind().name());
                        }
                        *SLEEP_SINK.lock().unwrap() = None;
                        return;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }

                let now = Instant::now();

                if now >= next_worker {
                    for handler in &handlers {
                        handler.trigger(state);
                    }
                    next_worker = advance(next_worker, worker_period, now);
                }

                if now >= next_heartbeat {
                    let heartbeat = Heartbeat {
                        was_any_activity: !activity_map.is_empty(),
                        activity_map: std::mem::take(&mut activity_map),
                    };
                    if heartbeat_tx.send(heartbeat).is_err() {
                        // Nobody is listening any more.
                        for handler in &mut handlers {
                            handler.close();
                        }
                        *SLEEP_SINK.lock().unwrap() = None;
                        return;
                    }
                    next_heartbeat = advance(next_heartbeat, heartbeat_interval, now);
                }
            }
        });

        (
            heartbeat_rx,
            Handle {
                quit_tx: message_tx,
                thread: Some(thread),
            },
        )
    }

    fn validated_intervals(&self) -> (Duration, Duration) {
        let heartbeat = if (MIN_HEARTBEAT_INTERVAL..=MAX_HEARTBEAT_INTERVAL)
            .contains(&self.heartbeat_interval)
        {
            self.heartbeat_interval
        } else {
            DEFAULT_HEARTBEAT_INTERVAL
        };
        let worker = if (MIN_WORKER_INTERVAL..=MAX_WORKER_INTERVAL).contains(&self.worker_interval)
        {
            self.worker_interval
        } else {
            DEFAULT_WORKER_INTERVAL
        };
        (Duration::from_secs(heartbeat), Duration::from_secs(worker))
    }
}

/// Move a tick deadline forward by whole periods until it is in the future, so
/// a slow tick shifts the schedule rather than firing repeatedly to catch up.
fn advance(deadline: Instant, period: Duration, now: Instant) -> Instant {
    let mut next = deadline + period;
    while next <= now {
        next += period;
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intervals_outside_the_supported_range_fall_back_to_the_defaults() {
        let sane = Tracker {
            heartbeat_interval: 120,
            worker_interval: 10,
        };
        assert_eq!(
            sane.validated_intervals(),
            (Duration::from_secs(120), Duration::from_secs(10))
        );

        let silly = Tracker {
            heartbeat_interval: 1,
            worker_interval: 900,
        };
        assert_eq!(
            silly.validated_intervals(),
            (
                Duration::from_secs(DEFAULT_HEARTBEAT_INTERVAL),
                Duration::from_secs(DEFAULT_WORKER_INTERVAL)
            )
        );
    }

    #[test]
    fn a_missed_tick_shifts_the_schedule_rather_than_firing_repeatedly() {
        let start = Instant::now();
        let period = Duration::from_secs(10);

        assert_eq!(advance(start, period, start), start + period);
        // Three periods late: the next deadline is the first one still ahead.
        let now = start + Duration::from_secs(35);
        assert_eq!(advance(start, period, now), start + Duration::from_secs(40));
    }

    #[test]
    fn reports_activity_and_stops_cleanly() {
        let tracker = Tracker {
            heartbeat_interval: 60,
            worker_interval: 10,
        };
        let (heartbeats, mut handle) = tracker.start();

        // The sleep observer's route into the running tracker.
        report_machine_sleep(true);
        std::thread::sleep(Duration::from_millis(100));

        handle.quit();
        assert!(SLEEP_SINK.lock().unwrap().is_none());
        // Quitting closes the heartbeat channel.
        assert!(heartbeats.recv().is_err());
    }
}
