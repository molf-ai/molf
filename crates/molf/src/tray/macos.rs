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
//! main thread on macOS 26, so every mutation of the item comes from a block
//! on the main queue, never from an action method. The menu is another
//! matter: AppKit asks for it to be brought up to date in `menuNeedsUpdate:`,
//! which is where its ages are made fresh.
//!
//! The widget (D410): beside the template glyph, the counts as an
//! attributed title — the glyph stays a template that takes the bar's
//! colour, the "needs you" count is orange, the others the bar's text
//! colour. With `tray.counts` off, the glyph alone and the dot of TR5.

use std::{cell::RefCell, sync::Arc, sync::mpsc::Receiver, time::SystemTime};

use dispatch2::DispatchQueue;
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel},
    sel,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSApplicationActivationPolicy, NSAttributedStringNSStringDrawing,
    NSBitmapImageFileType, NSCellImagePosition, NSColor, NSFont, NSFontAttributeName, NSFontWeightRegular,
    NSFontWeightSemibold, NSForegroundColorAttributeName, NSImage, NSMenu, NSMenuDelegate, NSMenuItem,
    NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSRunningApplication, NSStatusBar, NSStatusBarButton,
    NSStatusItem, NSTextAlignment, NSTextTab, NSVariableStatusItemLength,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSData, NSDictionary, NSMutableAttributedString, NSPoint, NSRect, NSSize, NSString,
};
use objc2_quartz_core::CALayer;

use super::{
    Actions, Icon, Message, View, follow,
    menu::{self, Kind, Menu},
};
use crate::t;
use molf_core::accounts::Level;
use molf_proto::InWindow;

/// The application icon as a template image — black on transparent, 36 px
/// for 18 pt, so it is sharp on a Retina bar and takes the bar's colour in
/// light and dark alike (`crates/molf/assets/tray-macos.png`, cut from
/// `assets/icon/molf.png` by luminance; recut it when that changes).
const TEMPLATE: &[u8] = include_bytes!("../../assets/tray-macos.png");
const POINTS: f64 = 18.0;
/// Between a row's name and its age, at least.
const AGE_GAP: f64 = 28.0;
/// Between a row's mark and its name.
const MARK_GAP: f64 = 7.0;
/// What a menu puts around an item's text at the first indentation — the
/// column for a state mark, the indentation, the margin on the right —
/// measured on macOS 27. AppKit sizes the menu without the tab stops, so a
/// row with an age asks for this much more than its text.
const ROW_INSETS: f64 = 50.0;

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements; `Target` holds an
    // `Arc` and does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MolfTrayTarget"]
    #[ivars = Arc<Actions>]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    // The menu asks before it opens: the ages are made then, so "4m" is
    // four minutes now and not when the list last changed.
    unsafe impl NSMenuDelegate for Target {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, _menu: &NSMenu) {
            let Some(mtm) = MainThreadMarker::new() else { return };
            SHOWN.with(|shown| {
                if let Ok(shown) = shown.try_borrow()
                    && let Some(shown) = shown.as_ref()
                {
                    shown.fill_menu(mtm);
                }
            });
        }
    }

    impl Target {
        #[unsafe(method(openWindow:))]
        fn open_window(&self, _sender: Option<&AnyObject>) {
            self.ivars().open_window();
        }

        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _sender: Option<&AnyObject>) {
            self.bring(InWindow::Settings);
        }

        #[unsafe(method(showRow:))]
        fn show_row(&self, sender: Option<&NSMenuItem>) {
            let Some(index) = sender.map(|item| item.tag()) else { return };
            let target = SHOWN.with(|shown| {
                let shown = shown.try_borrow().ok()?;
                shown.as_ref()?.targets.borrow().get(usize::try_from(index).ok()?).cloned()
            });
            if let Some(target) = target {
                self.bring(target);
            }
        }

        #[unsafe(method(hide:))]
        fn hide(&self, _sender: Option<&AnyObject>) {
            self.ivars().hide();
        }

        #[unsafe(method(stopDaemon:))]
        fn stop_daemon(&self, _sender: Option<&AnyObject>) {
            self.ivars().stop_daemon();
        }

        // `MOLF_TRAY_LOOK` (`open_menu_for_a_look`).
        #[unsafe(method(lookOpen:))]
        fn look_open(&self, _sender: Option<&AnyObject>) {
            let button = SHOWN.with(|shown| shown.try_borrow().ok()?.as_ref().map(|shown| shown.button.clone()));
            let Some(button) = button else { return };
            // A bar short of room keeps a new item above the screen for a
            // while: the look waits until the item is on it.
            let placed = button.window().is_some_and(|window| window.frame().origin.y > 0.0);
            if !placed {
                later(self, sel!(lookOpen:), 2.0);
                return;
            }
            later(self, sel!(lookClose:), look_seconds().unwrap_or(5.0));
            tracing::info!("tray: the menu opened for a look");
            // SAFETY: the item's own button, clicked as a person would.
            unsafe { button.performClick(None) };
        }

        #[unsafe(method(lookClose:))]
        fn look_close(&self, _sender: Option<&AnyObject>) {
            SHOWN.with(|shown| {
                if let Ok(shown) = shown.try_borrow()
                    && let Some(shown) = shown.as_ref()
                {
                    shown.menu.cancelTracking();
                }
            });
        }
    }
);

impl Target {
    fn new(mtm: MainThreadMarker, actions: Arc<Actions>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(actions);
        // SAFETY: NSObject's plain init on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }

    /// The window shows `what`, and comes to the front: macOS lets an
    /// application come forward when the one the person clicked in hands
    /// the front to it, so the tray does, while the click is still its own.
    fn bring(&self, what: InWindow) {
        let actions = self.ivars();
        if let Some(pid) = actions.window() {
            hand_the_front_to(pid);
        }
        actions.show(what);
    }
}

/// Activates the window process `pid`: cooperatively where the system has
/// it (macOS 14), the old way before.
fn hand_the_front_to(pid: u32) {
    let Ok(pid) = i32::try_from(pid) else { return };
    let Some(window) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) else { return };
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    let cooperative = sel!(activateFromApplication:options:);
    if window.respondsToSelector(cooperative) && app.respondsToSelector(sel!(yieldActivationToApplication:)) {
        app.yieldActivationToApplication(&window);
        let ours = NSRunningApplication::currentApplication();
        if !window.activateFromApplication_options(&ours, NSApplicationActivationOptions::ActivateAllWindows) {
            tracing::debug!(pid, "tray: the system kept the front");
        }
    } else {
        #[allow(deprecated, reason = "the way before macOS 14, where the cooperative one is missing")]
        window.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps);
    }
}

/// Everything AppKit, owned by the main thread and reached only from it.
struct Shown {
    bar: Retained<NSStatusBar>,
    item: Retained<NSStatusItem>,
    button: Retained<NSStatusBarButton>,
    menu: Retained<NSMenu>,
    /// Menu items and the menu's delegate point at their target weakly;
    /// this keeps it alive.
    target: Retained<Target>,
    /// The attention dot (TR5) with the counts off: a layer over the
    /// template glyph, so that the glyph keeps following the bar's colour
    /// and the dot keeps its own.
    dot: Retained<CALayer>,
    view: RefCell<Arc<View>>,
    /// What each row of the menu shows, by the row's tag.
    targets: RefCell<Vec<InWindow>>,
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
        button.setImagePosition(NSCellImagePosition::ImageLeft);
        button.setToolTip(Some(&NSString::from_str(&t!("tray-title"))));

        let menu = NSMenu::new(mtm);
        // Lines that say rather than do have no action and would be greyed
        // by the menu itself; said explicitly so a translation cannot change it.
        menu.setAutoenablesItems(false);
        item.setMenu(Some(&menu));
        let target = Target::new(mtm, actions);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));

        button.setWantsLayer(true);
        let dot = CALayer::new();
        dot.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(0.96, 0.62, 0.04, 1.0).CGColor()));
        dot.setBorderColor(Some(&NSColor::whiteColor().CGColor()));
        dot.setBorderWidth(1.5);

        let shown = Self {
            bar,
            item,
            button,
            menu,
            target,
            dot,
            view: RefCell::new(Arc::new(View { counts: true, ..View::default() })),
            targets: RefCell::new(Vec::new()),
        };
        shown.fill_menu(mtm);
        Some(shown)
    }

    /// The counts or the dot, the tooltip, and the menu for `view`.
    fn apply(&self, view: Arc<View>, mtm: MainThreadMarker) {
        *self.view.borrow_mut() = view.clone();
        let counts = menu::Counts::of(&view);
        let parts = if view.counts { menu::bar(counts) } else { Vec::new() };
        if parts.is_empty() {
            self.button.setTitle(&NSString::from_str(""));
            self.button.setImagePosition(NSCellImagePosition::ImageOnly);
        } else {
            self.button.setAttributedTitle(&bar_title(&parts));
            self.button.setImagePosition(NSCellImagePosition::ImageLeft);
        }
        let tip = match menu::bar_sentence(counts) {
            Some(sentence) => format!("{}\n{sentence}", t!("tray-title")),
            None => format!("{}\n{}", t!("tray-title"), t!("tray-sessions", count = view.sessions)),
        };
        self.button.setToolTip(Some(&NSString::from_str(&tip)));

        let dotted = !view.counts && counts.attention();
        let shown = self.dot.superlayer().is_some();
        match (dotted, shown, self.button.layer()) {
            (true, false, Some(layer)) => {
                // Placed now: the button is as wide as its title was.
                let bounds = self.button.bounds();
                let diameter = (bounds.size.height * 0.4).round();
                self.dot.setFrame(NSRect::new(
                    NSPoint::new(bounds.size.width - diameter - 1.0, 1.0),
                    NSSize::new(diameter, diameter),
                ));
                self.dot.setCornerRadius(diameter / 2.0);
                layer.addSublayer(&self.dot);
            }
            (false, true, _) => self.dot.removeFromSuperlayer(),
            _ => {}
        }
        self.fill_menu(mtm);
        self.snapshot();
    }

    /// `MOLF_TRAY_SNAP=<file.png>` (debug builds only): the item as AppKit
    /// draws it, after every change — for a look at it while a bar short
    /// of room keeps it out of sight, where no capture of the screen finds
    /// it. Drawn on its own, so the bar's background is not in it.
    fn snapshot(&self) {
        let Some(path) = std::env::var_os("MOLF_TRAY_SNAP").filter(|_| cfg!(debug_assertions)) else { return };
        let bounds = self.button.bounds();
        let Some(rep) = self.button.bitmapImageRepForCachingDisplayInRect(bounds) else { return };
        self.button.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
        // SAFETY: PNG takes no properties; an empty dictionary is none.
        let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) };
        if let Some(png) = png
            && let Err(error) = std::fs::write(&path, png.to_vec())
        {
            tracing::debug!("tray: snapshot not written: {error}");
        }
    }

    /// The menu of TR9–TR11 for the view as it is, its ages as of now.
    fn fill_menu(&self, mtm: MainThreadMarker) {
        let view = self.view.borrow().clone();
        let built = menu::menu(&view, SystemTime::now());
        self.menu.removeAllItems();
        let mut targets = Vec::new();
        let (items, width) = items(&built, &mut targets, &self.target, mtm);
        for item in items {
            self.menu.addItem(&item);
        }
        self.menu.setMinimumWidth(width);
        if tracing::enabled!(tracing::Level::DEBUG) {
            let lines: Vec<String> =
                self.menu.itemArray().iter().map(|item| item.title().to_string()).filter(|t| !t.is_empty()).collect();
            let size = self.menu.size();
            tracing::debug!(lines = ?lines, width = size.width, height = size.height, "tray: menu");
            // Where the item is, as the menu is made — on opening too: what
            // a live check crops the bar to. Zero before the bar placed it.
            if let Some(window) = self.button.window() {
                let frame = window.frame();
                tracing::debug!(
                    x = frame.origin.x,
                    y = frame.origin.y,
                    width = frame.size.width,
                    height = frame.size.height,
                    "tray: item frame"
                );
            }
        }
        *self.targets.borrow_mut() = targets;
    }

    fn close(self) {
        self.bar.removeStatusItem(&self.item);
    }
}

/// The menu's items for `built`, and the width it needs at least; the
/// rows' targets go into `targets`, each row tagged with its index there.
fn items(
    built: &Menu,
    targets: &mut Vec<InWindow>,
    target: &Target,
    mtm: MainThreadMarker,
) -> (Vec<Retained<NSMenuItem>>, f64) {
    let mut out = Vec::new();
    let menu_font = NSFont::menuFontOfSize(0.0);
    let size = menu_font.pointSize();
    let small = NSFont::systemFontOfSize(NSFont::smallSystemFontSize());
    let age_font = NSFont::monospacedDigitSystemFontOfSize_weight(size, unsafe { NSFontWeightRegular });
    // A full-size "●" stands taller than the letters beside it.
    let mark_font = NSFont::systemFontOfSize(size * 0.75);

    // Two tabs for every row: a left one after the mark, so names start in
    // one column whatever the mark's width, and a right one past the
    // widest name, so the ages stand in one column too.
    let rows = || built.sections.iter().flat_map(|s| s.groups.iter().flat_map(|g| g.rows.iter()));
    let width = |text: &str, font: &NSFont| attributed(&[(text, font, None)]).size().width;
    let marks = [Kind::NeedsYou, Kind::Working, Kind::Finished].map(|kind| width(kind.glyph(), &mark_font));
    let background_marks = rows().filter(|row| row.background).map(|row| width(row.glyph(Kind::Working), &mark_font));
    let mark_column = marks.into_iter().chain(background_marks).fold(0.0, f64::max) + MARK_GAP;
    let widest = rows().map(|row| width(&row.title, &menu_font)).fold(0.0, f64::max);
    let widest_age = rows().filter_map(|row| row.age.as_deref().map(|age| width(age, &age_font))).fold(0.0, f64::max);
    let tab_at = mark_column + widest + AGE_GAP + widest_age;
    let aged = rows().any(|row| row.age.is_some());

    for section in &built.sections {
        out.push(header(&section.kind.title(), mtm));
        for group in &section.groups {
            let line = info(mtm);
            line.setAttributedTitle(Some(&attributed(&[(
                &group.label,
                &small,
                Some(&NSColor::secondaryLabelColor()),
            )])));
            line.setIndentationLevel(1);
            out.push(line);
            for row in &group.rows {
                let item = action(&row.title, sel!(showRow:), target, mtm);
                if let Some(status) = &row.status {
                    item.setToolTip(Some(&NSString::from_str(status)));
                }
                let glyph_colour = match section.kind {
                    Kind::NeedsYou => NSColor::systemOrangeColor(),
                    Kind::Working => NSColor::secondaryLabelColor(),
                    Kind::Finished => NSColor::systemGreenColor(),
                };
                let mut pieces: Vec<(&str, &NSFont, Option<&NSColor>)> = vec![
                    (row.glyph(section.kind), &mark_font, Some(&glyph_colour)),
                    ("\t", &menu_font, None),
                    (&row.title, &menu_font, None),
                ];
                let secondary = NSColor::secondaryLabelColor();
                let age = row.age.as_ref().map(|age| format!("\t{age}"));
                if let Some(age) = &age {
                    pieces.push((age, &age_font, Some(&secondary)));
                }
                let title = attributed(&pieces);
                let tabbed =
                    NSMutableAttributedString::initWithAttributedString(NSMutableAttributedString::alloc(), &title);
                let style = NSMutableParagraphStyle::new();
                // SAFETY: an empty dictionary of options is what a plain
                // tab stop takes.
                let tab = |alignment, at| unsafe {
                    NSTextTab::initWithTextAlignment_location_options(
                        NSTextTab::alloc(),
                        alignment,
                        at,
                        &NSDictionary::new(),
                    )
                };
                let tabs = [tab(NSTextAlignment::Left, mark_column), tab(NSTextAlignment::Right, tab_at)];
                style.setTabStops(Some(&NSArray::from_retained_slice(&tabs)));
                // SAFETY: the key is AppKit's for a paragraph style, and the
                // value is one; the range is the whole string.
                unsafe {
                    tabbed.addAttribute_value_range(
                        NSParagraphStyleAttributeName,
                        &style,
                        objc2_foundation::NSRange::new(0, tabbed.length()),
                    );
                }
                item.setAttributedTitle(Some(&tabbed));
                item.setIndentationLevel(1);
                item.setTag(targets.len() as isize);
                targets.push(row.target.clone());
                out.push(item);
            }
        }
        if section.more > 0 {
            let more = action(&t!("tray-more", count = section.more), sel!(openWindow:), target, mtm);
            more.setIndentationLevel(1);
            out.push(more);
        }
    }
    if built.sections.is_empty() {
        out.push(plain_info(&t!("tray-quiet"), mtm));
        out.push(plain_info(&t!("tray-sessions", count = built.sessions), mtm));
    }
    if !built.limits.is_empty() {
        out.push(NSMenuItem::separatorItem(mtm));
        for limits in &built.limits {
            let colour = match limits.level {
                Level::Fine => None,
                Level::Warn => Some(NSColor::systemOrangeColor()),
                Level::Full => Some(NSColor::systemRedColor()),
            };
            let line = info(mtm);
            line.setAttributedTitle(Some(&attributed(&[(&limits.text, &menu_font, colour.as_deref())])));
            out.push(line);
            if let Some(stale) = &limits.stale {
                let line = info(mtm);
                line.setAttributedTitle(Some(&attributed(&[(stale, &small, Some(&NSColor::secondaryLabelColor()))])));
                out.push(line);
            }
        }
    }
    out.push(NSMenuItem::separatorItem(mtm));
    out.push(action(&t!("tray-open"), sel!(openWindow:), target, mtm));
    out.push(action(&t!("tray-settings"), sel!(openSettings:), target, mtm));
    out.push(action(&t!("tray-hide-menu-bar"), sel!(hide:), target, mtm));
    out.push(NSMenuItem::separatorItem(mtm));
    out.push(action(&t!("tray-quit"), sel!(stopDaemon:), target, mtm));
    (out, if aged { tab_at + ROW_INSETS } else { 0.0 })
}

/// A section's title: what macOS 14 draws for one where it can, a small
/// bold grey line before.
fn header(title: &str, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let class = <NSMenuItem as objc2::ClassType>::class();
    if class.metaclass().responds_to(sel!(sectionHeaderWithTitle:)) {
        return NSMenuItem::sectionHeaderWithTitle(&NSString::from_str(title), mtm);
    }
    let line = info(mtm);
    let font = NSFont::systemFontOfSize_weight(NSFont::smallSystemFontSize(), unsafe { NSFontWeightSemibold });
    line.setAttributedTitle(Some(&attributed(&[(title, &font, Some(&NSColor::secondaryLabelColor()))])));
    line
}

/// A line that says, not does.
fn info(mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let line = NSMenuItem::new(mtm);
    line.setEnabled(false);
    line
}

fn plain_info(text: &str, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let line = info(mtm);
    line.setTitle(&NSString::from_str(text));
    line
}

fn action(label: &str, selector: Sel, target: &Target, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    // SAFETY: the selector names a method `Target` defines above with the
    // `sender` signature AppKit uses, and the target outlives the menu.
    let line = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(label),
            Some(selector),
            &NSString::from_str(""),
        )
    };
    unsafe { line.setTarget(Some(target)) };
    line.setEnabled(true);
    line
}

/// Text in pieces, each in its font and — when given — colour; a piece
/// with none takes the menu's.
fn attributed(pieces: &[(&str, &NSFont, Option<&NSColor>)]) -> Retained<NSAttributedString> {
    let text = NSMutableAttributedString::new();
    for (piece, font, colour) in pieces {
        let mut keys: Vec<&NSString> = vec![unsafe { NSFontAttributeName }];
        let mut values: Vec<&AnyObject> = vec![font.as_ref()];
        if let Some(colour) = colour {
            keys.push(unsafe { NSForegroundColorAttributeName });
            values.push(colour.as_ref());
        }
        let attributes = NSDictionary::from_slices(&keys, &values);
        // SAFETY: the keys are AppKit's for a font and a colour, and each
        // value is of that kind.
        let piece = unsafe {
            NSAttributedString::initWithString_attributes(
                NSAttributedString::alloc(),
                &NSString::from_str(piece),
                Some(&attributes),
            )
        };
        text.appendAttributedString(&piece);
    }
    Retained::into_super(text)
}

/// The bar's text: the counts, the "needs you" one orange, the others in
/// the bar's colour. Each mark a size smaller than its number — a full-size
/// "●" stands taller than the digits beside it — and a space before each
/// count but the first, which the glyph's own margin already spaces.
fn bar_title(parts: &[menu::Part]) -> Retained<NSAttributedString> {
    let size = NSFont::menuBarFontOfSize(0.0).pointSize();
    let digits = NSFont::monospacedDigitSystemFontOfSize_weight(size, unsafe { NSFontWeightRegular });
    let marks = NSFont::systemFontOfSize(size * 0.72);
    let orange = NSColor::systemOrangeColor();
    let label = NSColor::labelColor();
    let texts: Vec<(String, String)> = parts
        .iter()
        .enumerate()
        .map(|(index, part)| {
            let space = if index == 0 { "\u{2009}" } else { " " };
            (format!("{space}{}\u{200A}", part.kind.glyph()), part.count.to_string())
        })
        .collect();
    let mut pieces: Vec<(&str, &NSFont, Option<&NSColor>)> = Vec::new();
    for (part, (mark, count)) in parts.iter().zip(&texts) {
        let colour: &NSColor = if part.kind == Kind::NeedsYou { &orange } else { &label };
        pieces.push((mark, &marks, Some(colour)));
        pieces.push((count, &digits, Some(colour)));
    }
    attributed(&pieces)
}

/// The main thread's part of the icon, from any thread: each call is a
/// block on the main queue, which is also what keeps the item's mutations
/// out of AppKit's own callouts (orca's hazard, TR7).
struct Handle;

impl Icon for Handle {
    fn show(&self, view: Arc<View>) {
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("the main queue runs on the main thread");
            SHOWN.with(|shown| {
                if let Some(shown) = shown.borrow().as_ref() {
                    shown.apply(view, mtm);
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
    let Some(shown) = Shown::new(mtm, actions.clone()) else {
        tracing::warn!("tray: not shown: the status bar gave no button or the icon did not decode");
        return 0;
    };
    SHOWN.with(|slot| *slot.borrow_mut() = Some(shown));
    tracing::info!("tray: status item made");
    open_menu_for_a_look(mtm);
    let followed = std::thread::Builder::new()
        .name("tray-list".into())
        .spawn(move || follow(messages, Box::new(Handle), &actions));
    if let Err(error) = followed {
        tracing::warn!("tray: list thread not started: {error}");
        return 1;
    }
    app.run();
    0
}

/// A developer's look at the menu without a click (debug builds only):
/// `MOLF_TRAY_LOOK=<seconds>` opens it that long after the start — later,
/// if the bar has not placed the item yet — and closes it as long after.
/// No pointer moves and no key is sent: what opens it is the item's own
/// button, as a click would. Both steps are run-loop timers in the common
/// modes — the menu's tracking loop runs those, while a block on the main
/// queue would wait for the menu to close.
fn open_menu_for_a_look(_: MainThreadMarker) {
    let Some(seconds) = look_seconds() else { return };
    SHOWN.with(|shown| {
        if let Some(shown) = shown.borrow().as_ref() {
            later(&shown.target, sel!(lookOpen:), seconds);
        }
    });
}

/// `MOLF_TRAY_LOOK`, in a debug build; never in a release one.
fn look_seconds() -> Option<f64> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var("MOLF_TRAY_LOOK").ok().and_then(|value| value.parse::<f64>().ok())
}

/// `selector` of `target` after `seconds`, in the common run-loop modes.
fn later(target: &Target, selector: Sel, seconds: f64) {
    let modes = NSArray::from_retained_slice(&[NSString::from_str("kCFRunLoopCommonModes")]);
    let nothing: Option<&AnyObject> = None;
    // SAFETY: `performSelector:withObject:afterDelay:inModes:` of NSObject,
    // with a selector `Target` defines taking one object argument.
    unsafe {
        let _: () =
            msg_send![target, performSelector: selector, withObject: nothing, afterDelay: seconds, inModes: &*modes];
    }
}
