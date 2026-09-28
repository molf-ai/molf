//! The few things only AppKit can say for the app as a whole: the About
//! panel, the Help menu's search field, bringing every window forward, the
//! Dock icon's badge.

use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSBundle, NSString};

fn app() -> Option<objc2::rc::Retained<NSApplication>> {
    MainThreadMarker::new().map(NSApplication::sharedApplication)
}

/// Started from `molf.app`, not as a bare binary: what the notification
/// center, the microphone permission and the Dock need.
pub fn in_bundle() -> bool {
    NSBundle::mainBundle().bundleIdentifier().is_some()
}

pub fn about() {
    if let Some(app) = app() {
        app.orderFrontStandardAboutPanel(None);
        app.activate();
    }
}

pub fn bring_all_to_front() {
    if let Some(app) = app() {
        app.arrangeInFront(None);
    }
}

/// The last menu of the bar as the Help menu, so that macOS puts its search
/// field there, which finds any command of the bar by name.
pub fn adopt_help_menu() {
    let Some(app) = app() else { return };
    let Some(bar) = app.mainMenu() else { return };
    let count = bar.numberOfItems();
    if let Some(help) = (count > 0).then(|| bar.itemAtIndex(count - 1)).flatten().and_then(|item| item.submenu()) {
        app.setHelpMenu(Some(&help));
    }
}

/// How many sessions need the person, on the Dock icon; nothing at zero.
pub fn badge(count: usize) {
    let Some(app) = app() else { return };
    let label = (count > 0).then(|| NSString::from_str(&count.to_string()));
    app.dockTile().setBadgeLabel(label.as_deref());
}
