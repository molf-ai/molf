//! The icon as a StatusNotifierItem over D-Bus (TR1, TR6), through `ksni` —
//! pure Rust on the `zbus` GPUI already brings. `tray-icon` was the other
//! candidate: one API for both systems, but GTK and libappindicator on Linux
//! for the sake of one icon, and a GTK main loop to keep turning.

use std::sync::{Arc, LazyLock};

use ksni::{
    MenuItem, Status, ToolTip, Tray,
    blocking::{Handle, TrayMethods},
    menu::StandardItem,
};

use super::{Actions, Dot, Icon, Summary, dot};
use crate::t;

/// The application icon made small once (`crates/molf/assets/tray.png`, 64 px,
/// cut from `assets/icon/molf.png`; recut it when that changes): the host
/// scales it to the bar.
static PLAIN: LazyLock<Vec<ksni::Icon>> = LazyLock::new(|| vec![pixmap(None)]);
/// One per colour of the dot, in `Dot::ALL`'s order.
static MARKED: LazyLock<[Vec<ksni::Icon>; 3]> = LazyLock::new(|| Dot::ALL.map(|dot| vec![pixmap(Some(dot))]));

fn marked(dot: Dot) -> Vec<ksni::Icon> {
    MARKED[Dot::ALL.iter().position(|d| *d == dot).unwrap_or(0)].clone()
}

struct Item {
    summary: Summary,
    actions: Arc<Actions>,
}

impl Tray for Item {
    fn id(&self) -> String {
        "molf".into()
    }

    fn title(&self) -> String {
        t!("tray-title")
    }

    /// `NeedsAttention` is what a host watches to swap in the attention icon;
    /// the plain icon carries the dot as well, for hosts that ignore it.
    fn status(&self) -> Status {
        if self.summary.dot.is_some() { Status::NeedsAttention } else { Status::Active }
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.summary.dot.map(marked).unwrap_or_else(|| PLAIN.clone())
    }

    fn attention_icon_pixmap(&self) -> Vec<ksni::Icon> {
        marked(self.summary.dot.unwrap_or(Dot::Waiting))
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip { title: t!("tray-title"), description: sessions_line(self.summary), ..Default::default() }
    }

    /// A click on the icon itself is the thing done most: a window.
    fn activate(&mut self, _x: i32, _y: i32) {
        self.actions.open_window();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items = vec![info(sessions_line(self.summary))];
        if self.summary.waiting > 0 {
            items.push(info(t!("tray-agents-waiting", count = self.summary.waiting)));
        }
        items.push(MenuItem::Separator);
        items.push(action(t!("tray-open-window"), |item| item.actions.open_window()));
        items.push(action(t!("tray-shut-down-daemon"), |item| item.actions.shut_down_daemon()));
        items
    }

    /// No host on the bus (GNOME without the extension, a bare compositor).
    /// Not an error: the daemon works, and the icon appears by itself when a
    /// host does (TR6). Said once per going away, not on a loop.
    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        tracing::warn!("tray: no StatusNotifierWatcher on the session bus ({reason:?}); the icon waits for one");
        true
    }

    fn watcher_online(&self) {
        tracing::info!("tray: StatusNotifierWatcher is back");
    }
}

fn sessions_line(summary: Summary) -> String {
    t!("tray-sessions", count = summary.sessions)
}

/// A line of the menu that says, not does.
fn info(label: String) -> MenuItem<Item> {
    StandardItem { label: mnemonic_free(label), enabled: false, ..Default::default() }.into()
}

fn action(label: String, activate: impl Fn(&mut Item) + Send + 'static) -> MenuItem<Item> {
    StandardItem { label: mnemonic_free(label), activate: Box::new(activate), ..Default::default() }.into()
}

/// An underscore in a dbusmenu label marks the access key and is not shown;
/// a translation may well contain one.
fn mnemonic_free(label: String) -> String {
    label.replace('_', "__")
}

struct Shown(Handle<Item>);

impl Icon for Shown {
    fn show(&self, summary: Summary) {
        self.0.update(|item| item.summary = summary);
    }

    fn close(self: Box<Self>) {
        self.0.shutdown().wait();
    }
}

pub fn show(actions: Arc<Actions>) -> Option<Box<dyn Icon>> {
    // A missing watcher goes to `watcher_offline` instead of failing here: a
    // daemon started with the session may come up before the bar does.
    match (Item { summary: Summary::default(), actions }).assume_sni_available(true).spawn() {
        Ok(handle) => Some(Box::new(Shown(handle))),
        Err(error) => {
            tracing::warn!("tray: not shown: {error}");
            None
        }
    }
}

/// ARGB32 in network order, as StatusNotifierItem wants it; with a dot, the
/// dot in the lower right corner (TR5) — ringed in white so it reads on a
/// dark bar and a light one alike.
fn pixmap(marked: Option<Dot>) -> ksni::Icon {
    let decoder = png::Decoder::new(std::io::Cursor::new(include_bytes!("../../assets/tray.png")));
    let mut reader = decoder.read_info().expect("the tray icon ships inside the binary");
    let mut rgba = vec![0; reader.output_buffer_size().expect("a small image")];
    let frame = reader.next_frame(&mut rgba).expect("the tray icon decodes");
    assert_eq!(frame.color_type, png::ColorType::Rgba, "tray.png is RGBA");
    let (width, height) = (frame.width as i32, frame.height as i32);
    let mut data = Vec::with_capacity(rgba.len());
    for (index, pixel) in rgba[..frame.buffer_size()].chunks_exact(4).enumerate() {
        let (x, y) = ((index as i32 % width) as f32 + 0.5, (index as i32 / width) as f32 + 0.5);
        let [r, g, b, a] = [pixel[0], pixel[1], pixel[2], pixel[3]];
        let [r, g, b, a] = match marked {
            Some(color) => dot(color, width as f32, x, y).unwrap_or([r, g, b, a]),
            None => [r, g, b, a],
        };
        data.extend_from_slice(&[a, r, g, b]);
    }
    ksni::Icon { width, height, data }
}

/// One notification, through the desktop's notification server; a second
/// replaces the first rather than piling up beside it (D342) — the tray
/// says one thing at a time: there is no window to open. A server that is
/// not there is logged, not retried.
pub fn tell(summary: &str, body: &str) {
    /// The id the server gave the last one: `Notify` replaces it.
    static LAST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let replaces = LAST.load(std::sync::atomic::Ordering::Relaxed);
    let told = zbus::blocking::Connection::session().and_then(|bus| {
        let hints: std::collections::HashMap<&str, zbus::zvariant::Value<'_>> =
            std::collections::HashMap::from([("desktop-entry", "molf".into())]);
        bus.call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &("molf", replaces, "molf", summary, body, Vec::<&str>::new(), hints, -1i32),
        )
    });
    match told.and_then(|reply| reply.body().deserialize::<u32>()) {
        Ok(id) => LAST.store(id, std::sync::atomic::Ordering::Relaxed),
        Err(error) => tracing::warn!("tray: notification not shown: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_decodes_and_the_mark_changes_only_a_corner() {
        let (plain, marked) = (pixmap(None), pixmap(Some(Dot::Waiting)));
        assert_eq!((plain.width, plain.height), (64, 64));
        assert_eq!(plain.data.len(), 64 * 64 * 4);
        let pixel = |icon: &ksni::Icon, x: usize, y: usize| icon.data[(y * 64 + x) * 4..][..4].to_vec();
        assert_eq!(pixel(&plain, 10, 10), pixel(&marked, 10, 10), "the top left is untouched");
        assert_eq!(pixel(&marked, 50, 50), vec![0xff, 0xf5, 0x9e, 0x0b], "the dot, alpha first");
    }

    #[test]
    fn an_underscore_in_a_label_is_shown_not_taken_for_an_access_key() {
        assert_eq!(mnemonic_free("snake_case".into()), "snake__case");
    }
}
