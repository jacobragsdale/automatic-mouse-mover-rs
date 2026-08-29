//! The activity vocabulary shared by the tracker and its handlers.

use std::time::Instant;

/// The kinds of activity the tracker can report.
///
/// `MouseCursorMovement`, `MouseClick` and `ScreenChange` are polled once per
/// worker tick; `MachineSleep` and `MachineWake` are pushed by the workspace
/// notification observer.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Type {
    MouseCursorMovement,
    MouseClick,
    ScreenChange,
    MachineSleep,
    MachineWake,
}

impl Type {
    pub fn name(self) -> &'static str {
        match self {
            Type::MouseCursorMovement => "cursor-move",
            Type::MouseClick => "mouse-click",
            Type::ScreenChange => "screen-change",
            Type::MachineSleep => "machine-sleep",
            Type::MachineWake => "machine-wake",
        }
    }
}

/// State of the machine as a whole, passed to handlers so they can skip work
/// while the machine is asleep, and updated by handlers that observe a change.
#[derive(Clone, Copy, Default, Debug)]
pub struct SystemState {
    pub is_system_sleep: bool,
}

/// One reported activity, optionally carrying a new system state.
pub struct Instance {
    pub kind: Type,
    pub state: Option<SystemState>,
    pub at: Instant,
}

impl Instance {
    pub fn new(kind: Type) -> Self {
        Self {
            kind,
            state: None,
            at: Instant::now(),
        }
    }

    pub fn with_state(kind: Type, state: SystemState) -> Self {
        Self {
            kind,
            state: Some(state),
            at: Instant::now(),
        }
    }
}
