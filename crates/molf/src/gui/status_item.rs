//! The menu bar extra (TR7): the app's own status item, alive while molf
//! runs, windows or not. The glyph carries the count of sessions that need
//! the person, the menu lists them by name with what they wait for, then
//! the ones at work, then what the app can do.
//!
//! AppKit calls in on the main thread, where GPUI runs too, but inside its
//! own callouts: a pick goes to GPUI over a channel, and every change to the
//! item is a block on the main queue — touching an `NSStatusItem` from inside
//! an AppKit callout can hang the main thread on macOS 26 (orca's hazard).
//! The menu is filled when it opens, so "4 min ago" is always now.

use std::{cell::RefCell, path::PathBuf};

use dispatch2::DispatchQueue;
use futures::{StreamExt as _, channel::mpsc};
use gpui::App;
use molf_proto::{SessionId, SessionInfo};
use objc2::{
    AnyThread as _, DefinedClass, MainThreadMarker, MainThreadOnly, class, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol, Sel},
    sel,
};
use objc2_app_kit::{
    NSCellImagePosition, NSColor, NSControlStateValueOn, NSImage, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar,
    NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSArray, NSData, NSSize, NSString};

use super::{mac, shell::later, status};
use crate::t;

/// The application icon as a template image — black on transparent, 36 px
/// for 18 pt, so it is sharp on a Retina bar and takes the bar's colour in
/// light and dark alike (`crates/molf/assets/tray-macos.png`, cut from
/// `assets/icon/molf.png` by luminance; recut it when that changes).
const TEMPLATE: &[u8] = include_bytes!("../../assets/tray-macos.png");
const POINTS: f64 = 18.0;

enum Pick {
    Session(SessionId),
    Open,
    Pair,
    Settings,
    StopDaemon,
    Quit,
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements; `Target` holds a
    // sender and does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MolfStatusItemTarget"]
    #[ivars = mpsc::UnboundedSender<Pick>]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSMenuDelegate for Target {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            fill(menu, self);
        }
    }

    impl Target {
        #[unsafe(method(showSession:))]
        fn show_session(&self, sender: Option<&NSMenuItem>) {
            if let Some(item) = sender {
                self.pick(Pick::Session(SessionId(item.tag() as u64)));
            }
        }

        #[unsafe(method(open:))]
        fn open(&self, _sender: Option<&AnyObject>) {
            self.pick(Pick::Open);
        }

        #[unsafe(method(pair:))]
        fn pair(&self, _sender: Option<&AnyObject>) {
            self.pick(Pick::Pair);
        }

        #[unsafe(method(settings:))]
        fn settings(&self, _sender: Option<&AnyObject>) {
            self.pick(Pick::Settings);
        }

        #[unsafe(method(stopDaemon:))]
        fn stop_daemon(&self, _sender: Option<&AnyObject>) {
            self.pick(Pick::StopDaemon);
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            self.pick(Pick::Quit);
        }
    }
);

impl Target {
    fn new(mtm: MainThreadMarker, sender: mpsc::UnboundedSender<Pick>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(sender);
        // SAFETY: NSObject's plain init on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }

    fn pick(&self, pick: Pick) {
        let _ = self.ivars().unbounded_send(pick);
    }
}

/// What the menu is filled from when it opens.
#[derive(Default)]
struct Latest {
    sessions: Vec<SessionInfo>,
    home: Option<PathBuf>,
}

struct Item {
    item: Retained<NSStatusItem>,
    /// Menu items and the menu point at their target weakly; this keeps it.
    _target: Retained<Target>,
}

thread_local! {
    static ITEM: RefCell<Option<Item>> = const { RefCell::new(None) };
    static LATEST: RefCell<Latest> = RefCell::new(Latest::default());
}

pub fn start(cx: &mut App) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let (sender, mut picks) = mpsc::unbounded();
    let Some(item) = make(mtm, sender) else {
        tracing::warn!("menu bar extra not shown: the status bar gave no button or the icon did not decode");
        return;
    };
    ITEM.with(|slot| *slot.borrow_mut() = Some(item));
    cx.spawn(async move |cx| {
        while let Some(pick) = picks.next().await {
            cx.update(|cx| act(pick, cx));
        }
    })
    .detach();

    let shell = super::shell::shell(cx);
    let mut shown = None;
    let mut visible = true;
    cx.observe(&shell, move |shell, cx| {
        let shell = shell.read(cx);
        // Background › Show in menu bar: `tray` in daemon.json (TR1).
        let wanted = shell.daemon_settings().tray;
        if wanted != visible {
            visible = wanted;
            DispatchQueue::main().exec_async(move || set_visible(wanted));
        }
        let count = shell.sessions().iter().filter(|info| status::needs_you(info)).count();
        LATEST.with(|latest| {
            *latest.borrow_mut() = Latest { sessions: shell.sessions().to_vec(), home: shell.dirs().home.clone() }
        });
        if shown != Some(count) {
            shown = Some(count);
            DispatchQueue::main().exec_async(move || show_count(count));
        }
    })
    .detach();
}

fn act(pick: Pick, cx: &mut App) {
    match pick {
        Pick::Session(session) => later(cx, move |shell, cx| shell.open_from_note(session, cx)),
        Pick::Open => later(cx, |shell, cx| shell.show_windows(cx)),
        Pick::Pair => later(cx, |shell, cx| shell.pair_phone(cx)),
        Pick::Settings => super::settings::open(cx),
        Pick::StopDaemon => later(cx, |shell, cx| shell.quit_and_stop(cx)),
        Pick::Quit => later(cx, |shell, cx| shell.quit(cx)),
    }
}

fn make(mtm: MainThreadMarker, sender: mpsc::UnboundedSender<Pick>) -> Option<Item> {
    let bar = NSStatusBar::systemStatusBar();
    let item = bar.statusItemWithLength(NSVariableStatusItemLength);
    let button = item.button(mtm)?;
    let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(TEMPLATE))?;
    image.setSize(NSSize::new(POINTS, POINTS));
    image.setTemplate(true);
    button.setImage(Some(&image));
    button.setImagePosition(NSCellImagePosition::ImageLeft);
    button.setToolTip(Some(&NSString::from_str(&t!("tray-title"))));

    let target = Target::new(mtm, sender);
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    menu.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*target)));
    item.setMenu(Some(&menu));
    Some(Item { item, _target: target })
}

fn set_visible(visible: bool) {
    ITEM.with(|slot| {
        if let Some(item) = slot.borrow().as_ref() {
            item.item.setVisible(visible);
        }
    });
}

/// The count beside the glyph, and on the Dock icon.
fn show_count(count: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    ITEM.with(|slot| {
        let slot = slot.borrow();
        let Some(button) = slot.as_ref().and_then(|item| item.item.button(mtm)) else { return };
        let title = if count > 0 { count.to_string() } else { String::new() };
        button.setTitle(&NSString::from_str(&title));
    });
    mac::badge(count);
}

fn fill(menu: &NSMenu, target: &Target) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    menu.removeAllItems();
    LATEST.with(|latest| {
        let latest = latest.borrow();
        let home = latest.home.as_deref();
        let needs: Vec<&SessionInfo> = latest.sessions.iter().filter(|info| status::needs_you(info)).collect();
        let working: Vec<&SessionInfo> =
            latest.sessions.iter().filter(|info| status::working(info) && !status::needs_you(info)).collect();
        if !needs.is_empty() {
            menu.addItem(&header(&t!("status-item-needs-you"), mtm));
            for info in needs {
                let line = session_item(info, &status::line(info, home), target, mtm);
                // SAFETY: the image is retained by the item from here on.
                unsafe { line.setOnStateImage(dot().as_deref()) };
                line.setState(NSControlStateValueOn);
                menu.addItem(&line);
            }
            menu.addItem(&NSMenuItem::separatorItem(mtm));
        }
        if !working.is_empty() {
            menu.addItem(&header(&t!("status-item-working"), mtm));
            for info in working {
                let folder = info.cwd.display_from(home);
                let place = t!("status-item-where", host = molf_platform::host::name(), folder = folder);
                menu.addItem(&session_item(info, &place, target, mtm));
            }
            menu.addItem(&NSMenuItem::separatorItem(mtm));
        }
    });
    let actions: [(String, Sel, &str); 3] = [
        (t!("status-item-open"), sel!(open:), ""),
        (crate::i18n::label("cmd-daemon-pair-phone"), sel!(pair:), ""),
        (crate::i18n::label("cmd-app-settings"), sel!(settings:), ","),
    ];
    for (label, action, key) in actions {
        menu.addItem(&action_item(&label, action, key, target, mtm));
    }
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&action_item(&t!("tray-stop-daemon"), sel!(stopDaemon:), "", target, mtm));
    menu.addItem(&action_item(&crate::i18n::label("cmd-workspace-quit"), sel!(quit:), "q", target, mtm));
}

fn header(title: &str, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    NSMenuItem::sectionHeaderWithTitle(&NSString::from_str(title), mtm)
}

fn session_item(info: &SessionInfo, detail: &str, target: &Target, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let line = action_item(&info.name, sel!(showSession:), "", target, mtm);
    line.setTag(info.id.0 as isize);
    // SAFETY: `setSubtitle:` takes an NSString; checked for, since it came
    // with macOS 14.4 and molf runs from 14.0.
    let has_subtitle: bool = unsafe { msg_send![&*line, respondsToSelector: sel!(setSubtitle:)] };
    if has_subtitle {
        line.setSubtitle(Some(&NSString::from_str(detail)));
    }
    line
}

/// `key` is shown with ⌘, as the menu bar shows the same command.
fn action_item(label: &str, action: Sel, key: &str, target: &Target, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let key_equivalent = NSString::from_str(key);
    // SAFETY: the selector names a method `Target` defines above with the
    // `sender` signature AppKit uses, and the target outlives the menu.
    let line = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(label),
            Some(action),
            &key_equivalent,
        )
    };
    unsafe { line.setTarget(Some(target)) };
    line.setEnabled(true);
    line
}

/// The blue "your turn" dot of the list and the iPhone, as a symbol tinted
/// with the system's blue.
fn dot() -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("circle.fill"), None)?;
    let blue = NSArray::from_retained_slice(&[NSColor::systemBlueColor()]);
    // SAFETY: NSImageSymbolConfiguration's class constructors and
    // `imageWithSymbolConfiguration:`, all there since macOS 12.
    unsafe {
        let class = class!(NSImageSymbolConfiguration);
        let palette: Retained<AnyObject> = msg_send![class, configurationWithPaletteColors: &*blue];
        let size: Retained<AnyObject> = msg_send![class, configurationWithPointSize: 7.0f64, weight: 0.0f64];
        let both: Retained<AnyObject> = msg_send![&*palette, configurationByApplyingConfiguration: &*size];
        msg_send![&*image, imageWithSymbolConfiguration: &*both]
    }
}
