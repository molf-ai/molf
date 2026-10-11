//! Daemon · Remote access (C13, MB4, MB5): the switch, where the daemon
//! listens, the paired phones and pairing a new one. The switch and the
//! list of interfaces are `remote` in `daemon.json`; what is bound and who
//! is connected is asked of the daemon when the page opens and after each
//! change — the network side settles on its own thread, so a moment later.

use std::time::Duration;

use gpui_kit::component::{
    Disableable as _, Icon, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogFooter,
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Entity, IntoElement, ParentElement as _, SharedString, Styled as _,
    Subscription, Window, div, prelude::*,
};
use molf_proto::{Call, CallResult, DeviceInfo, RemoteStatus};

use super::{
    SettingsView, daemon_set, mono,
    widgets::{Colors, caption_text, card, note, row, switch},
    with_shell,
};
use crate::gui::scale::rems_from_px;
use crate::{
    assets::Glyph,
    gui::{pairing, shell},
    t,
};

/// The port a new entry gets when the person names only an interface.
const DEFAULT_PORT: u16 = 7337;

pub struct State {
    add: Entity<InputState>,
    status: Option<RemoteStatus>,
    devices: Option<Vec<DeviceInfo>>,
    /// The revision of `daemon.json` the status was asked after.
    seen: u64,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>, subscriptions: &mut Vec<Subscription>) -> Self {
        let add = cx.new(|cx| InputState::new(window, cx).placeholder("wlan0:7337"));
        subscriptions.push(cx.subscribe_in(&add, window, |view, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                view.add_listen(window, cx);
            }
        }));
        Self { add, status: None, devices: None, seen: 0 }
    }

    /// What is bound, who is connected, which phones are paired.
    pub fn ask(&mut self, cx: &mut Context<SettingsView>) {
        let view = cx.weak_entity();
        shell::later(cx, move |shell, _| {
            let status = view.clone();
            shell.request(shell.settings_computer(), Call::RemoteStatus, move |_, result, cx| {
                if let CallResult::RemoteStatus(found) = result {
                    let _ = status.update(cx, |view, cx| {
                        view.remote.status = Some(found);
                        cx.notify();
                    });
                }
            });
            shell.request(shell.settings_computer(), Call::ListDevices, move |_, result, cx| {
                if let CallResult::Devices { devices } = result {
                    let _ = view.update(cx, |view, cx| {
                        view.remote.devices = Some(devices);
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
            let _ = view.update(cx, |view, cx| view.remote.ask(cx));
        })
        .detach();
    }
}

impl SettingsView {
    fn add_listen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entry = self.remote.add.read(cx).value().trim().to_string();
        if entry.is_empty() {
            return;
        }
        // An interface alone is that interface on the usual port.
        let entry = if entry.contains(':') { entry } else { format!("{entry}:{DEFAULT_PORT}") };
        let shell = shell::shell(cx);
        let Some(daemon) = shell.read(cx).daemon_settings() else { return };
        let mut listen = daemon.settings.remote.listen.clone();
        if !listen.contains(&entry) {
            listen.push(entry);
        }
        self.remote.add.update(cx, |input, cx| input.set_value("", window, cx));
        with_shell(cx, move |shell, cx| shell.edit_daemon(vec![daemon_set(&["remote", "listen"], listen)], cx));
    }

    pub(super) fn remote_page(&mut self, colors: Colors, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let shell = shell::shell(cx);
        let revision = shell.read(cx).daemon_settings_revision();
        if revision != self.remote.seen {
            self.remote.seen = revision;
            self.remote.ask_soon(cx);
        }
        let Some(daemon) = shell.read(cx).daemon_settings() else {
            return div().text_sm().text_color(colors.description).child(t!("settings-daemon-away")).into_any_element();
        };
        let remote = daemon.settings.remote.clone();
        let font = mono(cx);
        let status = self.remote.status.clone();

        let summary = if remote.enabled {
            let bound: Vec<String> = status
                .iter()
                .flat_map(|status| status.listening.iter())
                .filter(|listen| !listen.bound.is_empty())
                .map(|listen| listen.entry.clone())
                .collect();
            let connected = status.as_ref().map_or(0, |status| status.connected);
            if bound.is_empty() {
                t!("settings-remote-nothing-bound", devices = connected)
            } else {
                t!("settings-remote-listening", entries = bound.join(", "), devices = connected)
            }
        } else {
            t!("settings-remote-off")
        };
        let top = card(
            colors,
            [
                row(
                    colors,
                    t!("settings-listen"),
                    Some(t!("settings-listen-about").into()),
                    switch("remote-enabled", t!("settings-listen"), remote.enabled, |on, _, cx| {
                        with_shell(cx, move |shell, cx| {
                            shell.edit_daemon(vec![daemon_set(&["remote", "enabled"], on)], cx)
                        })
                    }),
                ),
                div()
                    .px_4()
                    .py(rems_from_px(10.))
                    .text_xs()
                    .line_height(rems_from_px(17.))
                    .text_color(if remote.enabled { colors.text } else { colors.description })
                    .debug_selector(|| "remote-summary".into())
                    .child(summary)
                    .into_any_element(),
            ],
        );

        let entries = remote.listen.clone();
        let rows = entries.iter().enumerate().map(|(index, entry)| {
            let bound: Vec<String> = status
                .as_ref()
                .and_then(|status| status.listening.iter().find(|listen| listen.entry == *entry))
                .map(|listen| listen.bound.clone())
                .unwrap_or_default();
            let state = if !remote.enabled {
                t!("settings-listen-off")
            } else if bound.is_empty() {
                t!("settings-listen-not-bound")
            } else {
                t!("settings-listen-bound")
            };
            let rest: Vec<String> = entries.iter().filter(|other| *other != entry).cloned().collect();
            // A wired interface easily has an IPv4 and several IPv6
            // addresses: they wrap under each other rather than push the
            // state and the button out of the card.
            h_flex()
                .min_h(rems_from_px(48.))
                .py(rems_from_px(8.))
                .pl_4()
                .pr_2()
                .gap_3()
                .items_center()
                .child(div().flex_none().w(rems_from_px(150.)).font_family(font.clone()).text_sm().child(entry.clone()))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .flex_wrap()
                        .gap_x_3()
                        .gap_y(rems_from_px(2.))
                        .font_family(font.clone())
                        .text_size(rems_from_px(13.))
                        .text_color(colors.description)
                        .children(bound.into_iter().map(|address| div().child(address))),
                )
                .child(div().flex_none().text_xs().text_color(colors.description).child(state))
                .child(
                    Button::new(("remove-listen", index))
                        .icon(Icon::new(Glyph::X).size_3())
                        .ghost()
                        .xsmall()
                        .tooltip(t!("settings-listen-remove"))
                        .accessibility_label(t!("settings-listen-remove"))
                        .on_click(move |_, _, cx| {
                            let rest = rest.clone();
                            with_shell(cx, move |shell, cx| {
                                shell.edit_daemon(vec![daemon_set(&["remote", "listen"], rest)], cx)
                            })
                        }),
                )
                .into_any_element()
        });
        let interfaces = status.as_ref().map(|status| status.interfaces.clone()).unwrap_or_default();
        let add_input = self.remote.add.clone();
        let pick = Button::new("pick-interface")
            .icon(Icon::new(Glyph::ChevronDown).size_3p5())
            .ghost()
            .small()
            .tooltip(t!("settings-listen-pick"))
            .accessibility_label(t!("settings-listen-pick"))
            .disabled(interfaces.is_empty())
            .dropdown_menu(move |mut menu, _, _| {
                for interface in &interfaces {
                    let entry = format!("{}:{DEFAULT_PORT}", interface.name);
                    let label = format!("{} · {}", interface.name, interface.addrs.join(", "));
                    let input = add_input.clone();
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        input.update(cx, |input, cx| input.set_value(entry.clone(), window, cx));
                    }));
                }
                menu
            });
        let add = Button::new("add-listen")
            .label(t!("settings-listen-add"))
            .small()
            .h(rems_from_px(32.))
            .on_click(cx.listener(|view, _, window, cx| view.add_listen(window, cx)));
        let add_row = v_flex()
            .px_4()
            .pt(rems_from_px(10.))
            .pb_3()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.remote.add).font_family(font.clone()).suffix(pick)))
                    .child(add),
            )
            .child(
                div()
                    .text_xs()
                    .line_height(rems_from_px(17.))
                    .text_color(colors.description)
                    .child(t!("settings-listen-add-about")),
            )
            .into_any_element();
        let interfaces_card = card(colors, rows.chain(std::iter::once(add_row)));

        let devices = self.remote.devices.clone();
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
        let devices_block = v_flex()
            .gap_2()
            .child(
                h_flex()
                    .px_1()
                    .items_center()
                    .child(div().flex_1().child(caption_text(colors, t!("settings-paired-devices"))))
                    .child(pair),
            )
            .when(!device_rows.is_empty(), |this| this.child(card(colors, device_rows)))
            .child(note(colors, t!("settings-revoke-note")));

        let _ = window;
        v_flex()
            .gap_6()
            .child(top)
            .child(
                v_flex()
                    .gap_6()
                    .when(!remote.enabled, |this| this.opacity(0.45))
                    .child(
                        v_flex().gap_2().child(caption_text(colors, t!("settings-interfaces"))).child(interfaces_card),
                    )
                    .child(devices_block),
            )
            .into_any_element()
    }

    fn device_row(&self, device: &DeviceInfo, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
        let font = mono(cx);
        let fingerprint = device.fingerprint.clone();
        let name = device.name.clone();
        let exact = SharedString::from(crate::devices::dates(device));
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
                                    .child(crate::devices::short(&device.fingerprint)),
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
                            .child(crate::devices::paired_ago(device))
                            .child("·")
                            .child(
                                div()
                                    .when(device.connected, |this| this.text_color(colors.success))
                                    .child(crate::devices::seen_ago(device)),
                            ),
                    ),
            )
            .child(menu)
            .into_any_element()
    }
}

/// Revoke asks: the phone loses this computer until it scans a new code.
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
                                    shell.settings_computer(),
                                    Call::RevokeDevice { fingerprint },
                                    move |shell, result, cx| {
                                        if let CallResult::Error(error) = result {
                                            shell.notice(crate::errors::describe(&error), cx);
                                        }
                                        view.update(cx, |view, cx| view.remote.ask(cx));
                                    },
                                );
                            });
                        },
                    )),
            )
    });
}
