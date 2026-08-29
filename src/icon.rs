//! The menu bar icon, carried over from the Go version byte for byte.

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_app_kit::NSImage;
use objc2_foundation::{NSData, NSSize};

/// The size the Go version's tray library gave the icon.
const ICON_SIZE: f64 = 16.0;

const PNG: &[u8] = include_bytes!("../assets/icon.png");

pub fn image() -> Retained<NSImage> {
    let data = NSData::with_bytes(PNG);
    let image =
        NSImage::initWithData(NSImage::alloc(), &data).expect("embedded icon should be readable");
    image.setSize(NSSize::new(ICON_SIZE, ICON_SIZE));
    image
}
