//! A host's Devices (C13, MB4, MB5, D220; was Remote access): whether
//! paired devices get in, the networks they reach it on, the paired ones
//! and pairing another. The switch and the networks are `net` in its
//! `daemon.json` — a network ticked is an `<interface>:<port>` entry of
//! `net.listen`, so a hand edit and a tick are the same thing; what is
//! bound and who is connected is asked of the daemon when the page opens
//! and after each change — the network side settles on its own thread, so
//! a moment later.

mod words;

use std::time::Duration;

use gpui_kit::component::{
    Icon, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    dialog::DialogFooter,
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Entity, Focusable as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, Subscription, Window, div, prelude::*,
};
use molf_proto::{Call, CallResult, DeviceInfo, Interface, NetStatus};

use crate::gui::problems::ConfigFile;

use super::{
    SettingsView, daemon_set, mono,
    widgets::{Colors, caption_text, card, note, row, switch},
    with_shell,
};
use crate::gui::scale::rems_from_px;
use crate::{
    gui::assets::Glyph,
    gui::{pairing, shell},
    t,
};

/// The port when no entry names one yet.
const DEFAULT_PORT: u16 = 7337;

pub struct State {
    port: Entity<InputState>,
    status: Option<NetStatus>,
    devices: Option<Vec<DeviceInfo>>,
    /// The revision of `daemon.json` the status was asked after.
    seen: u64,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>, subscriptions: &mut Vec<Subscription>) -> Self {
        let port = cx.new(|cx| InputState::new(window, cx));
        subscriptions.push(cx.subscribe_in(&port, window, |view, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                view.commit_port(cx);
            }
        }));
        Self { port, status: None, devices: None, seen: 0 }
    }

    /// What is bound, who is connected, which devices are paired.
    pub fn ask(&mut self, cx: &mut Context<SettingsView>) {
        let view = cx.weak_entity();
        shell::later(cx, move |shell, _| {
            let status = view.clone();
            shell.request(shell.settings_host(), Call::NetStatus, move |_, result, cx| {
                if let CallResult::NetStatus(found) = result {
                    let _ = status.update(cx, |view, cx| {
                        view.devices.status = Some(found);
                        cx.notify();
                    });
                }
            });
            shell.request(shell.settings_host(), Call::ListDevices, move |_, result, cx| {
                if let CallResult::Devices { devices } = result {
                    let _ = view.update(cx, |view, cx| {
                        view.devices.devices = Some(devices);
                        cx.notify();
                    });
                }
            });
        });
    }

    /// Asked again once the network side has had a moment with a change.
    pub fn ask_soon(&mut self, cx: &mut Context<SettingsView>) {
        cx.spawn(async move |view, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let _ = view.update(cx, |view, cx| view.devices.ask(cx));
        })
        .detach();
    }
}

/// What a network is to a person, by its interface (D220,
/// assumption): Tailscale by its name or its 100.64.0.0/10 address.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Tailscale,
    Local,
    Docker,
    Other,
}

fn kind(interface: &Interface) -> Kind {
    let name = interface.name.as_str();
    let cgnat = interface.addrs.iter().any(|addr| {
        let mut parts = addr.split('.');
        parts.next() == Some("100")
            && parts.next().and_then(|b| b.parse::<u8>().ok()).is_some_and(|b| (64..128).contains(&b))
    });
    if name.starts_with("tailscale") || cgnat {
        Kind::Tailscale
    } else if name.starts_with("docker") || name.starts_with("br-") || name.starts_with("veth") {
        Kind::Docker
    } else if ["wl", "en", "eth"].iter().any(|prefix| name.starts_with(prefix)) {
        Kind::Local
    } else {
        Kind::Other
    }
}

/// The interface an entry names, and its port.
fn split(entry: &str) -> (&str, Option<u16>) {
    match entry.rsplit_once(':') {
        Some((host, port)) => (host, port.parse().ok()),
        None => (entry, None),
    }
}

impl SettingsView {
    /// A new port for every entry: one port per host is what a person
    /// thinks of.
    fn commit_port(&mut self, cx: &mut Context<Self>) {
        let Ok(port) = self.devices.port.read(cx).value().trim().parse::<u16>() else { return };
        let shell = shell::shell(cx);
        let Some(daemon) = shell.read(cx).daemon_settings_of(self.about(cx)) else { return };
        let listen = daemon.settings.net.listen.clone();
        if listen.iter().all(|entry| split(entry).1 == Some(port)) {
            return;
        }
        let moved: Vec<String> = listen.iter().map(|entry| format!("{}:{port}", split(entry).0)).collect();
        with_shell(cx, move |shell, cx| shell.edit_daemon(vec![daemon_set(&["net", "listen"], moved)], cx));
    }

    pub(super) fn devices_page(&mut self, colors: Colors, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let shell = shell::shell(cx);
        let revision = shell.read(cx).daemon_settings_revision_of(self.about(cx));
        if revision != self.devices.seen {
            self.devices.seen = revision;
            self.devices.ask_soon(cx);
        }
        let Some(daemon) = shell.read(cx).daemon_settings_of(self.about(cx)) else {
            let away = shell.read(cx).daemon_away(self.about(cx));
            return div().text_sm().text_color(colors.description).child(away).into_any_element();
        };
        let net = daemon.settings.net.clone();
        let font = mono(cx);
        let status = self.devices.status.clone();
        let port = net.listen.iter().find_map(|entry| split(entry).1).unwrap_or(DEFAULT_PORT);
        let focused = self.devices.port.read(cx).focus_handle(cx).is_focused(window);
        if !focused && self.devices.port.read(cx).value() != port.to_string().as_str() {
            self.devices.port.update(cx, |input, cx| input.set_value(port.to_string(), window, cx));
        }

        let rows = networks(status.as_ref(), &net.listen);
        let source = Some(self.about(cx));
        let networks: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(index, network)| {
                // Said by the daemon, the same condition Activity lists                // dialog lists (D330), with its reason under the row.
                let key = network.entry.clone().map(|entry| ["net".to_string(), "listen".into(), entry]);
                let refused = key.as_ref().is_some_and(|key| {
                    let key: Vec<&str> = key.iter().map(String::as_str).collect();
                    self.conditions.iter().any(|entry| super::is_about(entry, source, ConfigFile::Daemon, &key))
                });
                let line = network_row(index, network, &net, port, status.as_ref(), refused, colors, font.clone());
                match &key {
                    Some(key) => {
                        let key: Vec<&str> = key.iter().map(String::as_str).collect();
                        self.keyed(ConfigFile::Daemon, &key, line, colors, cx)
                    }
                    None => line,
                }
            })
            .collect();
        let port_row = row(
            colors,
            t!("devices-port"),
            None,
            div().w(rems_from_px(100.)).debug_selector(|| "devices-port".into()).child(Input::new(&self.devices.port)),
        );
        let top = card(
            colors,
            [self.keyed(
                ConfigFile::Daemon,
                &["net", "enabled"],
                row(
                    colors,
                    t!("devices-let-in"),
                    Some(t!("devices-let-in-about").into()),
                    switch("devices-enabled", t!("devices-let-in"), net.enabled, |on, _, cx| {
                        with_shell(cx, move |shell, cx| {
                            shell.edit_daemon(vec![daemon_set(&["net", "enabled"], on)], cx)
                        })
                    }),
                ),
                colors,
                cx,
            )],
        );
        let reachable = v_flex()
            .gap_2()
            .when(!net.enabled, |this| this.opacity(0.45))
            .child(caption_text(colors, t!("devices-reachable-on")))
            .child(card(colors, networks.into_iter().chain(std::iter::once(port_row))))
            .child(note(colors, t!("devices-reachable-note")));

        let devices_block = self.devices_block(colors, cx);

        v_flex().gap_6().child(top).child(reachable).child(devices_block).into_any_element()
    }

    /// The paired phones, and the way to pair one more.
    fn devices_block(&self, colors: Colors, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let devices = self.devices.devices.clone();
        let device_rows: Vec<AnyElement> = match devices {
            None => Vec::new(),
            Some(devices) if devices.is_empty() => vec![
                div()
                    .px_4()
                    .py_4()
                    .text_sm()
                    .text_color(colors.description)
                    .child(t!("devices-none"))
                    .into_any_element(),
            ],
            Some(devices) => devices.iter().map(|device| self.device_row(device, colors, cx)).collect(),
        };
        let pair = Button::new("pair-phone")
            .label(t!("settings-pair-phone"))
            .primary()
            .small()
            .on_click(|_, window, cx| pairing::open_pairing(window, cx));
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .px_1()
                    .items_center()
                    .child(div().flex_1().child(caption_text(colors, t!("settings-paired-devices"))))
                    .child(pair),
            )
            .when(!device_rows.is_empty(), |this| this.child(card(colors, device_rows)))
            .child(note(colors, t!("settings-revoke-note")))
    }

    fn device_row(&self, device: &DeviceInfo, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
        let font = mono(cx);
        let fingerprint = device.fingerprint.clone();
        let name = device.name.clone();
        let exact = SharedString::from(words::dates(device));
        let view = cx.entity();
        let menu = Button::new(SharedString::from(format!("device-more-{}", device.fingerprint)))
            .icon(Icon::new(Glyph::More).size_3p5())
            .ghost()
            .small()
            .tooltip(t!("settings-more"))
            .accessibility_label(t!("settings-more"))
            .dropdown_menu(move |menu, _, _| {
                let (copy, revoke, name, view) = (fingerprint.clone(), fingerprint.clone(), name.clone(), view.clone());
                menu.item(PopupMenuItem::new(t!("settings-copy-fingerprint")).on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                }))
                .separator()
                .item(PopupMenuItem::new(t!("settings-revoke")).on_click(move |_, window, cx| {
                    confirm_revoke(view.clone(), revoke.clone(), name.clone(), window, cx)
                }))
            });
        h_flex()
            .min_h(rems_from_px(56.))
            .pl_4()
            .pr_2()
            .py(rems_from_px(10.))
            .gap_3()
            .items_center()
            .child(Icon::new(Glyph::Smartphone).size_4().text_color(colors.description))
            .child(
                v_flex()
                    .flex_1()
                    .gap(rems_from_px(2.))
                    .child(
                        h_flex()
                            .gap_2()
                            .items_baseline()
                            .child(div().text_sm().debug_selector(|| "device-name".into()).child(device.name.clone()))
                            .child(
                                div()
                                    .font_family(font)
                                    .text_xs()
                                    .text_color(colors.description)
                                    .child(words::short(&device.fingerprint)),
                            ),
                    )
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("device-dates-{}", device.fingerprint)))
                            .flex_wrap()
                            .gap_x(rems_from_px(6.))
                            .text_xs()
                            .text_color(colors.description)
                            .debug_selector(|| "device-dates".into())
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(exact.clone()).build(window, cx)
                            })
                            .child(words::paired_ago(device))
                            .child("·")
                            .child(
                                div()
                                    .when(device.connected, |this| this.text_color(colors.success))
                                    .child(words::seen_ago(device)),
                            ),
                    ),
            )
            .child(menu)
            .into_any_element()
    }
}

/// Revoke asks: the phone loses this host until it scans a new code.
fn confirm_revoke(
    view: Entity<SettingsView>,
    fingerprint: String,
    name: String,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (view, fingerprint) = (view.clone(), fingerprint.clone());
        alert
            .title(SharedString::from(t!("settings-revoke-title", name = name.as_str())))
            .description(SharedString::from(t!("settings-revoke-body")))
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("revoke-cancel")
                            .label(t!("dialog-cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(Button::new("revoke-confirm").label(t!("devices-revoke")).danger().on_click(
                        move |_, window, cx| {
                            window.close_dialog(cx);
                            let (view, fingerprint) = (view.clone(), fingerprint.clone());
                            shell::later(cx, move |shell, _| {
                                shell.request(
                                    shell.settings_host(),
                                    Call::RevokeDevice { fingerprint },
                                    move |shell, result, cx| {
                                        if let CallResult::Error(error) = result {
                                            shell.tell(
                                                molf_core::activity::Kind::Failure,
                                                crate::errors::describe(&error),
                                                cx,
                                            );
                                        }
                                        view.update(cx, |view, cx| view.devices.ask(cx));
                                    },
                                );
                            });
                        },
                    )),
            )
    });
}

/// A network on the page: its interface, its name for a person, its
/// addresses, and the `net.listen` entry naming it, if one does.
struct Network {
    name: String,
    label: String,
    addrs: String,
    entry: Option<String>,
}

/// Every network the host has, best known first, and any entry
/// naming one it has not (an address, an interface gone).
fn networks(status: Option<&NetStatus>, listen: &[String]) -> Vec<Network> {
    let mut interfaces: Vec<Interface> = status
        .into_iter()
        .flat_map(|status| status.interfaces.iter())
        .filter(|interface| interface.name != "lo" && !interface.addrs.is_empty())
        // No phone comes in by a container's bridge: one is shown only
        // when it is already listened on.
        .filter(|interface| {
            kind(interface) != Kind::Docker || listen.iter().any(|entry| split(entry).0 == interface.name)
        })
        .cloned()
        .collect();
    interfaces.sort_by_key(|interface| (kind(interface), interface.name.clone()));
    let mut rows: Vec<Network> = interfaces
        .iter()
        .map(|interface| {
            let label = match kind(interface) {
                Kind::Tailscale => "Tailscale".to_string(),
                Kind::Local => t!("devices-network-local"),
                Kind::Docker => t!("devices-network-docker"),
                Kind::Other => interface.name.clone(),
            };
            let entry = listen.iter().find(|entry| split(entry).0 == interface.name).cloned();
            // The IPv4 address is the one a person recognises; the
            // IPv6 ones only when there is nothing else.
            let v4: Vec<&str> = interface.addrs.iter().map(String::as_str).filter(|addr| !addr.contains(':')).collect();
            let addrs = if v4.is_empty() { interface.addrs.join(", ") } else { v4.join(", ") };
            Network { name: interface.name.clone(), label, addrs, entry }
        })
        .collect();
    for entry in listen {
        if !rows.iter().any(|row| row.entry.as_deref() == Some(entry.as_str())) {
            let name = split(entry).0.to_string();
            rows.push(Network { name: name.clone(), label: name, addrs: String::new(), entry: Some(entry.clone()) });
        }
    }
    rows
}

/// One network as a line to tick: the whole line is the target, not only
/// the box.
#[allow(clippy::too_many_arguments)]
fn network_row(
    index: usize,
    network: Network,
    net: &molf_settings::daemon::Net,
    port: u16,
    status: Option<&NetStatus>,
    refused: bool,
    colors: Colors,
    font: gpui_kit::SharedString,
) -> AnyElement {
    let Network { name, label, addrs, entry } = network;
    let ticked = entry.is_some();
    // A refusal is the daemon's condition about this entry (D330). Bound
    // is still asked of the status: an interface with no address now is
    // neither refused nor listened on.
    let bound = !refused
        && entry.as_ref().is_some_and(|entry| {
            status.is_some_and(|status| {
                status.listening.iter().any(|listen| listen.entry == *entry && !listen.bound.is_empty())
            })
        });
    let state = match (ticked, net.enabled, bound) {
        (false, _, _) => None,
        (true, false, _) => Some((t!("settings-listen-off"), colors.description)),
        (true, true, true) => Some((t!("settings-listen-bound"), colors.success)),
        (true, true, false) => Some((t!("settings-listen-not-bound"), colors.warning)),
    };
    let listen = net.listen.clone();
    // The whole line is the target, not only the box.
    let toggle = move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut gpui_kit::App| {
        let mut listen = listen.clone();
        match (&entry, !ticked) {
            (Some(entry), false) => listen.retain(|e| e != entry),
            (None, true) => listen.push(format!("{name}:{port}")),
            _ => return,
        }
        with_shell(cx, move |shell, cx| shell.edit_daemon(vec![daemon_set(&["net", "listen"], listen)], cx));
    };
    h_flex()
        .id(("network-row", index))
        .debug_selector(move || format!("network-{index}"))
        .min_h(rems_from_px(40.))
        .px_4()
        .py(rems_from_px(6.))
        .gap_3()
        .items_center()
        .cursor_pointer()
        .hover(|this| this.bg(colors.selected.opacity(0.5)))
        .on_click(toggle)
        .child(Checkbox::new(("network", index)).checked(ticked))
        .child(div().flex_none().w(rems_from_px(130.)).text_sm().child(label))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family(font.clone())
                .text_size(rems_from_px(13.))
                .text_color(colors.description)
                .child(addrs),
        )
        .children(state.map(|(word, color)| div().flex_none().text_xs().text_color(color).child(word)))
        .into_any_element()
}
