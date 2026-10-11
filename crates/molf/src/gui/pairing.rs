//! Pairing a phone (MB4): the dialog with the code, over the settings
//! window's Remote access page, where the paired phones are listed.
//!
//! The dialog asks the daemon for a code the moment it opens and shows the
//! link as a QR — drawn module by module, no image. What ends a code is the
//! daemon: `PairingClosed` says paired, failed or expired. Expired and
//! failed bring a new code at once — the person keeps pointing the camera,
//! and a failed one says why first; only "paired" ends the dialog's work.
//! Nothing here ticks: the code is replaced when the daemon says it is
//! gone, not on a timer of the window's.

use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{
    App, ClipboardItem, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, canvas, div, fill, prelude::*, px, rgb,
};
use molf_proto::{Call, CallResult, ErrorCode, PairingClosedReason};

use super::shell::{self, ShellEvent};
use crate::gui::scale::{rems_from_px, scaled_px};
use crate::{assets::Glyph, t};

/// The light card the code sits on and the modules' colour: a scanner wants
/// dark on light whatever the theme, so these are not the theme's.
const CARD: u32 = 0xfffcf0;
const MODULE: u32 = 0x100f0f;
const QR_SIDE: f32 = 188.;

enum State {
    Opening,
    Open { id: u64, link: String, addrs: Vec<String> },
    Paired { name: Option<String> },
    Refused(String),
}

pub struct PairingView {
    state: State,
    /// The last code was refused: a phone brought a wrong one.
    failed: bool,
    /// "The phone cannot connect?" is open.
    help: bool,
    _subscription: gpui_kit::Subscription,
}

impl EventEmitter<()> for PairingView {}

/// `daemon::PairPhone`: the settings window at Remote access, and the
/// dialog over it.
pub fn pair_phone(cx: &mut App) {
    super::settings::open(Some(super::settings::Section::Remote), cx);
    let Some((handle, _)) = shell::shell(cx).read(cx).settings_window() else { return };
    let _ = handle.update(cx, |_, window, cx| open_pairing(window, cx));
}

pub fn open_pairing(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let shell = shell::shell(cx);
        let subscription = cx.subscribe(&shell, |this: &mut PairingView, _, event, cx| {
            // Only the code on screen. A new code replaces the previous one,
            // and the daemon closes that one with `Expired` right before it
            // answers with the new; without the check the fresh code would
            // be taken for the expired one.
            let ShellEvent::PairingClosed { id, reason } = event else { return };
            if !matches!(this.state, State::Open { id: shown, .. } if shown == *id) {
                return;
            }
            match reason {
                PairingClosedReason::Paired => {
                    this.state = State::Paired { name: None };
                    PairingView::ask_name(cx.entity(), cx);
                }
                PairingClosedReason::Failed => {
                    this.failed = true;
                    PairingView::ask(cx.entity(), cx);
                }
                PairingClosedReason::Expired => PairingView::ask(cx.entity(), cx),
            }
            cx.notify();
        });
        PairingView { state: State::Opening, failed: false, help: false, _subscription: subscription }
    });
    PairingView::ask(view.clone(), cx);
    let content = view.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        let view = content.clone();
        let title = match view.read(cx).state {
            State::Paired { .. } => t!("pair-paired-title"),
            _ => t!("pair-title"),
        };
        dialog
            .title(SharedString::from(title))
            .w(scaled_px(640., window))
            .content(move |content, _, _| content.child(view.clone()))
    });
}

impl PairingView {
    /// A code from the daemon.
    fn ask(view: Entity<Self>, cx: &mut App) {
        let weak = view.downgrade();
        shell::later(cx, move |shell, _| {
            shell.request(shell.settings_computer(), Call::OpenPairing, move |_, result, cx| {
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

    /// The phone that just paired, by the name it gave: the newest device.
    fn ask_name(view: Entity<Self>, cx: &mut App) {
        let weak = view.downgrade();
        shell::later(cx, move |shell, _| {
            shell.request(shell.settings_computer(), Call::ListDevices, move |_, result, cx| {
                let CallResult::Devices { devices } = result else { return };
                let newest = devices.into_iter().max_by_key(|device| device.paired_at).map(|device| device.name);
                let _ = weak.update(cx, |view, cx| {
                    if let State::Paired { name } = &mut view.state {
                        *name = newest;
                        cx.notify();
                    }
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
                let origin = bounds.origin + gpui_kit::point(cell * 4., cell * 4.);
                for (index, colour) in modules.iter().enumerate() {
                    if *colour != qrcode::Color::Dark {
                        continue;
                    }
                    let (x, y) = ((index % width) as f32, (index / width) as f32);
                    let at = gpui_kit::Bounds::new(
                        origin + gpui_kit::point(cell * x, cell * y),
                        gpui_kit::size(cell + px(0.5), cell + px(0.5)),
                    );
                    window.paint_quad(fill(at, rgb(MODULE)));
                }
            },
        )
        .size(rems_from_px(QR_SIDE))
        .rounded_md()
    }
}

impl Render for PairingView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, strong, danger, success, line, control) =
            (theme.muted_foreground, theme.foreground, theme.danger, theme.success, theme.secondary, theme.secondary);
        let mono: SharedString = shell::shell(cx).read(cx).settings().terminal.font_family.clone().into();
        let paired = matches!(self.state, State::Paired { .. });
        let footer = Button::new(if paired { "pair-done" } else { "pair-cancel" })
            .label(if paired { t!("pair-done") } else { t!("dialog-cancel") })
            .when(paired, |this| this.primary())
            .small()
            .on_click(|_, window, cx| window.close_dialog(cx));
        let step = |n: &'static str, text: String| {
            h_flex()
                .gap_3()
                .items_start()
                .child(
                    div()
                        .size(rems_from_px(22.))
                        .flex_none()
                        .rounded_full()
                        .bg(control)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child(n),
                )
                .child(div().flex_1().min_w_0().text_sm().child(text))
        };
        let body: gpui_kit::AnyElement = match &self.state {
            State::Opening => div().text_sm().child(t!("pair-opening")).into_any_element(),
            State::Open { link, addrs, .. } => {
                let copied = link.clone();
                let view = cx.entity();
                let help = self.help;
                v_flex()
                    .gap_4()
                    .child(
                        h_flex()
                            .gap_6()
                            .items_start()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_4()
                                    .child(step("1", t!("pair-step-open")))
                                    .child(step("2", t!("pair-step-tap")))
                                    .child(step("3", t!("pair-step-scan")))
                                    .when(self.failed, |this| {
                                        this.child(
                                            div()
                                                .px_3()
                                                .py(rems_from_px(10.))
                                                .rounded(rems_from_px(6.))
                                                .bg(danger.opacity(0.12))
                                                .text_color(danger)
                                                .text_size(rems_from_px(13.))
                                                .debug_selector(|| "pair-failed".into())
                                                .child(t!("pair-failed")),
                                        )
                                    }),
                            )
                            .child(
                                v_flex()
                                    .flex_none()
                                    .items_center()
                                    .gap_2()
                                    .child(div().debug_selector(|| "pair-qr".into()).child(Self::qr(link)))
                                    .child(div().text_xs().text_color(muted).child(t!("pair-fresh"))),
                            ),
                    )
                    .child(
                        v_flex()
                            .pt_3()
                            .gap(rems_from_px(10.))
                            .border_t_1()
                            .border_color(line)
                            .child(
                                h_flex().child(
                                    h_flex()
                                        .id("pair-help")
                                        .debug_selector(|| "pair-help".into())
                                        .gap(rems_from_px(6.))
                                        .items_center()
                                        .cursor_pointer()
                                        .text_size(rems_from_px(13.))
                                        .on_click(move |_, _, cx| {
                                            view.update(cx, |view, cx| {
                                                view.help = !view.help;
                                                cx.notify();
                                            })
                                        })
                                        .child(
                                            Icon::new(if help { Glyph::ChevronDown } else { Glyph::ChevronRight })
                                                .size_3(),
                                        )
                                        .child(t!("pair-cannot-connect")),
                                ),
                            )
                            .when(help, |this| {
                                this.child(
                                    v_flex()
                                        .pl(rems_from_px(18.))
                                        .gap_2()
                                        .text_size(rems_from_px(13.))
                                        .text_color(muted)
                                        .child(t!("pair-reach"))
                                        .child(h_flex().gap_4().font_family(mono.clone()).text_color(strong).children(
                                            addrs.iter().map(|addr| {
                                                div().debug_selector(|| "pair-addr".into()).child(addr.clone())
                                            }),
                                        ))
                                        .child(
                                            h_flex()
                                                .gap_2()
                                                .items_center()
                                                .child(
                                                    Button::new("pair-copy")
                                                        .label(t!("pair-copy-link"))
                                                        .small()
                                                        .on_click(move |_, _, cx| {
                                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                                copied.clone(),
                                                            ));
                                                            shell::later(cx, |shell, cx| {
                                                                shell.inform(t!("pair-link-copied"), cx)
                                                            });
                                                        }),
                                                )
                                                .child(t!("pair-copy-why")),
                                        ),
                                )
                            }),
                    )
                    .into_any_element()
            }
            State::Paired { name } => v_flex()
                .pt_4()
                .pb_1()
                .gap_3()
                .items_center()
                .child(
                    div()
                        .size(rems_from_px(48.))
                        .rounded_full()
                        .bg(success.opacity(0.15))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::new(Glyph::Check).size_6().text_color(success)),
                )
                .child(
                    div()
                        .text_size(rems_from_px(15.))
                        .text_color(strong)
                        .debug_selector(|| "pair-paired".into())
                        .child(match name {
                            Some(name) => t!("pair-paired-name", name = name.as_str()),
                            None => t!("pair-paired"),
                        }),
                )
                .child(div().text_size(rems_from_px(13.)).text_color(muted).child(t!("pair-paired-about")))
                .into_any_element(),
            State::Refused(text) => {
                div().text_sm().debug_selector(|| "pair-refused".into()).child(text.clone()).into_any_element()
            }
        };
        let id = if paired { "pair-done" } else { "pair-cancel" };
        v_flex()
            .gap_4()
            .child(body)
            .child(h_flex().justify_end().child(div().debug_selector(move || id.into()).child(footer)))
    }
}
