//! What the window says of itself, with no strip of its own (D287, D289):
//! the sidebar toggle and the window's number at the top of the sidebar —
//! or, with none, at the start of the island's tab bar — the rest at the
//! end of the island's tab bar; the line at the island's foot about what is
//! in front; the empty island; the line about this machine's daemon, and
//! the panel for a daemon of another build.

use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{AnyElement, App, Context, SharedString, div, prelude::*, px};
use molf_keymap::actions::{settings as settings_actions, workspace as ws_actions};
use molf_layout::{Place, WindowId};
use molf_settings::gui::Side as SidebarSide;

use super::{Frame, WindowView};
use crate::gui::look::{self, AgentLook};
use crate::gui::scale::{rems_from_px, scaled_px};
use crate::gui::{
    host::status::Action,
    plus::{Entry, Start},
    shell::{self, Dragged, Shell},
    table::LOCAL,
    voice,
};
use crate::t;

pub(crate) fn window_title(shell: &Shell, window: WindowId) -> String {
    let model = shell.model().window(window);
    let numbered = shell.model().windows().len() > 1;
    let number = model.map_or(1, |w| w.number);
    match model.and_then(|w| w.space()) {
        Some(space) => {
            let name = shell.space_name(space);
            if numbered {
                t!("window-title-project-numbered", project = name, n = number)
            } else {
                t!("window-title-project", project = name)
            }
        }
        None if numbered => t!("window-title-numbered", n = number),
        None => t!("window-title"),
    }
}

impl WindowView {
    /// The sidebar toggle and, with two windows or more, which one this is.
    /// `in_sidebar`: at the top of the sidebar, which always has the toggle;
    /// on the island it is here only when the list's edge is the left one.
    pub(super) fn lead(&self, shell: &Shell, in_sidebar: bool, cx: &App) -> Vec<AnyElement> {
        let chrome = look::Chrome::of(cx.theme());
        let side = shell.settings().sidebar.side;
        let toggle = (in_sidebar || side == SidebarSide::Left).then(|| sidebar_toggle(side));
        // With two windows or more each says which it is, as the list does.
        let model = shell.model();
        let badge_number = (model.windows().len() > 1).then(|| model.window(self.id).map(|w| w.number)).flatten();
        let window_badge = badge_number.map(|n| {
            div()
                .flex_none()
                .px(rems_from_px(6.))
                .text_size(rems_from_px(look::TEXT_SMALL))
                .text_color(chrome.muted)
                .child(SharedString::from(t!("window-badge", n = n)))
                .into_any_element()
        });
        window_badge.into_iter().chain(toggle).collect()
    }

    /// The end of the island's tab bar: the way back for a moved-out
    /// terminal, the microphone, what is wrong with the configuration and
    /// with the daemon's files, the way into the settings window (C3, C12,
    /// C13), and with no sidebar shown the toggle when the list's edge is
    /// the right one.
    pub(super) fn trail(&self, shell: &Shell, sidebar: bool, cx: &App) -> Vec<AnyElement> {
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        let theme = cx.theme();
        let problems: Vec<(SharedString, SharedString)> = shell
            .config_problems()
            .iter()
            .map(|problem| {
                (crate::gui::problems::place(problem).into(), crate::gui::problems::message(&problem.kind).into())
            })
            // Every host's, not only the one the settings window is
            // about: the list beside shows all their sessions (D211), and
            // a broken file of any of them is this window's business.
            // With several hosts the place names whose (D258).
            .chain(shell.hosts().into_iter().flat_map(|host| {
                let name = shell.daemon_named(host);
                shell.daemon_problems_of(host).iter().map(move |problem| {
                    let place = crate::gui::problems::daemon_place(problem);
                    let place = match &name {
                        Some(name) => t!("problem-place-on", host = name.as_str(), place = place),
                        None => place,
                    };
                    (place.into(), crate::gui::problems::daemon_message(problem).into())
                })
            }))
            .collect();
        let count = problems.len();
        let muted = theme.muted_foreground;
        // A place in a file reads best in the terminal's own face.
        let mono: SharedString = shell.settings().terminal.font_family.clone().into();
        let badge = (count > 0).then(|| {
            Button::new("config-problems")
                .debug_selector(|| "config-problems".into())
                .label(SharedString::from(t!("config-problems", count = count)))
                .danger()
                .xsmall()
                .on_click(move |_, window, cx| {
                    let problems = problems.clone();
                    let mono = mono.clone();
                    window.open_dialog(cx, move |dialog, window, _| {
                        dialog.title(SharedString::from(t!("config-problems-title"))).w(scaled_px(720., window)).child(
                            v_flex().gap_1().children(problems.iter().map(|(place, message)| {
                                h_flex()
                                    .gap_2()
                                    .items_start()
                                    .text_sm()
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_family(mono.clone())
                                            .text_color(muted)
                                            .child(place.clone()),
                                    )
                                    .child(div().child(message.clone()))
                            })),
                        )
                    });
                })
                .into_any_element()
        });
        // The theme menu that used to sit here went once the settings window
        // had an Appearance page: two places for one choice, and the palette
        // icon hid the way to everything else.
        let settings = Button::new("open-settings")
            .icon(IconName::Settings)
            .ghost()
            .small()
            .accessibility_label(t!("cmd-settings-open"))
            .tooltip_with_action(t!("cmd-settings-open"), &settings_actions::Open, None)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(settings_actions::Open), cx));
        let settings = div().flex_none().debug_selector(|| "open-settings".into()).child(settings).into_any_element();
        let side = shell.settings().sidebar.side;
        let toggle = (!sidebar && side == SidebarSide::Right).then(|| sidebar_toggle(side));
        // The microphone is open, and every window says so (V5). Where the
        // target terminal is on screen, the pill in it says it; elsewhere a
        // small copy of the pill goes here.
        let model = shell.model();
        let dictation = shell
            .dictation()
            .filter(|dictation| !shows(model, self.id, dictation.target.session))
            .map(|dictation| voice::badge(dictation, cx).into_any_element());
        // A window with one terminal puts it back where it came from (W22).
        // Not `DetachTab`: that acts on the selected tab, and with the list
        // selected it would take the list out rather than the terminal back.
        let id = self.id;
        let reattach = model.reattach_target(id).map(|_| {
            Button::new("reattach")
                .icon(IconName::ArrowLeft)
                .ghost()
                .small()
                .accessibility_label(t!("window-reattach"))
                .tooltip(t!("window-reattach"))
                .on_click(move |_, _, cx| {
                    shell::later(cx, move |shell, cx| shell.apply(cx, |ws| drop(ws.reattach(id))))
                })
                .into_any_element()
        });
        let changes = crate::gui::changes::toggle_button(self.id, cx);
        reattach.into_iter().chain(dictation).chain(badge).chain([changes, settings]).chain(toggle).collect()
    }

    /// The line at the island's foot (D289): about the terminal in front —
    /// its host and whether it is reached, its folder, its agent — and the
    /// round trip to that host, which says how far away it is. Without a
    /// terminal, the host a new one would open on.
    pub(super) fn island_foot(&self, shell: &Shell, frame: &Frame, _cx: &App) -> Option<AnyElement> {
        let chrome = frame.chrome;
        let model = shell.model().window(self.id)?;
        let front = shell.front_of(self.id);
        // Without a terminal, the host the empty island offers one on.
        let host = front.map_or_else(|| shell.new_terminal_at(self.id, None).0, |key| key.host);
        let info = front.and_then(|key| shell.session(key));
        let reached = shell.connected_to(host);
        let small = rems_from_px(look::TEXT_SMALL);
        let segment = || h_flex().flex_none().gap(rems_from_px(5.)).items_center().min_w_0();
        let project = model.space().filter(|space| space.root.is_some() || shell.hosts().len() > 1).map(|space| {
            let name = shell.space_name(space);
            let folder = shell.space_folder(space);
            segment()
                .debug_selector(|| "foot-project".into())
                .children(folder.as_ref().map(|folder| {
                    crate::gui::sessions::project::mark(
                        &folder.icon,
                        folder.color,
                        &name,
                        shell.image_of(&folder.icon),
                        "foot-project-mark",
                    )
                }))
                .child(SharedString::from(name))
        });
        let host_segment = segment()
            .debug_selector(|| "foot-host".into())
            .child(div().flex_none().size(rems_from_px(6.)).rounded_full().bg(if reached {
                chrome.done
            } else {
                chrome.error
            }))
            .child(SharedString::from(shell.host_name(host)));
        let folder = info.map(|info| {
            let cwd = info.cwd.display_from(shell.home_of(host));
            segment().flex_shrink(1.).child(Icon::new(IconName::Folder).size(small).text_color(chrome.muted)).child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(SharedString::from(look::folder_tail(&cwd))),
            )
        });
        let agent = info.filter(|info| info.agent.is_some()).map(|info| {
            let look = AgentLook::of(info);
            let name = info.agent.as_ref().map(|agent| agent.name.clone()).unwrap_or_default();
            let (word, color) = state_word(look, &chrome);
            let word = crate::gui::look::background_status(info).or(word);
            segment()
                .child(look.glyph(&chrome, look::TEXT_SMALL, "foot-agent"))
                .child(SharedString::from(name))
                .children(word.map(|word| div().text_color(color).child(word)))
        });
        // How far away the host is, as the round trip of a call (D289): what
        // every keystroke there costs before its echo can come back.
        let rtt = shell.rtt(host).map(|rtt| {
            let ms = rtt.as_millis().max(1) as u64;
            div()
                .flex_none()
                .debug_selector(|| "foot-rtt".into())
                .text_color(chrome.rtt(rtt))
                .child(SharedString::from(t!("status-rtt", ms = ms)))
        });
        Some(
            h_flex()
                .debug_selector(|| "island-foot".into())
                .flex_none()
                .h(rems_from_px(look::STATUS_HEIGHT))
                .px(rems_from_px(12.))
                .gap(rems_from_px(16.))
                .items_center()
                .text_size(small)
                .text_color(chrome.muted)
                .children(project)
                .child(host_segment)
                .children(folder)
                .children(agent)
                .child(div().flex_1())
                .children(rtt)
                .into_any_element(),
        )
    }

    /// The island with nothing on it (D289): plain ways to start — the
    /// agents first, DeepSeek among them where its host has the key, less
    /// what the "+" leaves out (D460), then a worktree and a terminal —
    /// rather than the session list stretched across the window. A row or a
    /// tab let go on it opens there.
    pub(super) fn empty_island(&self, shell: &Shell, frame: &Frame, cx: &Context<Self>) -> AnyElement {
        let chrome = frame.chrome;
        // The bar a group's tabs would stand in, with what the window says
        // of itself: an empty island still has the way into the settings.
        let bar = h_flex()
            .h(rems_from_px(look::TAB_BAR_HEIGHT))
            .flex_none()
            .px(rems_from_px(6.))
            .gap(rems_from_px(2.))
            .items_center()
            .when(frame.lights, |bar| {
                let room = look::TRAFFIC_LIGHTS_SPACE - look::ISLAND_INSET - 1.0;
                bar.child(self.grip("grip-lights-empty", div().flex_none().w(px(room)).h_full()))
            })
            .children(if frame.lead { self.lead(shell, false, cx) } else { Vec::new() })
            .child(self.grip("grip-empty", div().flex_1().h_full()))
            .children(self.trail(shell, !frame.lead, cx));
        let middle = match self.other_build(shell, cx) {
            Some(panel) => panel,
            None => {
                let at = shell.new_terminal_at(self.id, None).0;
                let host = shell.host_name(at);
                let entry = |id: &'static str, label: String, key: Option<SharedString>| {
                    div()
                        .id(id)
                        .debug_selector(move || id.into())
                        .w(rems_from_px(340.))
                        .h(rems_from_px(34.))
                        .px(rems_from_px(12.))
                        .flex()
                        .items_center()
                        .gap(rems_from_px(10.))
                        .rounded(rems_from_px(look::ROW_RADIUS))
                        .text_size(rems_from_px(look::TEXT_BODY))
                        .text_color(chrome.secondary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(chrome.hover()).text_color(chrome.text))
                        .child(div().flex_1().child(SharedString::from(label)))
                        .children(key.map(|key| {
                            div()
                                .flex_none()
                                .text_size(rems_from_px(look::TEXT_SMALL))
                                .text_color(chrome.muted)
                                .child(key)
                        }))
                };
                let action =
                    |id: &'static str, label: String, key: Option<SharedString>, act: Box<dyn gpui_kit::Action>| {
                        entry(id, label, key)
                            .on_click(move |_, window, cx| window.dispatch_action(act.boxed_clone(), cx))
                    };
                // What the "+" leaves out, the island leaves out too (D460):
                // the person ticked it off as not theirs. The keys still
                // start it.
                let (agent, codex) = (Entry::Agent.shown(shell), Entry::Codex.shown(shell));
                // DeepSeek after Codex, as in the "+" menu (D459, D460): on
                // the first model, where the agent key would start —
                // nothing in front, so on the host named here.
                let deepseek = crate::gui::plus::first_model(shell, at).map(|model| {
                    let here = self.id;
                    entry("empty-new-deepseek", t!("island-empty-new-deepseek", host = host.as_str()), None).on_click(
                        move |_, _, cx| {
                            let start = Start::OpenRouter(model.clone());
                            shell::later(cx, move |shell, cx| shell.launch_front(here, start, cx));
                        },
                    )
                });
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap(rems_from_px(2.))
                    // Its middle a little above the island's: what the eye
                    // takes for the middle of a window.
                    .pb(rems_from_px(look::TAB_BAR_HEIGHT))
                    // The agent first: what the window is for (D318).
                    .children(shell.agent_command().filter(|_| agent).map(|_| {
                        action(
                            "empty-new-agent",
                            t!("island-empty-new-agent", host = host.as_str()),
                            frame.new_agent_key.clone(),
                            Box::new(ws_actions::NewAgent),
                        )
                    }))
                    // The other agent, as "+" offers it (D445).
                    .children(shell.codex_command().filter(|_| codex).map(|_| {
                        action(
                            "empty-new-codex",
                            t!("island-empty-new-codex", host = host.as_str()),
                            frame.new_codex_key.clone(),
                            Box::new(ws_actions::NewCodex),
                        )
                    }))
                    .children(deepseek)
                    .child(action(
                        "empty-new-worktree",
                        t!("island-empty-new-worktree"),
                        frame.new_worktree_key.clone(),
                        Box::new(ws_actions::NewWorktree),
                    ))
                    .child(action(
                        "empty-new-terminal",
                        t!("island-empty-new-terminal", host = host.as_str()),
                        frame.new_terminal_key.clone(),
                        Box::new(ws_actions::NewTerminal),
                    ))
                    .child(action(
                        "empty-resume",
                        t!("island-empty-resume"),
                        None,
                        Box::new(ws_actions::CommandPalette),
                    ))
                    .child(action(
                        "empty-open-project",
                        t!("island-empty-open-project"),
                        None,
                        Box::new(ws_actions::CommandPalette),
                    ))
                    .into_any_element()
            }
        };
        v_flex()
            .id("island-empty")
            .debug_selector(|| "island-empty".into())
            .size_full()
            .drag_over::<Dragged>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(|this, drag: &Dragged, window, cx| {
                let (dragged, id) = (*drag, this.id);
                this.end_drag(window, cx);
                shell::later(cx, move |shell, cx| shell.drop_at(dragged, Place::Window(id), cx));
            }))
            .child(bar)
            .child(div().flex_1().min_h_0().flex().child(middle))
            .into_any_element()
    }

    /// A daemon of another build here, with sessions, and this window has
    /// no terminal to show: the question on the island, not only at the
    /// foot of the list, since `molf DIR` from a hotkey otherwise opens a
    /// window with nothing in it (D223).
    pub(super) fn other_build(&self, shell: &Shell, cx: &App) -> Option<AnyElement> {
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        let status = shell.status(LOCAL);
        if status.action != Some(Action::Restart) {
            return None;
        }
        let window = shell.model().window(self.id)?;
        if window.groups().any(|group| group.tabs().iter().any(|tab| tab.session().is_some())) {
            return None;
        }
        let chrome = look::Chrome::of(cx.theme());
        let panel = div()
            .debug_selector(|| "other-build".into())
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                v_flex()
                    .w(rems_from_px(360.))
                    .gap_3()
                    .child(
                        div()
                            .text_size(rems_from_px(look::TEXT_BODY + 2.))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(chrome.text)
                            .child(SharedString::from(status.title)),
                    )
                    .children(status.detail.into_iter().map(|body| {
                        div()
                            .text_size(rems_from_px(look::TEXT_BODY))
                            .text_color(chrome.secondary)
                            .child(SharedString::from(body))
                    }))
                    .child(
                        h_flex().child(
                            Button::new("other-build-restart")
                                .debug_selector(|| "other-build-restart".into())
                                .label(crate::gui::host::status::label(Action::Restart))
                                .danger()
                                .small()
                                .on_click(|_, _, cx| shell::later(cx, |shell, cx| shell.retry_host(LOCAL, true, cx))),
                        ),
                    ),
            )
            .into_any_element();
        Some(panel)
    }

    /// What the window says when it has no daemon at all: only this
    /// machine's line is the window's to speak of, and of it only what leaves
    /// the window nothing to show; anything else is a line at the foot of the
    /// list, as for any host (D211). A banner over the window, so on macOS
    /// the window's buttons sit on it when `lights`.
    pub(super) fn status(&self, shell: &Shell, lights: bool, cx: &App) -> Option<AnyElement> {
        let status = shell.status(LOCAL);
        if !status.bar {
            return None;
        }
        let chrome = look::Chrome::of(cx.theme());
        Some(
            h_flex()
                .flex_none()
                .h(rems_from_px(look::ISLAND_INSET + 1. + look::TAB_BAR_HEIGHT))
                .pt(rems_from_px(look::ISLAND_INSET + 1.))
                .px(rems_from_px(look::SIDEBAR_PAD))
                .gap_3()
                .items_center()
                .text_size(rems_from_px(look::TEXT_BODY))
                .text_color(chrome.secondary)
                .when(lights, |line| {
                    let room = look::TRAFFIC_LIGHTS_SPACE - look::SIDEBAR_PAD;
                    line.child(self.grip("grip-status", div().flex_none().w(px(room)).h_full()))
                })
                .child(div().flex_1().child(status.title))
                .into_any_element(),
        )
    }
}

/// An agent's state in a word, and the colour it is said in.
fn state_word(look: AgentLook, chrome: &look::Chrome) -> (Option<String>, gpui_kit::Hsla) {
    match look {
        AgentLook::Working | AgentLook::Background => (Some(t!("agent-state-working")), chrome.working),
        AgentLook::NeedsYou => (Some(t!("agent-state-needs-you")), chrome.needs_you),
        AgentLook::Done => (Some(t!("agent-state-done")), chrome.done),
        AgentLook::Failed => (Some(t!("agent-state-failed")), chrome.error),
        AgentLook::Quiet => (Some(t!("agent-state-idle")), chrome.muted),
        AgentLook::Shell => (None, chrome.muted),
    }
}

/// The list has no key of its own to show it (W11), so without this button
/// a window whose list is folded — every moved-out window (W8) — gives no
/// hint that there is one.
fn sidebar_toggle(side: SidebarSide) -> AnyElement {
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    Button::new("toggle-sidebar")
        .icon(match side {
            SidebarSide::Left => IconName::PanelLeft,
            SidebarSide::Right => IconName::PanelRight,
        })
        .ghost()
        .small()
        .accessibility_label(t!("cmd-workspace-toggle-sidebar"))
        .tooltip_with_action(t!("cmd-workspace-toggle-sidebar"), &ws_actions::ToggleSidebar, None)
        .on_click(|_, window, cx| window.dispatch_action(Box::new(ws_actions::ToggleSidebar), cx))
        .into_any_element()
}

/// Whether `window` has `session` on screen: the selected tab of one of its
/// groups, not merely one of its tabs.
fn shows(model: &molf_layout::Workspace, window: WindowId, session: crate::gui::table::Key) -> bool {
    model
        .window(window)
        .is_some_and(|w| w.groups().any(|group| group.selected().and_then(|tab| tab.session()) == Some(session)))
}
