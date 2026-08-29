//! Automatic Mouse Mover — a menu bar app that keeps the machine awake by
//! nudging the mouse pointer, but only while nobody is using it.
//!
//! A Rust port of https://github.com/prashantgupta24/automatic-mouse-mover.

#[macro_use]
mod logging;

mod activity;
mod handlers;
mod icon;
mod macos;
mod mousemover;
mod tracker;

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSMenu, NSMenuItem, NSStatusBar,
    NSVariableStatusItemLength, NSWorkspace, NSWorkspaceDidWakeNotification,
    NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{MainThreadMarker, NSObject, NSObjectProtocol, NSString};

use mousemover::MouseMover;

const VERSION: &str = env!("CARGO_PKG_VERSION");

struct Ivars {
    start_item: Retained<NSMenuItem>,
    stop_item: Retained<NSMenuItem>,
    mover: RefCell<MouseMover>,
}

define_class!(
    // SAFETY:
    // - NSObject has no subclassing requirements.
    // - `Delegate` does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AmmDelegate"]
    #[ivars = Ivars]
    struct Delegate;

    impl Delegate {
        #[unsafe(method(startClicked:))]
        fn start_clicked(&self, _sender: Option<&AnyObject>) {
            log_info!("starting the app");
            self.ivars().mover.borrow_mut().start();
            self.ivars().start_item.setEnabled(false);
            self.ivars().stop_item.setEnabled(true);
        }

        #[unsafe(method(stopClicked:))]
        fn stop_clicked(&self, _sender: Option<&AnyObject>) {
            log_info!("stopping the app");
            self.ivars().start_item.setEnabled(true);
            self.ivars().stop_item.setEnabled(false);
            self.ivars().mover.borrow_mut().quit();
        }

        #[unsafe(method(quitClicked:))]
        fn quit_clicked(&self, _sender: Option<&AnyObject>) {
            log_info!("Requesting quit");
            self.ivars().mover.borrow_mut().quit();
            log_info!("Finished quitting");
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }

        #[unsafe(method(machineWillSleep:))]
        fn machine_will_sleep(&self, _notification: Option<&AnyObject>) {
            tracker::report_machine_sleep(true);
        }

        #[unsafe(method(machineDidWake:))]
        fn machine_did_wake(&self, _notification: Option<&AnyObject>) {
            tracker::report_machine_sleep(false);
        }
    }

    unsafe impl NSObjectProtocol for Delegate {}
);

impl Delegate {
    fn new(mtm: MainThreadMarker, ivars: Ivars) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ivars);
        unsafe { msg_send![super(this), init] }
    }
}

fn menu_item(mtm: MainThreadMarker, title: &str, action: Sel) -> Retained<NSMenuItem> {
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(action),
            &NSString::new(),
        )
    }
}

fn main() {
    let mtm = MainThreadMarker::new().expect("main() runs on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    // A menu bar app: no Dock icon, no main menu.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let status_item =
        NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = status_item.button(mtm) {
        button.setImage(Some(&icon::image()));
    }

    let start = menu_item(mtm, "Start", sel!(startClicked:));
    let stop = menu_item(mtm, "Stop", sel!(stopClicked:));
    let quit = menu_item(mtm, "Quit", sel!(quitClicked:));

    let menu = NSMenu::new(mtm);
    // Menu items are enabled and disabled by hand, not by responder lookup.
    menu.setAutoenablesItems(false);
    menu.addItem(&start);
    menu.addItem(&stop);
    menu.addItem(&quit);
    status_item.setMenu(Some(&menu));

    let delegate = Delegate::new(
        mtm,
        Ivars {
            start_item: start.clone(),
            stop_item: stop.clone(),
            mover: RefCell::new(MouseMover::new()),
        },
    );

    let target = Some(&*delegate as &AnyObject);
    for item in [&start, &stop, &quit] {
        unsafe { item.setTarget(target) };
    }

    // Sleep and wake are pushed to us rather than polled; while the machine is
    // asleep there is nothing to keep awake.
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    unsafe {
        center.addObserver_selector_name_object(
            &delegate,
            sel!(machineWillSleep:),
            Some(NSWorkspaceWillSleepNotification),
            None,
        );
        center.addObserver_selector_name_object(
            &delegate,
            sel!(machineDidWake:),
            Some(NSWorkspaceDidWakeNotification),
            None,
        );
    }

    log_info!("automatic-mouse-mover v{VERSION} starting");

    // Ask on every launch until it is granted: an app that has never asked is
    // not listed under Privacy & Security at all, so there would be nothing for
    // the user to switch on, and every mouse event we post would be dropped.
    if macos::request_accessibility_access() {
        log_info!("accessibility access granted");
    } else {
        log_error!(
            "no accessibility access: amm cannot move the mouse until it is allowed under \
             System Settings > Privacy & Security > Accessibility"
        );
    }

    delegate.ivars().mover.borrow_mut().start();
    start.setEnabled(false);
    stop.setEnabled(true);

    app.run();
}
