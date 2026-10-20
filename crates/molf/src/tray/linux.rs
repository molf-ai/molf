//! The icon as a StatusNotifierItem over D-Bus (TR1, TR6), through `ksni` —
//! pure Rust on the `zbus` GPUI already brings. `tray-icon` was the other
//! candidate: one API for both systems, but GTK and libappindicator on Linux
//! for the sake of one icon, and a GTK main loop to keep turning.
//!
//! The menu is the macOS one (TR9, D410) as dbusmenu can say it: plain
//! lines, no columns, no colours; a host shows no text beside the icon, so
//! `tray.counts` is not a knob here and the dot of TR5 stays.

use std::{
    sync::{Arc, LazyLock},
    time::SystemTime,
};

use ksni::{
    MenuItem, Status, ToolTip, Tray,
    blocking::{Handle, TrayMethods},
    menu::StandardItem,
};

use molf_proto::InWindow;

use super::{
    Actions, Icon, View, dot,
    menu::{self, Counts},
};
use crate::t;

/// The application icon made small once (`crates/molf/assets/tray.png`, 64 px,
/// cut from `assets/icon/molf.png`; recut it when that changes): the host
/// scales it to the bar.
static PLAIN: LazyLock<Vec<ksni::Icon>> = LazyLock::new(|| vec![pixmap(false)]);
static MARKED: LazyLock<Vec<ksni::Icon>> = LazyLock::new(|| vec![pixmap(true)]);

struct Item {
    view: Arc<View>,
    actions: Arc<Actions>,
}

impl Item {
    fn attention(&self) -> bool {
        Counts::of(&self.view).attention()
    }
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
        if self.attention() { Status::NeedsAttention } else { Status::Active }
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        if self.attention() { MARKED.clone() } else { PLAIN.clone() }
    }

    fn attention_icon_pixmap(&self) -> Vec<ksni::Icon> {
        MARKED.clone()
    }

    fn tool_tip(&self) -> ToolTip {
        let description = menu::bar_sentence(Counts::of(&self.view))
            .unwrap_or_else(|| t!("tray-sessions", count = self.view.sessions));
        ToolTip { title: t!("tray-title"), description, ..Default::default() }
    }

    /// A click on the icon itself is the thing done most: a window.
    fn activate(&mut self, _x: i32, _y: i32) {
        self.actions.open_window();
    }

    /// Made when the host asks for it, so the ages are of then.
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let built = menu::menu(&self.view, SystemTime::now());
        let mut items = Vec::new();
        for section in &built.sections {
            items.push(info(section.kind.title()));
            for group in &section.groups {
                items.push(info(group.label.clone()));
                for row in &group.rows {
                    // The mark and the age are drawn, not said: put beside
                    // the name here, as macOS puts them in columns.
                    let label = match &row.age {
                        Some(age) => format!("{} {} · {age}", row.glyph(section.kind), row.title),
                        None => format!("{} {}", row.glyph(section.kind), row.title),
                    };
                    let label = match &row.status {
                        Some(status) => format!("{label} · {status}"),
                        None => label,
                    };
                    let target = row.target.clone();
                    items.push(action(label, move |item| item.actions.show(target.clone())));
                }
            }
            if section.more > 0 {
                items.push(action(t!("tray-more", count = section.more), |item| item.actions.open_window()));
            }
        }
        if built.sections.is_empty() {
            items.push(info(t!("tray-quiet")));
            items.push(info(t!("tray-sessions", count = built.sessions)));
        }
        if !built.limits.is_empty() {
            items.push(MenuItem::Separator);
            for limits in built.limits {
                items.push(info(limits.text));
                if let Some(stale) = limits.stale {
                    items.push(info(stale));
                }
            }
        }
        items.push(MenuItem::Separator);
        items.push(action(t!("tray-open"), |item| item.actions.open_window()));
        items.push(action(t!("tray-settings"), |item| item.actions.show(InWindow::Settings)));
        items.push(action(t!("tray-hide-tray"), |item| item.actions.hide()));
        items.push(MenuItem::Separator);
        items.push(action(t!("tray-quit"), |item| item.actions.stop_daemon()));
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
    fn show(&self, view: Arc<View>) {
        self.0.update(|item| item.view = view);
    }

    fn close(self: Box<Self>) {
        self.0.shutdown().wait();
    }
}

pub fn show(actions: Arc<Actions>) -> Option<Box<dyn Icon>> {
    // A missing watcher goes to `watcher_offline` instead of failing here: a
    // daemon started with the session may come up before the bar does.
    let view = Arc::new(View { counts: false, ..View::default() });
    match (Item { view, actions }).assume_sni_available(true).spawn() {
        Ok(handle) => Some(Box::new(Shown(handle))),
        Err(error) => {
            tracing::warn!("tray: not shown: {error}");
            None
        }
    }
}

/// ARGB32 in network order, as StatusNotifierItem wants it; with `marked`,
/// a dot in the lower right corner (TR5) — ringed in white so it reads on a
/// dark bar and a light one alike.
fn pixmap(marked: bool) -> ksni::Icon {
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
        let [r, g, b, a] = if marked { dot(width as f32, x, y).unwrap_or([r, g, b, a]) } else { [r, g, b, a] };
        data.extend_from_slice(&[a, r, g, b]);
    }
    ksni::Icon { width, height, data }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_decodes_and_the_mark_changes_only_a_corner() {
        let (plain, marked) = (pixmap(false), pixmap(true));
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
