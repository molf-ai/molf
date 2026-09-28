//! Pairing a phone from the window (MB4): the dialog with the code, and the
//! list of paired devices with a Revoke on each.
//!
//! The sheet asks the daemon for a code the moment it opens and shows the
//! link as a QR — drawn module by module, no image — beside three steps,
//! with the addresses the daemon listens on, as the macOS design draws it.
//! What ends a code is the daemon: `PairingClosed` says paired, failed or
//! expired. An expired code is replaced by a fresh one while the sheet is
//! open; a failed one is said, with a new code on offer.

use gpui::{
    App, ClipboardItem, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, canvas, div, fill, prelude::*, px, rgb,
};
use gpui_component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use molf_proto::{Call, CallResult, DeviceInfo, ErrorCode, PairingClosedReason};

use super::shell::{self, ShellEvent};
use crate::t;

/// The light card the code sits on and the modules' colour: a scanner wants
/// dark on light whatever the theme, so these are not the theme's.
const CARD: u32 = 0xffffff;
const MODULE: u32 = 0x100f0f;
const QR_SIDE: f32 = 176.;

enum State {
    Opening,
    Open { id: u64, link: String, addrs: Vec<String> },
    Closed(PairingClosedReason),
    Refused(String),
}

pub struct PairingView {
    state: State,
    _subscription: gpui::Subscription,
}

impl EventEmitter<()> for PairingView {}

pub fn open_pairing(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let shell = shell::shell(cx);
        let subscription = cx.subscribe(&shell, |this: &mut PairingView, _, event, cx| {
            // Only the code on screen. "New code" replaces the previous one,
            // and the daemon closes that one with `Expired` right before it
            // answers with the new; the answer is handled at once and the
            // closing on the next flush, so without the check the fresh code
            // showed as expired.
            if let ShellEvent::PairingClosed { id, reason } = event
                && matches!(this.state, State::Open { id: shown, .. } if shown == *id)
            {
                if *reason == PairingClosedReason::Expired {
                    this.state = State::Opening;
                    let view = cx.entity();
                    cx.defer(move |cx| PairingView::ask(&view, cx));
                } else {
                    this.state = State::Closed(*reason);
                }
                cx.notify();
            }
        });
        PairingView { state: State::Opening, _subscription: subscription }
    });
    PairingView::ask(&view, cx);
    let content = view.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let view = content.clone();
        dialog
            .w(px(480.))
            .margin_top(px(96.))
            .bg(super::chrome::chrome(cx).capsule)
            .close_button(false)
            .content(move |content, _, _| content.child(view.clone()))
    });
}

impl PairingView {
    /// A code from the daemon. Also what "New code" does.
    fn ask(view: &Entity<Self>, cx: &mut App) {
        let weak = view.downgrade();
        shell::later(cx, move |shell, _| {
            shell.request(Call::OpenPairing, move |_, result, cx| {
                let _ = weak.update(cx, |view, cx| {
                    view.state = match result {
                        CallResult::PairingOpened { id, link, addrs, .. } => State::Open { id, link, addrs },
                        CallResult::Error(error) => State::Refused(match error.reason() {
                            Some(molf_proto::RefusedReason::RemoteDisabled) => t!("pair-remote-disabled"),
                            Some(molf_proto::RefusedReason::NoAddress) => t!("pair-no-address"),
                            _ => crate::errors::describe(&error),
                        }),
                        _ => State::Refused(crate::errors::describe(&molf_proto::CallError::new(ErrorCode::Unknown))),
                    };
                    cx.notify();
                });
            });
        });
    }

    fn qr(link: &str) -> impl IntoElement {
        let (modules, width) = match qrcode::QrCode::new(link.as_bytes()) {
            Ok(code) => (code.to_colors(), code.width()),
            Err(error) => {
                tracing::warn!("the pairing link does not fit a QR code: {error}");
                (Vec::new(), 0)
            }
        };
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                window.paint_quad(fill(bounds, rgb(CARD)));
                if width == 0 {
                    return;
                }
                // Four modules of quiet zone, as the standard asks.
                let cell = bounds.size.width / (width as f32 + 8.);
                let origin = bounds.origin + gpui::point(cell * 4., cell * 4.);
                for (index, colour) in modules.iter().enumerate() {
                    if *colour != qrcode::Color::Dark {
                        continue;
                    }
                    let (x, y) = ((index % width) as f32, (index / width) as f32);
                    let at = gpui::Bounds::new(
                        origin + gpui::point(cell * x, cell * y),
                        gpui::size(cell + px(0.5), cell + px(0.5)),
                    );
                    window.paint_quad(fill(at, rgb(MODULE)));
                }
            },
        )
        .size(px(QR_SIDE))
        .rounded_md()
    }
}

impl Render for PairingView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = super::chrome::chrome(cx);
        let secondary = c.secondary;
        let done = Button::new("pair-done").label(t!("pair-done")).primary().small().on_click(|_, window, cx| {
            window.close_dialog(cx);
        });
        let new_code = |cx: &mut Context<Self>| {
            let view = cx.entity();
            Button::new("pair-new-code").label(t!("pair-new-code")).on_click(move |_, _, cx| {
                view.update(cx, |this, cx| {
                    this.state = State::Opening;
                    cx.notify();
                });
                PairingView::ask(&view, cx);
            })
        };
        let step = |n: &'static str, text: String| {
            h_flex()
                .gap(px(8.))
                .items_start()
                .child(div().flex_none().text_color(secondary).child(n))
                .child(div().min_w_0().child(text))
        };
        let mut copy = None;
        let body: gpui::AnyElement = match &self.state {
            State::Opening => div().child(t!("pair-opening")).into_any_element(),
            State::Open { link, addrs, .. } => {
                let copied = link.clone();
                copy = Some(Button::new("pair-copy").label(t!("pair-copy-link")).small().on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    shell::later(cx, |shell, cx| shell.inform(t!("pair-link-copied"), cx));
                }));
                v_flex()
                    .gap(px(14.))
                    .child(
                        h_flex()
                            .gap(px(20.))
                            .items_center()
                            .child(
                                div()
                                    .flex_none()
                                    .debug_selector(|| "pair-qr".into())
                                    .rounded(px(12.))
                                    .overflow_hidden()
                                    .child(Self::qr(link)),
                            )
                            .child(
                                v_flex()
                                    .gap(px(10.))
                                    .min_w_0()
                                    .line_height(px(17.))
                                    .child(step("1", t!("pair-step-open")))
                                    .child(step("2", t!("pair-step-tap")))
                                    .child(step("3", t!("pair-step-point"))),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .text_size(px(11.))
                            .line_height(px(15.))
                            .text_color(secondary)
                            .child(t!("pair-reach"))
                            .child(h_flex().flex_wrap().gap_x(px(12.)).children(addrs.iter().map(|addr| {
                                div().debug_selector(|| "pair-addr".into()).text_color(c.text).child(addr.clone())
                            }))),
                    )
                    .into_any_element()
            }
            State::Closed(PairingClosedReason::Paired) => {
                div().debug_selector(|| "pair-paired".into()).child(t!("pair-paired")).into_any_element()
            }
            State::Closed(reason) => {
                let text = match reason {
                    PairingClosedReason::Failed => t!("pair-failed"),
                    _ => t!("pair-expired"),
                };
                v_flex()
                    .gap_3()
                    .items_start()
                    .child(div().debug_selector(|| "pair-closed".into()).child(text))
                    .child(div().debug_selector(|| "pair-new-code".into()).child(new_code(cx)))
                    .into_any_element()
            }
            State::Refused(text) => {
                div().debug_selector(|| "pair-refused".into()).child(text.clone()).into_any_element()
            }
        };
        v_flex()
            .gap(px(14.))
            .text_size(px(13.))
            .child(div().font_weight(gpui::FontWeight::BOLD).child(t!("pair-title")))
            .child(body)
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .children(copy)
                    .child(div().debug_selector(|| "pair-done".into()).child(done)),
            )
    }
}

// ------------------------------------------------------------------ devices

pub struct DevicesView {
    devices: Option<Vec<DeviceInfo>>,
}

impl EventEmitter<()> for DevicesView {}

pub fn open_devices(window: &mut Window, cx: &mut App) {
    let view = cx.new(|_| DevicesView { devices: None });
    DevicesView::ask(&view, cx);
    let content = view.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let view = content.clone();
        dialog
            .title(SharedString::from(t!("devices-title")))
            .w(px(560.))
            .content(move |content, _, _| content.child(view.clone()))
    });
}

impl DevicesView {
    fn ask(view: &Entity<Self>, cx: &mut App) {
        let weak = view.downgrade();
        shell::later(cx, move |shell, _| {
            shell.request(Call::ListDevices, move |shell, result, cx| match result {
                CallResult::Devices { devices } => {
                    let _ = weak.update(cx, |view, cx| {
                        view.devices = Some(devices);
                        cx.notify();
                    });
                }
                CallResult::Error(error) => shell.notice(crate::errors::describe(&error), cx),
                _ => {}
            });
        });
    }

    fn revoke(view: Entity<Self>, fingerprint: String, cx: &mut App) {
        shell::later(cx, move |shell, _| {
            shell.request(Call::RevokeDevice { fingerprint }, move |shell, result, cx| {
                if let CallResult::Error(error) = result {
                    shell.notice(crate::errors::describe(&error), cx);
                }
                DevicesView::ask(&view, cx);
            });
        });
    }
}

impl Render for DevicesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let mono: SharedString = shell::shell(cx).read(cx).settings().terminal.font_family.clone().into();
        let rows: Vec<gpui::AnyElement> = match &self.devices {
            None => Vec::new(),
            Some(devices) if devices.is_empty() => {
                vec![div().text_sm().text_color(muted).child(t!("devices-none")).into_any_element()]
            }
            Some(devices) => devices
                .iter()
                .map(|device| {
                    let fingerprint = device.fingerprint.clone();
                    let view = cx.entity();
                    let short = crate::devices::short(&device.fingerprint);
                    h_flex()
                        .gap_3()
                        .items_center()
                        .child(
                            v_flex()
                                .flex_grow(1.)
                                .min_w_0()
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_sm()
                                                .debug_selector(|| "device-name".into())
                                                .child(device.name.clone()),
                                        )
                                        .child(
                                            div().text_xs().font_family(mono.clone()).text_color(muted).child(short),
                                        ),
                                )
                                .child(div().text_xs().text_color(muted).child(crate::devices::dates(device))),
                        )
                        .child(
                            div().debug_selector(|| "device-revoke".into()).child(
                                Button::new(SharedString::from(format!("revoke-{}", device.fingerprint)))
                                    .label(t!("devices-revoke"))
                                    .danger()
                                    .small()
                                    .on_click(move |_, _, cx| {
                                        DevicesView::revoke(view.clone(), fingerprint.clone(), cx)
                                    }),
                            ),
                        )
                        .into_any_element()
                })
                .collect(),
        };
        v_flex().gap_4().child(v_flex().gap_3().children(rows)).child(
            h_flex()
                .justify_end()
                .gap_2()
                .child(Button::new("devices-pair").label(t!("devices-pair")).on_click(|_, window, cx| {
                    window.close_dialog(cx);
                    window.defer(cx, open_pairing);
                }))
                .child(Button::new("devices-done").label(t!("pair-done")).primary().on_click(|_, window, cx| {
                    window.close_dialog(cx);
                })),
        )
    }
}
