//! Minimal stand-in for the logrus text formatter the Go app used
//! (`logrus.TextFormatter{FullTimestamp: true}`), writing to stderr.

use std::io::Write;

/// `2026-08-29 01:15:00.123456789 -0700` — Go's default `time.Time` rendering,
/// used inside the "cannot be moved" message just like the original.
pub fn go_time_now() -> String {
    chrono::Local::now()
        .format("%Y-%m-%d %H:%M:%S%.9f %z")
        .to_string()
}

fn log(level: &str, msg: &str) {
    let ts = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%:z");
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "{level}[{ts}] {msg}");
}

pub fn info(msg: &str) {
    log("INFO", msg);
}

pub fn error(msg: &str) {
    log("ERRO", msg);
}

macro_rules! log_info {
    ($($arg:tt)*) => { $crate::logging::info(&format!($($arg)*)) };
}

macro_rules! log_error {
    ($($arg:tt)*) => { $crate::logging::error(&format!($($arg)*)) };
}
