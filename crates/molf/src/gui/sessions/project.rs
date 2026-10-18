//! A folder of the list (S12, D290): its head — the project's mark in its
//! colour, its name, how many sessions, and on hover the chevron that folds
//! it and a "+" for a terminal in its folder — a line per worktree, over
//! that worktree's rows or alone and muted when nobody works in it (D332),
//! and under the rows the agents' past conversations it offers to resume
//! (S13).

use std::path::{Path, PathBuf};

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
    tooltip::Tooltip,
};
use gpui_kit::{AnyElement, ClickEvent, Context, DragMoveEvent, Hsla, Role, SharedString, div, prelude::*};
use molf_core::projects::{Kind, worktree_name};
use molf_layout::Place;
use molf_proto::Conversation;

use super::{Fold, Hovered, SessionList, Slot};
use crate::gui::{
    control::control_with_id,
    look,
    scale::rems_from_px,
    shell::{
        self, Dragged, Shell,
        projects::{ListFolder, WorktreeLine},
    },
    table::HostId,
    worktrees::card::WorktreeCard,
};
use crate::t;

/// The mark of a conversation to resume: Lucide's `message-square-text`,
/// from the catalogue behind the library's icons (`assets`).
pub(crate) const RESUME: &str = "icons/message-square-text.svg";

/// The mark of a worktree's line: Lucide's `git-branch`.
pub(crate) const BRANCH: &str = "icons/git-branch.svg";

/// The mark of a new agent: Lucide's `bot`.
pub(crate) const AGENT: &str = "icons/bot.svg";

/// The mark of a worktree old enough to clean up: Lucide's `broom`.
pub(crate) const BROOM: &str = "icons/broom.svg";

/// A colour of the settings as GPUI draws it.
pub(crate) fn color(rgb: u32) -> Hsla {
    gpui_kit::rgb(rgb).into()
}

/// A project's mark: its Lucide icon in its colour, 14 px; a name the
/// catalogue does not have is the name's first letter on that colour, as
/// Orca draws a repository without an icon.
pub(crate) fn mark(icon: &str, rgb: u32, name: &str) -> AnyElement {
    let tint = color(rgb);
    if let Some(path) = crate::gui::assets::lucide(icon) {
        return Icon::default().path(path).text_color(tint).size(rems_from_px(14.)).flex_none().into_any_element();
    }
    let initial: String = name.chars().next().map(String::from).unwrap_or_default();
    div()
        .size(rems_from_px(14.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(rems_from_px(3.))
        .bg(tint)
        .text_color(gpui_kit::white())
        .text_size(rems_from_px(9.))
        .font_weight(gpui_kit::FontWeight::BOLD)
        .child(SharedString::from(initial))
        .into_any_element()
}

/// Whose an "Other" folder is, as far as its name has to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mine {
    /// The window has no other host: "Other" is unambiguous.
    Alone,
    /// This machine's, beside another host's.
    Here,
    /// Another host's.
    Far,
}

impl Mine {
    fn of(local: bool, remote_hosts: usize) -> Mine {
        match (local, remote_hosts) {
            (true, 0) => Mine::Alone,
            (true, _) => Mine::Here,
            (false, _) => Mine::Far,
        }
    }
}

/// The name of an "Other" folder (D311). With another host in the window
/// two of them stand in the list, and another host's name is not said on
/// its folders while it is the only one (flof): this machine's is named
/// for it, and another host's keeps "Other" — with several, its host's
/// name beside it tells them apart, as on its rows. `mac`: which word this
/// machine goes by.
fn other_name(mine: Mine, mac: bool) -> String {
    match mine {
        Mine::Here if mac => t!("sessions-section-this-mac"),
        Mine::Here => t!("sessions-section-this-computer"),
        Mine::Alone | Mine::Far => t!("sessions-section-other"),
    }
}

/// Folded or open, in the mark's place (D350): on hover, and on a folded
/// head always — in the project's colour then, which the mark it stands for
/// was in.
fn chevron(folded: bool, color: Hsla) -> AnyElement {
    let icon = Icon::new(if folded { IconName::ChevronRight } else { IconName::ChevronDown })
        .size(rems_from_px(12.))
        .text_color(color);
    div().size(rems_from_px(14.)).flex_none().flex().items_center().justify_center().child(icon).into_any_element()
}

impl SessionList {
    /// The head of a folder (S12). A click folds it here; "+" opens a
    /// terminal in its folder on its host; a row dropped on it goes before
    /// its first. "Other" has no mark of its own and no "+".
    ///
    /// Laid out the same with the pointer over it and without (D350):
    /// the chevron takes the mark's place, and the agent and the "+" a
    /// slot at the end that is always there — the count's when they are
    /// not shown. Drawn only on hover, they took their room from the name
    /// as they came (D333), and the name and the count jumped.
    #[allow(clippy::too_many_arguments, reason = "one head, drawn from what the list already worked out")]
    pub(super) fn folder_head(
        &self,
        folder: &ListFolder,
        group: usize,
        target: Slot,
        fold: Fold,
        folded: bool,
        shell: &Shell,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme: &Theme = cx.theme();
        let host = folder.host;
        let here = self.window;
        let other = matches!(folder.kind, Kind::Other(_));
        let selector = if other { format!("other-{host}") } else { format!("project-{group}") };
        let name: SharedString = if other {
            other_name(Mine::of(shell.far_name(host).is_none(), shell.remote_hosts()), cfg!(target_os = "macos")).into()
        } else {
            folder.name.clone().into()
        };
        let chrome = look::Chrome::of(theme);
        // The raised colour, as every other item of the list (D350): the
        // text colour at half, as it was, washed the head out.
        let hover = chrome.hover();
        let hovered = self.hovered.as_ref() == Some(&Hovered::Head(fold.clone()));
        // The buttons' room: how many there can be, never whether they
        // are shown now.
        let buttons = match folder.root {
            Some(_) => 1 + usize::from(shell.agent_command().is_some()),
            None => 0,
        };
        let (agent, plus) = self.head_buttons(folder, group, hovered && shell.connected_to(host), shell, cx);
        // A repository's head shows what is known of its worktrees (D353);
        // a folder outside git, where it is.
        let repo = shell.listed_worktrees(folder).is_some();
        let tooltip: Option<SharedString> =
            folder.root.as_ref().filter(|_| !repo).map(|root| root.display().to_string().into());
        let card = folder.root.clone().filter(|_| repo).map(|root| (root, folder.name.clone()));
        let menu_folder = folder.clone();
        let tint = if other { theme.muted_foreground } else { color(folder.color) };
        let icon = if hovered {
            chevron(folded, if folded { tint } else { theme.muted_foreground })
        } else if folded {
            chevron(true, tint)
        } else if other {
            Icon::new(IconName::Folder)
                .text_color(theme.muted_foreground)
                .size(rems_from_px(14.))
                .flex_none()
                .into_any_element()
        } else {
            mark(&folder.icon, folder.color, &folder.name)
        };
        let name_selector = format!("project-name-{group}");
        let end = head_end(folder.rows.len(), buttons, agent, plus, theme);
        let listed = self.all_worktrees.contains(&fold);
        let hint = if other { None } else { self.stale_hint(folder, group, listed, shell, cx) };
        let list = cx.entity().downgrade();
        let hover_fold = fold.clone();
        let menu_fold = fold.clone();
        let head = control_with_id(SharedString::from(selector.clone()), Role::ListItem, name.clone())
            .debug_selector(move || selector.clone())
            .flex()
            .items_center()
            .gap_2()
            .h(rems_from_px(28.))
            .flex_none()
            .pl_2()
            .pr_1()
            .mt_1()
            .overflow_hidden()
            .rounded(rems_from_px(look::LIST_RADIUS))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .when(self.drop_index == Some(target), |s| s.bg(theme.drop_target))
            .when_some(tooltip, |head, tooltip| {
                head.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            })
            .when_some(card, |head, (root, name)| {
                head.tooltip(move |_, cx| {
                    let (root, name) = (root.clone(), name.clone());
                    cx.new(|cx| WorktreeCard::head(host, root, name, listed, cx)).into()
                })
            })
            .child(icon)
            .child(
                div()
                    .debug_selector(move || name_selector.clone())
                    .flex_shrink(1.)
                    .min_w(look::name_floor(&name))
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(rems_from_px(look::TEXT_LABEL))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .child(name),
            )
            // Another host's folders say whose they are, as its rows do
            // (D211).
            // With a single other host there is nothing to tell apart, and
            // its name on every folder is noise (flof).
            .children(shell.far_name(host).filter(|_| shell.remote_hosts() > 1).map(|far| {
                div()
                    .min_w_0()
                    // The host goes before the name does.
                    .flex_shrink(8.)
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(rems_from_px(11.))
                    .text_color(theme.muted_foreground)
                    .child(SharedString::from(far))
            }))
            .child(div().flex_1())
            .children(hint)
            .child(end)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.hover(Hovered::Head(hover_fold.clone()), *hovered, cx)
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_fold(fold.clone(), cx)))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| this.track_drop(event, target, cx)),
            )
            .on_drop(cx.listener(move |this, drag: &Dragged, _, cx| this.drop_row(drag, target, cx)));
        if other {
            return head.into_any_element();
        }
        head.context_menu(move |menu, _, _| {
            let menu = folder_menu(menu, &menu_folder, here);
            // A repository's worktrees, a tool's own too (D332): only
            // where the host listed any.
            if menu_folder.root.is_none() {
                return menu;
            }
            let (list, fold) = (list.clone(), menu_fold.clone());
            let menu = menu.separator().item(
                PopupMenuItem::new(t!("project-show-all-worktrees")).checked(listed).on_click(move |_, _, cx| {
                    let fold = fold.clone();
                    let _ = list.update(cx, |this, cx| this.toggle_all_worktrees(fold, cx));
                }),
            );
            // The old ones together (D354), as the list shows them.
            match menu_folder.root.clone().filter(|_| repo) {
                Some(root) => menu.item(PopupMenuItem::new(t!("project-clean-up")).on_click(move |_, window, cx| {
                    crate::gui::worktrees::cleanup::open(host, root.clone(), listed, window, cx)
                })),
                None => menu,
            }
        })
        .into_any_element()
    }

    /// A head's agent and "+", while the pointer is over it (`acting`):
    /// a terminal in its folder, with the agent typed or without (D318).
    fn head_buttons(
        &self,
        folder: &ListFolder,
        group: usize,
        acting: bool,
        shell: &Shell,
        cx: &Context<Self>,
    ) -> (Option<gpui_kit::Div>, Option<gpui_kit::Div>) {
        let (host, here) = (folder.host, self.window);
        let plus = folder.root.clone().filter(|_| acting).map(|root| {
            let selector = format!("project-new-{group}");
            let button = Button::new(SharedString::from(selector.clone()))
                .icon(IconName::Plus)
                .ghost()
                .xsmall()
                .accessibility_label(t!("project-new-terminal"))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    let root = root.clone();
                    shell::later(cx, move |shell, cx| shell.spawn_at(host, root, Place::Window(here), cx));
                    this.keyboard_to_terminal(cx);
                }));
            div().flex_none().debug_selector(move || selector.clone()).child(button)
        });
        // An agent in the project's folder, beside the terminal's "+"
        // (D318): what most new terminals there are for.
        let agent = folder.root.clone().filter(|_| acting && shell.agent_command().is_some()).map(|root| {
            let selector = format!("project-agent-{group}");
            let button = Button::new(SharedString::from(selector.clone()))
                .icon(Icon::default().path(AGENT))
                .ghost()
                .xsmall()
                .accessibility_label(t!("project-new-agent"))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    let root = root.clone();
                    shell::later(cx, move |shell, cx| {
                        let line = shell.agent_command();
                        shell.start_in(host, root, line, None, Place::Window(here), cx)
                    });
                    this.keyboard_to_terminal(cx);
                }));
            div().flex_none().debug_selector(move || selector.clone()).child(button)
        });
        (agent, plus)
    }

    /// The worktrees of `folder` the clean-up would offer (D352), said
    /// quietly on its head and cut before the name is; a click opens the
    /// sheet.
    fn stale_hint(
        &self,
        folder: &ListFolder,
        group: usize,
        listed: bool,
        shell: &Shell,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let theme: &Theme = cx.theme();
        let chrome = look::Chrome::of(theme);
        let (host, hover) = (folder.host, chrome.hover());
        let stale = shell.stale_paths(folder, listed).len();
        folder.root.clone().filter(|_| stale > 0).map(|root| {
            let selector = format!("project-stale-{group}");
            control_with_id(SharedString::from(selector.clone()), Role::Button, t!("project-stale", count = stale))
                .debug_selector(move || selector.clone())
                .flex()
                .items_center()
                .gap(rems_from_px(2.))
                .min_w_0()
                // Gives way all but whole before the name gives way at all
                // (D333): a shrink is weighed by width, and the hint is
                // narrow.
                .flex_shrink(1000.)
                .overflow_hidden()
                .px(rems_from_px(3.))
                .rounded(rems_from_px(look::HOVER_RADIUS))
                .text_size(rems_from_px(look::TEXT_SMALL))
                .text_color(theme.muted_foreground)
                .hover(move |s| s.bg(hover).text_color(chrome.secondary))
                .child(Icon::default().path(BROOM).size(rems_from_px(11.)).flex_none())
                .child(SharedString::from(stale.to_string()))
                // No tooltip of its own: the head's card is showing there,
                // and says it whole.
                .on_click(cx.listener(move |_, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    crate::gui::worktrees::cleanup::open(host, root.clone(), listed, window, cx);
                }))
                .into_any_element()
        })
    }

    /// The line over a worktree's rows (D290), or of a worktree nobody
    /// works in that the host listed (D332): its branch, else what its
    /// folder adds to the project's name. An idle one is muted, and a
    /// click on it — or on its agent button, shown on hover in a room kept
    /// for it (D350) — starts a new agent there (`agent.command`; a plain
    /// terminal when that is empty).
    #[allow(clippy::too_many_arguments, reason = "one line, drawn from what the list already worked out")]
    pub(super) fn worktree_line(
        &self,
        folder: &ListFolder,
        line: &WorktreeLine,
        branch: Option<String>,
        stale: bool,
        shell: &Shell,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme: &Theme = cx.theme();
        let chrome = look::Chrome::of(theme);
        let own = folder.root.clone().unwrap_or_default();
        let worktree = line.path.as_path();
        let name = branch.unwrap_or_else(|| worktree_name(worktree, &own));
        let selector = format!("worktree-{name}");
        let (host, here, path) = (folder.host, self.window, worktree.to_path_buf());
        let idle = line.sessions == 0;
        let removable = crate::gui::worktrees::remove::removable(worktree, line.sessions);
        let hovered = self.hovered.as_ref() == Some(&Hovered::Line(host, path.clone()));
        let connected = shell.connected_to(host);
        let start = {
            let path = path.clone();
            move |cx: &mut gpui_kit::App| {
                let path = path.clone();
                shell::later(cx, move |shell, cx| {
                    let line = shell.agent_command();
                    shell.start_in(host, path, line, None, Place::Window(here), cx)
                })
            }
        };
        let agent = (hovered && connected).then(|| {
            let selector = format!("worktree-agent-{name}");
            let start = start.clone();
            let button = Button::new(SharedString::from(selector.clone()))
                .icon(Icon::default().path(AGENT))
                .ghost()
                .xsmall()
                .accessibility_label(t!("project-new-agent"))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    start(cx);
                    this.keyboard_to_terminal(cx);
                }));
            div().flex_none().debug_selector(move || selector.clone()).child(button)
        });
        let hover = chrome.hover();
        let hover_path = path.clone();
        let name_selector = format!("worktree-name-{name}");
        // The agent's button over a room that is always there (D350): the
        // name is cut where it is cut without the pointer too.
        let shown = agent.is_some();
        // Old enough to clean up (D352): a broom where the agent's button
        // goes, the same room.
        let mark = stale.then(|| {
            let selector = format!("worktree-stale-{name}");
            div()
                .debug_selector(move || selector.clone())
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .when(shown, |mark| mark.invisible())
                .child(Icon::default().path(BROOM).size(rems_from_px(11.)))
        });
        let end = div().relative().flex_none().h_full().w(look::action_slot(1)).children(mark).children(
            agent.map(|agent| div().absolute().top_0().right_0().h_full().flex().items_center().child(agent)),
        );
        let (card_root, card_path, card_name) = (own.clone(), path.clone(), name.clone());
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .flex()
            .items_center()
            .gap_1()
            .h(rems_from_px(22.))
            .pl(rems_from_px(26.))
            .pr_1()
            .rounded(rems_from_px(look::LIST_RADIUS))
            .text_size(rems_from_px(look::TEXT_SMALL))
            .text_color(theme.muted_foreground)
            // Nobody works in it: there, not in the way.
            .when(idle, |line| line.opacity(0.6))
            // Marked under the pointer as every item of the list is
            // (D350); the hand only where a click does something.
            .hover(move |s| s.bg(hover))
            .when(idle && connected, |line| line.cursor_pointer())
            // What the host knows of it (D353), for whoever wonders whether
            // it can go.
            .tooltip(move |_, cx| {
                let (root, path, name) = (card_root.clone(), card_path.clone(), card_name.clone());
                cx.new(|cx| WorktreeCard::line(host, root, path, name, cx)).into()
            })
            .child(Icon::default().path(BRANCH).size(rems_from_px(11.)).flex_none())
            .child(
                div()
                    .debug_selector(move || name_selector.clone())
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(SharedString::from(name)),
            )
            .child(end)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.hover(Hovered::Line(host, hover_path.clone()), *hovered, cx)
            }))
            .when(idle && connected, |line| {
                line.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    start(cx);
                    this.keyboard_to_terminal(cx);
                }))
            })
            .context_menu(move |menu, _, _| worktree_menu(menu, host, &path, removable, here))
            .into_any_element()
    }

    /// The conversations the folder at `group` offers to resume (S13), at
    /// most `sidebar.conversations` of them, newest first: a line each, its
    /// title; a click resumes it in a new terminal of this window.
    pub(super) fn conversations(
        &self,
        folders: &[ListFolder],
        group: usize,
        shell: &Shell,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let limit = usize::from(shell.settings().sidebar.conversations);
        let here = self.window;
        let theme: &Theme = cx.theme();
        let host: HostId = folders[group].host;
        let chrome = look::Chrome::of(theme);
        let hover = chrome.hover();
        shell
            .conversations_of(folders, group)
            .into_iter()
            .take(limit)
            .map(|conversation| {
                let selector = format!("conversation-{}", conversation.id);
                let tooltip: SharedString = conversation.cwd.display_from(shell.home_of(host)).into();
                let resumed: Conversation = conversation.clone();
                control_with_id(SharedString::from(selector.clone()), Role::Button, conversation.title.clone())
                    .debug_selector(move || selector.clone())
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(rems_from_px(24.))
                    .flex_none()
                    .pl(rems_from_px(26.))
                    .pr_1()
                    .rounded(rems_from_px(look::LIST_RADIUS))
                    .text_size(rems_from_px(look::TEXT_SMALL))
                    // Secondary, not muted: Tokyo Night's muted colour is its
                    // comment grey, unreadable over a light window behind.
                    .text_color(chrome.secondary)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                    .child(Icon::default().path(RESUME).size(rems_from_px(12.)).flex_none())
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(SharedString::from(conversation.title.clone())),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let resumed = resumed.clone();
                        shell::later(cx, move |shell, cx| shell.resume(host, &resumed, Place::Window(here), cx));
                        this.keyboard_to_terminal(cx);
                    }))
                    .into_any_element()
            })
            .collect()
    }
}

/// The end of a head (D350): the count where the buttons go, each over the
/// same room of `buttons` buttons. The count stays laid out under them,
/// unseen, so that a count wider than the buttons keeps its width too.
fn head_end(
    count: usize,
    buttons: usize,
    agent: Option<gpui_kit::Div>,
    plus: Option<gpui_kit::Div>,
    theme: &Theme,
) -> gpui_kit::Div {
    let shown = agent.is_some() || plus.is_some();
    div()
        .relative()
        .flex_none()
        .h_full()
        .min_w(look::action_slot(buttons))
        .flex()
        .items_center()
        .justify_end()
        // Nothing to count says nothing (D333).
        .when(count > 0, |end| {
            end.child(
                div()
                    .flex_none()
                    .text_size(rems_from_px(look::TEXT_SMALL))
                    .text_color(theme.muted_foreground)
                    .when(shown, |count| count.invisible())
                    .child(SharedString::from(count.to_string())),
            )
        })
        .when(shown, |end| {
            end.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(rems_from_px(look::ACTION_GAP))
                    .children(agent)
                    .children(plus),
            )
        })
}

/// A worktree line's menu (D317, D318): an agent in it, and — unless it is
/// Claude Code's own and nobody works in it — its removal.
fn worktree_menu(
    menu: PopupMenu,
    host: HostId,
    path: &Path,
    removable: bool,
    here: molf_layout::WindowId,
) -> PopupMenu {
    let agent_path = path.to_path_buf();
    let menu = menu.item(PopupMenuItem::new(t!("project-new-agent")).on_click(move |_, _, cx| {
        let path = agent_path.clone();
        shell::later(cx, move |shell, cx| {
            let line = shell.agent_command();
            shell.start_in(host, path, line, None, Place::Window(here), cx)
        })
    }));
    if !removable {
        return menu;
    }
    let path = path.to_path_buf();
    menu.separator().item(
        PopupMenuItem::new(t!("worktree-remove-menu"))
            .on_click(move |_, window, cx| crate::gui::worktrees::remove::open(host, path.clone(), window, cx)),
    )
}

/// A folder head's menu: a terminal there, its mark, another folder of it,
/// out of the list — or, for a repository found by itself, kept as a
/// project.
fn folder_menu(menu: PopupMenu, folder: &ListFolder, here: molf_layout::WindowId) -> PopupMenu {
    let host = folder.host;
    let mut menu = menu;
    if let Some(root) = folder.root.clone() {
        let agent_root = root.clone();
        menu = menu
            .item(PopupMenuItem::new(t!("project-new-agent")).on_click(move |_, _, cx| {
                let root: PathBuf = agent_root.clone();
                shell::later(cx, move |shell, cx| {
                    let line = shell.agent_command();
                    shell.start_in(host, root, line, None, Place::Window(here), cx)
                })
            }))
            .item(PopupMenuItem::new(t!("project-new-worktree")).on_click({
                let root = root.clone();
                move |_, window, cx| {
                    crate::gui::worktrees::sheet::open_for(here, Some((host, root.clone())), window, cx)
                }
            }))
            .item(PopupMenuItem::new(t!("project-new-terminal")).on_click(move |_, _, cx| {
                let root: PathBuf = root.clone();
                shell::later(cx, move |shell, cx| shell.spawn_at(host, root, Place::Window(here), cx))
            }));
    }
    let picked = folder.clone();
    menu = menu.item(
        PopupMenuItem::new(t!("project-change-icon"))
            .on_click(move |_, window, cx| super::look_picker::open(picked.clone(), window, cx)),
    );
    match &folder.project {
        Some(project) => {
            let (index, path) = (project.index, project.path.clone());
            menu.item(
                PopupMenuItem::new(t!("project-add-folder"))
                    .on_click(move |_, window, cx| super::add_project::open_folder(index, window, cx)),
            )
            .separator()
            .item(PopupMenuItem::new(t!("project-remove")).on_click(move |_, _, cx| {
                let path = path.clone();
                shell::later(cx, move |shell, cx| shell.remove_project(index, &path, cx))
            }))
        }
        None => {
            let kept = folder.clone();
            menu.separator().item(PopupMenuItem::new(t!("project-keep")).on_click(move |_, _, cx| {
                let kept = kept.clone();
                shell::later(cx, move |shell, cx| shell.keep_repo(&kept, cx))
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D311: with another host in the window the two "Other" folders are
    /// not twins — this machine's is named for it; alone, it stays
    /// "Other".
    #[test]
    fn other_says_whose_it_is_once_there_are_two() {
        assert_eq!(other_name(Mine::of(true, 0), true), t!("sessions-section-other"));
        assert_eq!(other_name(Mine::of(true, 1), true), t!("sessions-section-this-mac"));
        assert_eq!(other_name(Mine::of(true, 2), false), t!("sessions-section-this-computer"));
        assert_eq!(other_name(Mine::of(false, 1), true), t!("sessions-section-other"));
        assert_ne!(other_name(Mine::of(true, 1), true), other_name(Mine::of(false, 1), true));
    }
}
