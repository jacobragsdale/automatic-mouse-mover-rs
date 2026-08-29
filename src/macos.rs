//! The macOS primitives the Go version got from `robotgo` and
//! `mac-sleep-notifier`, reimplemented directly against the system frameworks.

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2_app_kit::NSWorkspace;
use objc2_application_services::{
    AXError, AXIsProcessTrusted, AXIsProcessTrustedWithOptions, AXUIElement,
    kAXTrustedCheckOptionPrompt,
};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, CFType, CGPoint};
use objc2_core_graphics::{
    CGEvent, CGEventSource, CGEventSourceStateID, CGEventTapLocation, CGEventType, CGMouseButton,
};

/// A mouse position in global screen coordinates.
///
/// `robotgo.GetMousePos` truncates to `int32`, so we do too — the app compares
/// successive positions for equality and sub-pixel jitter should not count as
/// user activity.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Position {
    pub x: i32,
    pub y: i32,
}

/// Equivalent of `robotgo.GetMousePos`: `CGEventCreate(NULL)` + `CGEventGetLocation`.
pub fn mouse_position() -> Position {
    let point = CGEvent::new(None)
        .map(|event| CGEvent::location(Some(&event)))
        .unwrap_or(CGPoint::new(0.0, 0.0));
    Position {
        x: point.x as i32,
        y: point.y as i32,
    }
}

/// Equivalent of `robotgo.Move`: post a real `kCGEventMouseMoved` to the session
/// tap. Warping the cursor instead would move the pointer without resetting the
/// system idle timer, which is the whole point of the app — so it has to be a
/// posted event, and that is what needs Accessibility permission.
pub fn move_mouse(x: i32, y: i32) {
    let Some(event) = CGEvent::new_mouse_event(
        None,
        CGEventType::MouseMoved,
        CGPoint::new(x as f64, y as f64),
        CGMouseButton::Left,
    ) else {
        return;
    };
    CGEvent::post(CGEventTapLocation::SessionEventTap, Some(&event));
}

/// Seconds since the last left mouse button press anywhere in the session.
pub fn seconds_since_last_left_click() -> f64 {
    CGEventSource::seconds_since_last_event_type(
        CGEventSourceStateID::CombinedSessionState,
        CGEventType::LeftMouseDown,
    )
}

/// Whether macOS currently allows us to control the machine.
pub fn is_process_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Ask for Accessibility access, showing the system's "would like to control
/// this computer" prompt if we do not already have it.
///
/// This is not merely a courtesy: an app that has never asked does not appear
/// under Privacy & Security > Accessibility at all, so there is nothing for the
/// user to switch on. Without it every posted mouse event is silently dropped.
pub fn request_accessibility_access() -> bool {
    let options = CFDictionary::<CFType, CFType>::from_slices(
        &[unsafe { kAXTrustedCheckOptionPrompt }.as_ref()],
        &[CFBoolean::new(true).as_ref()],
    );
    unsafe { AXIsProcessTrustedWithOptions(Some(options.as_ref())) }
}

/// AX messages should not stall the handler thread; the Go version wrapped every
/// check in a 100ms timeout, and this is the same budget applied at the source.
const AX_MESSAGING_TIMEOUT: f32 = 0.1;

/// Equivalent of `robotgo.GetTitle()`: the title of the focused window of the
/// frontmost application, read through the Accessibility API.
///
/// Returns an empty string when the title cannot be read (most commonly because
/// Accessibility access has not been granted). The Go version returned a fixed
/// placeholder string in that case; either way the value simply never changes,
/// so no screen-change activity is ever reported.
pub fn frontmost_window_title() -> String {
    let Some(app) = NSWorkspace::sharedWorkspace().frontmostApplication() else {
        return String::new();
    };
    let pid = app.processIdentifier();

    let element = unsafe { AXUIElement::new_application(pid) };
    unsafe { element.set_messaging_timeout(AX_MESSAGING_TIMEOUT) };

    let Some(window) = copy_attribute(&element, "AXFocusedWindow") else {
        return String::new();
    };
    let Some(window) = window.downcast_ref::<AXUIElement>() else {
        return String::new();
    };
    let Some(title) = copy_attribute(window, "AXTitle") else {
        return String::new();
    };
    title
        .downcast_ref::<CFString>()
        .map(|title| title.to_string())
        .unwrap_or_default()
}

fn copy_attribute(element: &AXUIElement, attribute: &str) -> Option<CFRetained<CFType>> {
    let attribute = CFString::from_str(attribute);
    let mut value: *const CFType = ptr::null();
    let err = unsafe {
        element.copy_attribute_value(
            &attribute,
            NonNull::from(&mut value).cast::<*const CFType>(),
        )
    };
    if err != AXError::Success || value.is_null() {
        return None;
    }
    // `AXUIElementCopyAttributeValue` follows the create rule.
    Some(unsafe { CFRetained::from_raw(NonNull::new_unchecked(value.cast_mut())) })
}

const K_CF_USER_NOTIFICATION_NOTE_ALERT_LEVEL: u32 = 1;

unsafe extern "C-unwind" {
    fn CFUserNotificationDisplayAlert(
        timeout: f64,
        flags: u32,
        icon_url: *const c_void,
        sound_url: *const c_void,
        localization_url: *const c_void,
        alert_header: *const CFString,
        alert_message: *const CFString,
        default_button_title: *const CFString,
        alternate_button_title: *const CFString,
        other_button_title: *const CFString,
        response_flags: *mut u32,
    ) -> i32;
}

/// Equivalent of `robotgo.Alert`. Blocks until the alert is dismissed, so callers
/// run it off the main thread — the Go version called it from a goroutine and
/// kept the menu responsive while the alert was up.
pub fn alert(title: &str, message: &str, default_button: &str, cancel_button: &str) {
    let title = CFString::from_str(title);
    let message = CFString::from_str(message);
    let default_button = CFString::from_str(default_button);
    let cancel_button = CFString::from_str(cancel_button);
    let mut response_flags: u32 = 0;

    unsafe {
        CFUserNotificationDisplayAlert(
            0.0,
            K_CF_USER_NOTIFICATION_NOTE_ALERT_LEVEL,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            &*title,
            &*message,
            &*default_button,
            &*cancel_button,
            ptr::null(),
            &mut response_flags,
        );
    }
}
