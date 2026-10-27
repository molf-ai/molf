//! The icon as an `NSStatusItem` (TR1, TR7), through `objc2-app-kit`, which
//! GPUI already brings. AppKit wants the main thread for all of it and the
//! process's main thread for its run loop, so the list is followed on a
//! thread of its own and every change is handed to the main queue.
//!
//! What the spike (`research/macos-tray`) found and this leans on: a helper
//! started after `fork`/`setsid` by a daemon of the console user reaches the
//! WindowServer and its item lands on the bar; on macOS 26 the item is
//! drawn by Control Center, so `button.window` proves nothing — the proof
//! is the layer-25 window that appears in Control Center's name. And orca's
//! hazard: touching the item from inside an AppKit callout can hang the
//! main thread on macOS 26, so every mutation here comes from a block on
//! the main queue, never from an action method.

use std::{cell::RefCell, sync::Arc, sync::mpsc::Receiver};

use dispatch2::DispatchQueue;
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSApplicationTerminateReply, NSColor, NSImage,
    NSMenu, NSMenuItem, NSStatusBar, NSStatusBarButton, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSData, NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::CALayer;

use super::{Actions, Icon, Message, Summary, follow};
use crate::t;

/// The application icon as a template image — black on transparent, 36 px
/// for 18 pt, so it is sharp on a Retina bar and takes the bar's colour in
/// light and dark alike (`crates/molf/assets/tray-macos.png`, cut from
/// `assets/icon/molf.png` by luminance; recut it when that changes).
const TEMPLATE: &[u8] = include_bytes!("../../assets/tray-macos.png");
const POINTS: f64 = 18.0;

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements; `Target` holds an
    // `Arc` and does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MolfTrayTarget"]
    #[ivars = Arc<Actions>]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(openWindow:))]
        fn open_window(&self, _sender: Option<&AnyObject>) {
            self.ivars().open_window();
        }

        #[unsafe(method(stopAllSessions:))]
        fn stop_all_sessions(&self, _sender: Option<&AnyObject>) {
            self.ivars().stop_all_sessions();
        }
    }
);

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements; `Delegate` has no
    // ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MolfTrayDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationShouldTerminate:))]
        fn application_should_terminate(&self, _sender: &NSApplication) -> NSApplicationTerminateReply {
            if session_ends() {
                NSApplicationTerminateReply::TerminateNow
            } else {
                tracing::info!("tray: a Quit refused, the daemon runs");
                NSApplicationTerminateReply::TerminateCancel
            }
        }
    }
);

impl Delegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's plain init on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

/// Whether the Quit being handled is the session's end: loginwindow names
/// its reason in the event's `kAEQuitReason` attribute, a Quit from the
/// Dock or a script names none. A refused logout would be molf holding the
/// whole session up — and the daemon goes with the session anyway.
fn session_ends() -> bool {
    const fn code(name: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*name)
    }
    // kAELogOut, kAEReallyLogOut, kAEShowRestartDialog, kAEShowShutdownDialog,
    // kAERestart, kAEShutDown (AERegistry.h).
    const ENDS: [u32; 6] = [code(b"logo"), code(b"rlgo"), code(b"rrst"), code(b"rsdn"), code(b"rest"), code(b"shut")];
    let Some(event) = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent() else { return false };
    // SAFETY: `attributeDescriptorForKeyword:` takes an AEKeyword (a
    // FourCharCode) and returns a descriptor or nil; the typed binding sits
    // behind a feature that would bring all of CoreServices for one call.
    let reason: Option<Retained<NSAppleEventDescriptor>> =
        unsafe { msg_send![&event, attributeDescriptorForKeyword: code(b"why?")] };
    reason.is_some_and(|reason| ENDS.contains(&reason.enumCodeValue()))
}

impl Target {
    fn new(mtm: MainThreadMarker, actions: Arc<Actions>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(actions);
        // SAFETY: NSObject's plain init on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

/// Everything AppKit, owned by the main thread and reached only from it.
struct Shown {
    bar: Retained<NSStatusBar>,
    item: Retained<NSStatusItem>,
    button: Retained<NSStatusBarButton>,
    menu: Retained<NSMenu>,
    /// Menu items point at their target weakly; this keeps it alive.
    target: Retained<Target>,
    /// The attention dot (TR5): a layer over the template glyph, so that
    /// the glyph keeps following the bar's colour and the dot keeps its own.
    dot: Retained<CALayer>,
}

thread_local! {
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
}

impl Shown {
    fn new(mtm: MainThreadMarker, actions: Arc<Actions>) -> Option<Self> {
        let bar = NSStatusBar::systemStatusBar();
        let item = bar.statusItemWithLength(NSVariableStatusItemLength);
        let button = item.button(mtm)?;
        let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(TEMPLATE))?;
        image.setSize(NSSize::new(POINTS, POINTS));
        image.setTemplate(true);
        button.setImage(Some(&image));
        button.setToolTip(Some(&NSString::from_str(&t!("tray-title"))));

        let menu = NSMenu::new(mtm);
        // Lines that say rather than do have no action and would be greyed
        // by the menu itself; said explicitly so a translation cannot change it.
        menu.setAutoenablesItems(false);
        item.setMenu(Some(&menu));
        let target = Target::new(mtm, actions);

        button.setWantsLayer(true);
        let dot = CALayer::new();
        let bounds = button.bounds();
        let diameter = (bounds.size.height * 0.4).round();
        dot.setFrame(NSRect::new(
            NSPoint::new(bounds.size.width - diameter - 1.0, 1.0),
            NSSize::new(diameter, diameter),
        ));
        dot.setCornerRadius(diameter / 2.0);
        dot.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(0.96, 0.62, 0.04, 1.0).CGColor()));
        dot.setBorderColor(Some(&NSColor::whiteColor().CGColor()));
        dot.setBorderWidth(1.5);

        Some(Self { bar, item, button, menu, target, dot })
    }

    /// The menu of TR4 for this summary, and the dot of TR5.
    fn apply(&self, summary: Summary, mtm: MainThreadMarker) {
        self.menu.removeAllItems();
        let info = |label: String| {
            let line = NSMenuItem::new(mtm);
            line.setTitle(&NSString::from_str(&label));
            line.setEnabled(false);
            line
        };
        self.menu.addItem(&info(t!("tray-sessions", count = summary.sessions)));
        if summary.waiting > 0 {
            self.menu.addItem(&info(t!("tray-agents-waiting", count = summary.waiting)));
        }
        self.menu.addItem(&NSMenuItem::separatorItem(mtm));
        for (label, action) in
            [(t!("tray-open-window"), sel!(openWindow:)), (t!("tray-stop-all-sessions"), sel!(stopAllSessions:))]
        {
            // SAFETY: the selector names a method `Target` defines above with
            // the `sender` signature AppKit uses, and the target outlives the menu.
            let line = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(&label),
                    Some(action),
                    &NSString::from_str(""),
                )
            };
            unsafe { line.setTarget(Some(&self.target)) };
            line.setEnabled(true);
            self.menu.addItem(&line);
        }
        self.button.setToolTip(Some(&NSString::from_str(&format!(
            "{}\n{}",
            t!("tray-title"),
            t!("tray-sessions", count = summary.sessions)
        ))));

        let shown = self.dot.superlayer().is_some();
        match (summary.attention, shown, self.button.layer()) {
            (true, false, Some(layer)) => layer.addSublayer(&self.dot),
            (false, true, _) => self.dot.removeFromSuperlayer(),
            _ => {}
        }
    }

    fn close(self) {
        self.bar.removeStatusItem(&self.item);
    }
}

/// The main thread's part of the icon, from any thread: each call is a
/// block on the main queue, which is also what keeps the item's mutations
/// out of AppKit's own callouts (orca's hazard, TR7).
struct Handle;

impl Icon for Handle {
    fn show(&self, summary: Summary) {
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("the main queue runs on the main thread");
            SHOWN.with(|shown| {
                if let Some(shown) = shown.borrow().as_ref() {
                    shown.apply(summary, mtm);
                }
            });
        });
    }

    /// The socket closed: the item goes with the process. `NSApplication::run`
    /// does not return; the process ends here, with nothing left to write.
    fn close(self: Box<Self>) {
        DispatchQueue::main().exec_async(|| {
            SHOWN.with(|shown| {
                if let Some(shown) = shown.borrow_mut().take() {
                    shown.close();
                }
            });
            std::process::exit(0);
        });
    }
}

/// Takes the main thread for AppKit; the list is followed elsewhere.
pub fn run(actions: Arc<Actions>, messages: Receiver<Message>) -> i32 {
    let Some(mtm) = MainThreadMarker::new() else {
        tracing::warn!("tray: not on the main thread");
        return 0;
    };
    let app = NSApplication::sharedApplication(mtm);
    // No Dock icon, no menu bar of its own: the item is all there is.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    // The application holds its delegate weakly; this one lives as long as
    // the process, which ends in `exit`.
    let delegate = Delegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    std::mem::forget(delegate);
    let Some(shown) = Shown::new(mtm, actions) else {
        tracing::warn!("tray: not shown: the status bar gave no button or the icon did not decode");
        return 0;
    };
    SHOWN.with(|slot| *slot.borrow_mut() = Some(shown));
    tracing::info!("tray: status item made");
    let followed =
        std::thread::Builder::new().name("tray-list".into()).spawn(move || follow(messages, Box::new(Handle)));
    if let Err(error) = followed {
        tracing::warn!("tray: list thread not started: {error}");
        return 1;
    }
    app.run();
    0
}
