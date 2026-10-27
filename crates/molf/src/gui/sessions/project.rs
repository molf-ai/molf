//! A folder of the list (S12, D290): its head — the project's mark in its
//! colour or its image (D393), its name, what its agents are doing (D390),
//! how many sessions, and on hover the chevron that folds it and a "+" for
//! Claude Code, Codex, DeepSeek, the person's programs or a terminal in its
//! folder (D445, D459) — a line per
//! worktree sessions work in, over its rows, the ones nobody works in
//! folded into one line (D332, D391), and
//! under the rows, while no agent works there, the agents' past
//! conversations it offers to resume (S13, D392).

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    input::Input,
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
    tooltip::Tooltip,
};
use gpui_kit::{
    AnyElement, ClickEvent, Context, DragMoveEvent, Hsla, MouseButton, MouseDownEvent, Role, SharedString,
    StyledImage as _, div, img, prelude::*,
};
use molf_core::{
    projects::{Kind, Mark, worktree_name},
    worktrees::{Verdict, Why},
};
use molf_layout::{Place, Space};
use molf_proto::Conversation;

use super::{Fold, Hovered, SessionList, Slot, menu_opened, nothing, tooltips_held};
use crate::gui::{
    control::control_with_id,
    look::{self, Activity, AgentLook},
    plus::Start,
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

/// The hover group of a conversation's line: what it says comes whole
/// under the pointer (D433).
const CONVERSATION: &str = "conversation";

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

/// The size of a project's mark, and the rounding of one that is a letter
/// or an image.
const MARK: f32 = 14.;
const MARK_RADIUS: f32 = 3.;

/// A project's mark: its Lucide icon in its colour, 14 px, or its image
/// (D393) once the window has `image`, rounded; a name the catalogue does
/// not have, and an image not here (yet), is the name's first letter on that
/// colour, as Orca draws a repository without an icon. `tag` names its
/// parts for the tests.
pub(crate) fn mark(icon: &str, rgb: u32, name: &str, image: Option<&Path>, tag: &str) -> AnyElement {
    let tint = color(rgb);
    let letter = {
        let (name, tag) = (name.to_string(), format!("{tag}-initial"));
        move || initial(tint, &name, &tag)
    };
    match Mark::parse(icon) {
        Some(Mark::Lucide(lucide)) => match crate::gui::assets::lucide(&lucide) {
            Some(path) => {
                Icon::default().path(path).text_color(tint).size(rems_from_px(MARK)).flex_none().into_any_element()
            }
            None => letter(),
        },
        Some(Mark::Favicon(_) | Mark::Url(_)) => match image {
            Some(path) => {
                let selector = format!("{tag}-image");
                div()
                    .debug_selector(move || selector.clone())
                    .size(rems_from_px(MARK))
                    .flex_none()
                    .child(
                        img(path.to_path_buf())
                            .size_full()
                            .rounded(rems_from_px(MARK_RADIUS))
                            .with_loading(letter.clone())
                            .with_fallback(letter),
                    )
                    .into_any_element()
            }
            None => letter(),
        },
        None => letter(),
    }
}

/// The name's first letter on the project's colour.
fn initial(tint: Hsla, name: &str, tag: &str) -> AnyElement {
    let initial: String = name.chars().next().map(String::from).unwrap_or_default();
    let tag = tag.to_string();
    div()
        .debug_selector(move || tag.clone())
        .size(rems_from_px(MARK))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(rems_from_px(MARK_RADIUS))
        .bg(tint)
        .text_color(gpui_kit::white())
        .text_size(rems_from_px(9.))
        .font_weight(gpui_kit::FontWeight::BOLD)
        .child(SharedString::from(initial))
        .into_any_element()
}

/// What a folder's agents are doing (D390), beside its name, folded or not:
/// a glyph per state there is — waiting, working, finished and not looked
/// at — in its colour, and how many when more than one, quietly. Nothing
/// when they do none of it.
fn activity(activity: Activity, chrome: &look::Chrome, tag: &str) -> Option<AnyElement> {
    if activity.is_empty() {
        return None;
    }
    let spoken =
        crate::t!("project-activity", waiting = activity.needs_you, working = activity.working, done = activity.done);
    let parts = activity.parts().map(|(state, count)| {
        let name = match state {
            AgentLook::NeedsYou => "waiting",
            AgentLook::Working => "working",
            _ => "done",
        };
        let selector = format!("{tag}-{name}");
        let counted = format!("{selector}-{count}");
        div()
            .debug_selector(move || selector.clone())
            .flex()
            .items_center()
            .gap(rems_from_px(2.))
            .flex_none()
            .child(state.glyph(chrome, look::ACTIVITY_GLYPH, format!("{tag}-{name}-glyph")))
            .when(count > 1, |part| {
                part.child(
                    div()
                        .debug_selector(move || counted.clone())
                        .text_size(rems_from_px(look::TEXT_SMALL))
                        .text_color(chrome.muted)
                        .child(SharedString::from(count.to_string())),
                )
            })
    });
    Some(
        control_with_id(SharedString::from(tag.to_string()), Role::Status, spoken)
            .debug_selector({
                let tag = tag.to_string();
                move || tag.clone()
            })
            .flex()
            .items_center()
            .gap(rems_from_px(look::ACTIVITY_GAP))
            // Apart from the name by its own margin, as every part of a head
            // is (D425).
            .ml_2()
            .flex_none()
            .children(parts)
            .into_any_element(),
    )
}

/// Whose an "Other" folder is, as far as its name has to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mine {
    /// The window has no other host: "Other" is unambiguous.
    Alone,
    /// This machine's, beside another host's.
    Here,
    /// Another host's.
    Far,
}

impl Mine {
    pub(crate) fn of(local: bool, remote_hosts: usize) -> Mine {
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
pub(crate) fn other_name(mine: Mine, mac: bool) -> String {
    match mine {
        Mine::Here if mac => t!("sessions-section-this-mac"),
        Mine::Here => t!("sessions-section-this-computer"),
        Mine::Alone | Mine::Far => t!("sessions-section-other"),
    }
}

/// Folded or open, in the mark's place while the pointer is over the head
/// (D350, D431) — folded, in the project's colour, which the mark it
/// stands for is in. `tag` names it for the tests.
fn chevron(folded: bool, color: Hsla, tag: String) -> AnyElement {
    let icon = Icon::new(if folded { IconName::ChevronRight } else { IconName::ChevronDown })
        .size(rems_from_px(12.))
        .text_color(color);
    mark_box(tag, icon.into_any_element())
}

/// Where a head's mark stands, and its chevron under the pointer: one box
/// of the mark's size, so that nothing beside it moves as one gives way to
/// the other. `tag` names it for the tests.
fn mark_box(tag: String, child: AnyElement) -> AnyElement {
    div()
        .debug_selector(move || tag.clone())
        .size(rems_from_px(MARK))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(child)
        .into_any_element()
}

impl SessionList {
    /// The head of a folder (S12, W13). A click switches its workspace; "+"
    /// opens a menu of what to start in its folder on its host (D445); a row
    /// dropped on it goes before its first. "Other" has no mark of its own
    /// and no "+".
    ///
    /// Laid out the same with the pointer over it and without (D425): the
    /// chevron takes the mark's place, and the buttons lie over the head's
    /// end on a fade — over the count and the old worktrees' broom, which
    /// are what the head says at rest. Children are apart by their own
    /// margins, not the head's gap: a gap stood beside every child, the
    /// empty ones too, and cut the name short beside a blank.
    #[allow(clippy::too_many_arguments, reason = "one head, drawn from what the list already worked out")]
    pub(super) fn folder_head(
        &self,
        folder: &ListFolder,
        group: usize,
        target: Slot,
        fold: Fold,
        folded: bool,
        resumable: Vec<Conversation>,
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
        let space = folder.space();
        let current = shell.workspaces_on() && shell.model().window(here).and_then(|w| w.space()) == Some(&space);
        let chrome = look::Chrome::of(theme);
        // The raised colour, as every other item of the list (D350): the
        // text colour at half, as it was, washed the head out.
        let hover = chrome.hover();
        let hovered = self.head_hovered(&fold);
        let listed = self.all_worktrees.contains(&fold);
        // Old enough to clean up (D352): said at rest, a button on hover.
        let stale = if other { 0 } else { shell.stale_paths(folder, listed).len() };
        let actions = (hovered && shell.connected_to(host))
            .then(|| self.head_actions(folder, group, stale, listed, shell, cx))
            .filter(|buttons| !buttons.is_empty())
            .map(|buttons| look::hover_actions(self.hovered_fill(hover, shell, &chrome), buttons));
        // A repository's head shows what is known of its worktrees (D353);
        // a folder outside git, where it is.
        let repo = shell.listed_worktrees(folder).is_some();
        let tooltip = folder
            .root
            .as_ref()
            .filter(|_| !repo)
            .map(|root| (root.display().to_string(), shell.project_account_about(host, root)));
        let card = folder.root.clone().filter(|_| repo).map(|root| (root, folder.name.clone()));
        let menu_folder = folder.clone();
        let tint = if other { theme.muted_foreground } else { color(folder.color) };
        // The mark at rest, folded or open (D431): folded heads standing as
        // a column of chevrons hid every project's icon and favicon, the
        // one thing that tells them apart at a glance. Whether a folder is
        // folded, its missing rows say; the chevron comes with the pointer.
        let (mark_tag, chevron_tag) = match other {
            true => (format!("other-mark-{host}"), format!("other-chevron-{host}")),
            false => (format!("project-mark-{group}"), format!("project-chevron-{group}")),
        };
        let icon = if hovered {
            chevron(folded, if folded { tint } else { theme.muted_foreground }, chevron_tag)
        } else if other {
            let folder = Icon::new(IconName::Folder).text_color(theme.muted_foreground).size(rems_from_px(MARK));
            mark_box(mark_tag, folder.into_any_element())
        } else {
            let image = shell.image_of(&folder.icon);
            let drawn = mark(&folder.icon, folder.color, &folder.name, image, &mark_tag);
            mark_box(mark_tag, drawn)
        };
        // What its agents are doing, folded or not (D390); a host away has
        // nothing current to say.
        let doing = if shell.connected_to(host) {
            Activity::of(folder.rows.iter().filter_map(|row| shell.session(row.key)).map(AgentLook::of))
        } else {
            Activity::default()
        };
        let attention = (doing.needs_you > 0 && (!current || folded)).then(|| {
            let selector = format!("project-attention-{group}");
            control_with_id(SharedString::from(selector.clone()), Role::Status, t!("project-needs-you"))
                .debug_selector(move || selector.clone())
                .absolute()
                .bottom_0()
                .right_0()
                .size(rems_from_px(5.))
                .rounded_full()
                .bg(chrome.needs_you)
        });
        let doing = activity(doing, &chrome, &format!("{selector}-activity"));
        let icon =
            control_with_id(SharedString::from(format!("project-fold-{group}")), Role::Button, t!("project-fold"))
                .debug_selector(move || format!("project-fold-{group}"))
                .relative()
                .size(rems_from_px(14.))
                .flex_none()
                .child(icon)
                .children(attention)
                .on_click(cx.listener({
                    let fold = fold.clone();
                    move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.toggle_fold(fold.clone(), cx);
                    }
                }));
        let name_selector = format!("project-name-{group}");
        // "Other" has no name of its own to change.
        let renaming = self.editing.as_ref().filter(|e| !other && e.renames(folder)).map(|e| e.input.clone());
        let renamed = renaming.is_some();
        let rename_folder = folder.clone();
        let end = head_end(folder.rows.len(), stale, group, &chrome);
        let list = cx.entity().downgrade();
        let held = list.clone();
        let hover_fold = fold.clone();
        let menu_fold = fold.clone();
        let head = control_with_id(SharedString::from(selector.clone()), Role::ListItem, name.clone())
            .debug_selector(move || selector.clone())
            .relative()
            .flex()
            .items_center()
            .h(rems_from_px(28.))
            .flex_none()
            .pl_2()
            .pr_1()
            .mt_1()
            .overflow_hidden()
            .rounded(rems_from_px(look::LIST_RADIUS))
            .cursor_pointer()
            .when(current, |s| s.bg(chrome.raised))
            .hover(move |s| s.bg(hover))
            .when(self.drop_index == Some(target), |s| s.bg(theme.drop_target))
            .when_some(tooltip, |head, (path, accounts)| {
                let held = held.clone();
                head.tooltip(move |window, cx| match tooltips_held(&held, cx) {
                    true => nothing(cx),
                    false => {
                        let (path, accounts) = (path.clone(), accounts.clone());
                        Tooltip::element(move |_, _| {
                            div().flex().flex_col().child(SharedString::from(path.clone())).children(
                                accounts.iter().map(|text| {
                                    div()
                                        .debug_selector(|| "project-account-about".into())
                                        .child(SharedString::from(text.clone()))
                                }),
                            )
                        })
                        .build(window, cx)
                    }
                })
            })
            .when_some(card, |head, (root, name)| {
                head.tooltip(move |_, cx| {
                    if tooltips_held(&held, cx) {
                        return nothing(cx);
                    }
                    let (root, name) = (root.clone(), name.clone());
                    cx.new(|cx| WorktreeCard::head(host, root, name, listed, cx)).into()
                })
            })
            .child(icon)
            .child(match renaming {
                // Renamed in place, as a session is (D437): the library's
                // smallest field fits the head's line.
                Some(input) => div()
                    .debug_selector(move || format!("project-rename-{group}"))
                    .ml_2()
                    .flex_1()
                    .min_w(look::name_floor(&name))
                    .child(Input::new(&input).xsmall().appearance(false))
                    .into_any_element(),
                None => div()
                    .debug_selector(move || name_selector.clone())
                    .ml_2()
                    .flex_shrink(1.)
                    .min_w(look::name_floor(&name))
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(rems_from_px(look::TEXT_LABEL))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .child(name)
                    .into_any_element(),
            })
            .children(doing)
            // Another host's folders say whose they are, as its rows do
            // (D211).
            // With a single other host there is nothing to tell apart, and
            // its name on every folder is noise (flof).
            .children(shell.far_name(host).filter(|_| shell.remote_hosts() > 1).map(|far| {
                div()
                    .ml_2()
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
            .children(end)
            .children(actions)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.hover(Hovered::Head(hover_fold.clone()), *hovered, cx)
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                // The name's field takes its own clicks.
                if renamed {
                    return;
                }
                // A double click renames (D437), as on a session's row; the
                // first click has switched already.
                if event.click_count() == 2 && !other {
                    this.start_folder_rename(rename_folder.clone(), window, cx);
                    return;
                }
                let space = space.clone();
                shell::later(cx, move |shell, cx| shell.enter_space(here, Some(space), cx));
                this.keyboard_to_terminal(cx);
            }))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| this.track_drop(event, target, cx)),
            )
            .on_drop(cx.listener(move |this, drag: &Dragged, _, cx| this.drop_row(drag, target, cx)));
        if other {
            return head.into_any_element();
        }
        let resumable = Rc::new(resumable);
        head.context_menu(move |menu, window, cx| {
            // The right click was on the head's "+" (D460): its chooser,
            // not the head's menu — while it has something to tick. With
            // nothing, the chooser would be an empty menu, never drawn and
            // so never dismissed, holding the list's tooltips (D426): the
            // head's own menu, as before.
            let on_plus =
                list.update(cx, |this, _| this.plus_chooser.take()).ok().flatten().as_ref() == Some(&menu_fold);
            menu_opened(&list, cx);
            if on_plus && crate::gui::plus::has_choices(shell::shell(cx).read(cx), host) {
                return crate::gui::plus::chooser(menu, host, cx);
            }
            let menu = folder_menu(menu, &menu_folder, &resumable, here, list.clone(), window, cx);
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

    /// Whether the head at `fold` is drawn as under the pointer: it is, or
    /// its "+" menu is open (D445).
    fn head_hovered(&self, fold: &Fold) -> bool {
        self.hovered.as_ref() == Some(&Hovered::Head(fold.clone())) || self.plus_open.as_ref() == Some(fold)
    }

    /// A head's buttons under the pointer: the clean-up when some of its
    /// worktrees are old (D352, where the broom stands at rest), an agent
    /// in its folder (D318) and "+" — Claude Code, Codex, DeepSeek, the
    /// person's programs or a terminal there (D445, D459), less what the
    /// person ticked off in its chooser (D460). None for "Other".
    fn head_actions(
        &self,
        folder: &ListFolder,
        group: usize,
        stale: usize,
        listed: bool,
        shell: &Shell,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(root) = folder.root.clone() else { return Vec::new() };
        let (host, here) = (folder.host, self.window);
        let button = |selector: String, label: String| {
            let id = SharedString::from(selector.clone());
            let button = Button::new(id).ghost().xsmall().accessibility_label(label);
            (div().flex_none().debug_selector(move || selector.clone()), button)
        };
        let mut buttons = Vec::new();
        if stale > 0 {
            let (slot, clean) = button(format!("project-clean-{group}"), t!("project-clean-up"));
            let root = root.clone();
            buttons.push(
                slot.child(clean.icon(Icon::default().path(BROOM)).on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    crate::gui::worktrees::cleanup::open(host, root.clone(), listed, window, cx);
                }))
                .into_any_element(),
            );
        }
        // An agent in the project's folder, beside the terminal's "+"
        // (D318): what most new terminals there are for.
        if shell.agent_command().is_some() {
            let (slot, agent) = button(format!("project-agent-{group}"), t!("project-new-agent"));
            let root = root.clone();
            let space = folder.space();
            buttons.push(
                slot.child(agent.icon(Icon::default().path(AGENT)).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        let root = root.clone();
                        let space = space.clone();
                        shell::later(cx, move |shell, cx| {
                            shell.enter_space(here, Some(space), cx);
                            let line = shell.agent_command();
                            shell.start_in(host, root, line, None, Place::Window(here), cx)
                        });
                        this.keyboard_to_terminal(cx);
                    },
                )))
                .into_any_element(),
            );
        }
        let space = folder.space();
        let fold = Fold::of(folder);
        // A right click on "+" opens its chooser (D460) — with the menu or
        // without, so that everything ticked off can come back. The head's
        // own menu takes every right click on the head, its buttons' too,
        // and hears of it first: the "+" only says the click was its own,
        // and the head's menu builds the chooser instead.
        let chooser = {
            let fold = fold.clone();
            cx.listener(move |this: &mut SessionList, _: &MouseDownEvent, _, _| this.plus_chooser = Some(fold.clone()))
        };
        // What to start in the project's folder, from a menu at the button
        // (D445); with the menu off or nothing but a terminal to offer (no
        // agent line, no program, no DeepSeek on the project's host — none
        // ticked off, D460), a terminal at once, as before.
        if !crate::gui::plus::has_menu(shell, host) {
            let (slot, plus) = button(format!("project-new-{group}"), t!("project-new-terminal"));
            let slot = slot.on_mouse_down(MouseButton::Right, chooser);
            buttons.push(
                slot.child(plus.icon(IconName::Plus).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    let root = root.clone();
                    let space = space.clone();
                    shell::later(cx, move |shell, cx| {
                        shell.enter_space(here, Some(space), cx);
                        shell.spawn_at(host, root, Place::Window(here), cx);
                    });
                    this.keyboard_to_terminal(cx);
                })))
                .into_any_element(),
            );
            return buttons;
        }
        let (slot, plus) = button(format!("project-new-{group}"), t!("plus-new-here"));
        let slot = slot.on_mouse_down(MouseButton::Right, chooser);
        let list = cx.entity().downgrade();
        let plus = plus
            .icon(IconName::Plus)
            .tooltip(t!("plus-new-here"))
            // The menu opens on the press; the head under it takes no click.
            .on_click(|_, _, cx| cx.stop_propagation())
            .dropdown_menu(move |menu, window, cx| {
                menu_opened(&list, cx);
                plus_opened(&list, fold.clone(), cx);
                let (root, space, list) = (root.clone(), space.clone(), list.clone());
                // In the project's folder on its host, the window gone over
                // to the project (D430) — not where the tab in front is, as
                // the keys the items name would start it.
                let pick: crate::gui::plus::Pick = Rc::new(move |start, cx| {
                    let (root, space) = (root.clone(), space.clone());
                    shell::later(cx, move |shell, cx| {
                        shell.enter_space(here, Some(space), cx);
                        shell.launch(start, host, root, Place::Window(here), cx);
                    });
                    let _ = list.update(cx, |this, cx| this.keyboard_to_terminal(cx));
                });
                crate::gui::plus::menu(menu, host, here, Some(pick), window, cx)
            });
        buttons.push(slot.child(plus).into_any_element());
        buttons
    }

    /// The line over a worktree's rows (D290), or of a worktree nobody
    /// works in that the host listed (D332): its branch, else what its
    /// folder adds to the project's name. An idle one is muted, and a
    /// click on it — or on its agent button, laid over its end on hover
    /// (D425) — starts a new agent there (`agent.command`; a plain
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
        let space = folder.space();
        let start = {
            let space = space.clone();
            let path = path.clone();
            move |cx: &mut gpui_kit::App| {
                let path = path.clone();
                let space = space.clone();
                shell::later(cx, move |shell, cx| {
                    shell.enter_space(here, Some(space), cx);
                    let line = shell.agent_command();
                    shell.start_in(host, path, line, None, Place::Window(here), cx)
                })
            }
        };
        let hover = chrome.hover();
        let actions = (hovered && connected).then(|| {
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
            let agent = div().flex_none().debug_selector(move || selector.clone()).child(button);
            look::hover_actions(self.hovered_fill(hover, shell, &chrome), vec![agent.into_any_element()])
        });
        let hover_path = path.clone();
        let name_selector = format!("worktree-name-{name}");
        // Old enough to clean up (D352): a broom at the end, under where
        // the agent's button comes.
        let mark = stale.then(|| {
            let selector = format!("worktree-stale-{name}");
            div()
                .debug_selector(move || selector.clone())
                .flex_none()
                .ml_1()
                .child(Icon::default().path(BROOM).size(rems_from_px(11.)))
        });
        let (card_root, card_path, card_name) = (own.clone(), path.clone(), name.clone());
        let list = cx.entity().downgrade();
        let held = list.clone();
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .relative()
            .flex()
            .items_center()
            .h(rems_from_px(22.))
            .pl(rems_from_px(26.))
            .pr_1()
            .rounded(rems_from_px(look::LIST_RADIUS))
            .text_size(rems_from_px(look::TEXT_SMALL))
            .text_color(theme.muted_foreground)
            // Marked under the pointer as every item of the list is
            // (D350); the hand only where a click does something.
            .hover(move |s| s.bg(hover))
            .when(idle && connected, |line| line.cursor_pointer())
            // What the host knows of it (D353), for whoever wonders whether
            // it can go.
            .tooltip(move |_, cx| {
                if tooltips_held(&held, cx) {
                    return nothing(cx);
                }
                let (root, path, name) = (card_root.clone(), card_path.clone(), card_name.clone());
                cx.new(|cx| WorktreeCard::line(host, root, path, name, cx)).into()
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    // Nobody works in it: there, not in the way. What it
                    // says is dimmed, not the line: its fill under the
                    // pointer is every item's (D350).
                    .when(idle, |content| content.opacity(look::DIMMED))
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
                    .children(mark),
            )
            .children(actions)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.hover(Hovered::Line(host, hover_path.clone()), *hovered, cx)
            }))
            .when(idle && connected, |line| {
                line.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    start(cx);
                    this.keyboard_to_terminal(cx);
                }))
            })
            .context_menu(move |menu, _, cx| {
                menu_opened(&list, cx);
                let codex = shell::shell(cx).read(cx).codex_command().is_some();
                worktree_menu(menu, host, &path, removable, codex, here, space.clone())
            })
            .into_any_element()
    }

    /// The worktrees nobody works in, folded into one line (D391): how many,
    /// and on hover which, and how many of them are merged or old enough to
    /// clean up as far as the host has said (D351, D352); a click shows them
    /// under it, here, until another click. A worktree sessions work in
    /// keeps a line of its own, and a lone idle one is shown as it is: one
    /// line folded into one says less.
    #[allow(clippy::too_many_arguments, reason = "one line, drawn from what the list already worked out")]
    pub(super) fn idle_worktrees(
        &self,
        folder: &ListFolder,
        group: usize,
        fold: Fold,
        idle: &[WorktreeLine],
        open: bool,
        all: bool,
        shell: &Shell,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme: &Theme = cx.theme();
        let hover = look::Chrome::of(theme).hover();
        let own = folder.root.clone().unwrap_or_default();
        let selector = format!("worktrees-idle-{group}");
        let label = t!("worktrees-idle", count = idle.len());
        // Which, by the names their lines would show: a few, then how many
        // more.
        const NAMED: usize = 4;
        let names: Vec<String> = idle
            .iter()
            .take(NAMED)
            .map(|line| line.branch.clone().unwrap_or_else(|| worktree_name(&line.path, &own)))
            .collect();
        let more = idle.len().saturating_sub(NAMED);
        // What the host said of them (D351, D352).
        let paths: HashSet<&Path> = idle.iter().map(|line| line.path.as_path()).collect();
        let (mut merged, mut old) = (0, 0);
        for judged in shell.judged(folder, all).into_iter().filter(|j| paths.contains(j.line.path.as_path())) {
            match judged.verdict {
                Verdict::Stale(Why::Merged) => merged += 1,
                Verdict::Stale(Why::Idle { .. }) => old += 1,
                _ => {}
            }
        }
        let about: SharedString = idle_about(&names, more, merged, old).into();
        let chevron = if open { IconName::ChevronDown } else { IconName::ChevronRight };
        let held = cx.entity().downgrade();
        control_with_id(SharedString::from(selector.clone()), Role::Button, label.clone())
            .debug_selector(move || selector.clone())
            .flex()
            .items_center()
            .gap_1()
            .h(rems_from_px(22.))
            .flex_none()
            .pl(rems_from_px(26.))
            .pr_1()
            .rounded(rems_from_px(look::LIST_RADIUS))
            .text_size(rems_from_px(look::TEXT_SMALL))
            .text_color(theme.muted_foreground)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .tooltip(move |window, cx| match tooltips_held(&held, cx) {
                true => nothing(cx),
                false => Tooltip::new(about.clone()).build(window, cx),
            })
            .child(Icon::default().path(BRANCH).size(rems_from_px(11.)).flex_none())
            .child(
                div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(SharedString::from(label)),
            )
            .child(Icon::new(chevron).size(rems_from_px(11.)).flex_none())
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_idle(fold.clone(), cx)))
            .into_any_element()
    }

    /// The conversations the folder at `group` offers to resume (S13), at
    /// most `sidebar.conversations` of them, newest first: a line each, its
    /// title; a click resumes it in a new terminal of this window, its menu
    /// deletes it for good (D444). A
    /// session's row is laid out as one of them (D433): the same height,
    /// its glyph in the column of their icon, its name where their title
    /// starts.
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
        let list = cx.entity().downgrade();
        shell
            .conversations_of(folders, group)
            .into_iter()
            .take(limit)
            .map(|conversation| {
                let id = conversation.id.clone();
                let selector = format!("conversation-{id}");
                let (dimmed, icon, title) = (
                    format!("conversation-dimmed-{id}"),
                    format!("conversation-icon-{id}"),
                    format!("conversation-title-{id}"),
                );
                let tooltip: SharedString = conversation.cwd.display_from(shell.home_of(host)).into();
                let resumed: Conversation = conversation.clone();
                let space = folders[group].space();
                let held = list.clone();
                control_with_id(SharedString::from(selector.clone()), Role::Button, conversation.title.clone())
                    .debug_selector(move || selector.clone())
                    .group(CONVERSATION)
                    .flex()
                    .items_center()
                    .h(rems_from_px(look::ROW_HEIGHT))
                    .flex_none()
                    .pl(rems_from_px(look::LINE_INSET))
                    .pr_1()
                    .rounded(rems_from_px(look::LIST_RADIUS))
                    .text_size(rems_from_px(look::TEXT_SMALL))
                    .text_color(chrome.muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .tooltip(move |window, cx| match tooltips_held(&held, cx) {
                        true => nothing(cx),
                        false => Tooltip::new(tooltip.clone()).build(window, cx),
                    })
                    .child(
                        // Nothing runs in it until it is resumed: grey and
                        // dimmed, as a worktree nobody works in, beside the
                        // running sessions' rows at full (D433); whole under
                        // the pointer, which moves nothing. The window is
                        // opaque unless the file says otherwise (D425): over
                        // a light desktop behind a see-through one, this grey
                        // is faint.
                        look::dimmed(div(), dimmed)
                            .group_hover(CONVERSATION, |s| s.opacity(1.))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(rems_from_px(look::LINE_GAP))
                            .child(
                                div()
                                    .debug_selector(move || icon)
                                    .flex_none()
                                    .child(Icon::default().path(RESUME).size(rems_from_px(look::LINE_ICON))),
                            )
                            .child(
                                div()
                                    .debug_selector(move || title)
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .child(SharedString::from(conversation.title.clone())),
                            ),
                    )
                    .on_click(cx.listener({
                        let resumed = resumed.clone();
                        move |this, _: &ClickEvent, _, cx| {
                            let resumed = resumed.clone();
                            let space = space.clone();
                            shell::later(cx, move |shell, cx| {
                                shell.enter_space(here, Some(space), cx);
                                shell.resume(host, &resumed, Place::Window(here), cx);
                            });
                            this.keyboard_to_terminal(cx);
                        }
                    }))
                    // Out for good, to the host's trash, with an Undo (D444).
                    .context_menu({
                        let list = list.clone();
                        move |menu, _, cx| {
                            menu_opened(&list, cx);
                            let doomed = resumed.clone();
                            menu.item(PopupMenuItem::new(t!("conversation-delete")).on_click(move |_, _, cx| {
                                let doomed = doomed.clone();
                                shell::later(cx, move |shell, cx| shell.delete_conversation(host, &doomed, cx))
                            }))
                        }
                    })
                    .into_any_element()
            })
            .collect()
    }
}

/// What a head says at its end at rest: its worktrees old enough to clean
/// up — a broom and their number, in the needs-you colour so it is not
/// read as a second count (D352) — and how many sessions it has. Nothing,
/// and no margin, when it has neither (D333). The buttons lie over it on
/// hover (D425).
fn head_end(count: usize, stale: usize, group: usize, chrome: &look::Chrome) -> Option<AnyElement> {
    if count == 0 && stale == 0 {
        return None;
    }
    let small = rems_from_px(look::TEXT_SMALL);
    let hint = (stale > 0).then(|| {
        let selector = format!("project-stale-{group}");
        // Said, not pressed: the pointer over it brings the head's broom
        // button, and the card says it whole.
        control_with_id(SharedString::from(selector.clone()), Role::Status, t!("project-stale", count = stale))
            .debug_selector(move || selector.clone())
            .flex_none()
            .flex()
            .items_center()
            .gap(rems_from_px(2.))
            .text_size(small)
            .text_color(chrome.needs_you.opacity(STALE_ALPHA))
            .child(Icon::default().path(BROOM).size(rems_from_px(11.)).flex_none())
            .child(SharedString::from(stale.to_string()))
    });
    Some(
        div()
            .flex_none()
            .ml_2()
            .flex()
            .items_center()
            .gap(rems_from_px(6.))
            .children(hint)
            .when(count > 0, |end| {
                let selector = format!("project-count-{group}");
                end.child(
                    div()
                        .debug_selector(move || selector.clone())
                        .text_size(small)
                        .text_color(chrome.muted)
                        .child(SharedString::from(count.to_string())),
                )
            })
            .into_any_element(),
    )
}

/// How strongly the head's broom is tinted: there, not loud.
const STALE_ALPHA: f32 = 0.8;

/// The head at `fold` keeps its buttons while its "+" menu — `cx` — is
/// open (D445): the pointer leaves the head for the menu, and the head's
/// buttons would go, the menu's own among them, and the menu with it.
fn plus_opened(list: &gpui_kit::WeakEntity<SessionList>, fold: Fold, cx: &mut Context<PopupMenu>) {
    let _ = list.update(cx, |this, _| this.plus_open = Some(fold.clone()));
    let closed = {
        let list = list.clone();
        move |cx: &mut gpui_kit::App| {
            let _ = list.update(cx, |this, cx| {
                if this.plus_open.as_ref() == Some(&fold) {
                    this.plus_open = None;
                    cx.notify();
                }
            });
        }
    };
    let gone = closed.clone();
    cx.subscribe_self(move |_, _: &gpui_kit::DismissEvent, cx| closed(cx)).detach();
    cx.on_release(move |_, cx| gone(cx)).detach();
}

/// An item of a head's or a worktree line's menu that starts `start` in
/// `path` on `host`, the window gone over to `space` (D318, D430, D445).
fn start_item(
    label: String,
    start: Start,
    host: HostId,
    path: PathBuf,
    here: molf_layout::WindowId,
    space: Space,
) -> PopupMenuItem {
    PopupMenuItem::new(label).on_click(move |_, _, cx| {
        let (start, path, space) = (start.clone(), path.clone(), space.clone());
        shell::later(cx, move |shell, cx| {
            shell.enter_space(here, Some(space), cx);
            shell.launch(start, host, path, Place::Window(here), cx)
        })
    })
}

/// A worktree line's menu (D317, D318): an agent in it — Codex too while
/// `agent.codex_command` says one (D445) — and, unless it is Claude Code's
/// own and nobody works in it, its removal.
fn worktree_menu(
    menu: PopupMenu,
    host: HostId,
    path: &Path,
    removable: bool,
    codex: bool,
    here: molf_layout::WindowId,
    space: Space,
) -> PopupMenu {
    let agent = start_item(t!("project-new-agent"), Start::Agent, host, path.to_path_buf(), here, space.clone());
    let menu = menu.item(agent);
    let menu = match codex {
        true => menu.item(start_item(t!("project-new-codex"), Start::Codex, host, path.to_path_buf(), here, space)),
        false => menu,
    };
    if !removable {
        return menu;
    }
    let path = path.to_path_buf();
    menu.separator().item(
        PopupMenuItem::new(t!("worktree-remove-menu"))
            .on_click(move |_, window, cx| crate::gui::worktrees::remove::open(host, path.clone(), window, cx)),
    )
}

/// A folder head's menu: an agent, Codex, a worktree or a terminal there, a
/// conversation of it resumed or deleted (D444), its mark, another folder
/// of it, out of the list — or, for a repository found by itself, kept as
/// a project.
fn folder_menu(
    menu: PopupMenu,
    folder: &ListFolder,
    resumable: &Rc<Vec<Conversation>>,
    here: molf_layout::WindowId,
    list: gpui_kit::WeakEntity<SessionList>,
    window: &mut gpui_kit::Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let host = folder.host;
    let mut menu = menu;
    if let Some(root) = folder.root.clone() {
        menu = crate::gui::accounts::project::menu(menu, host, &root, window, cx);
        let terminal_space = folder.space();
        menu = menu.item(start_item(t!("project-new-agent"), Start::Agent, host, root.clone(), here, folder.space()));
        // Beside the agent while `agent.codex_command` says one (D445).
        if shell::shell(cx).read(cx).codex_command().is_some() {
            menu =
                menu.item(start_item(t!("project-new-codex"), Start::Codex, host, root.clone(), here, folder.space()));
        }
        menu = menu
            .item(PopupMenuItem::new(t!("project-new-worktree")).on_click({
                let root = root.clone();
                move |_, window, cx| {
                    crate::gui::worktrees::sheet::open_for(here, Some((host, root.clone())), window, cx)
                }
            }))
            .item(PopupMenuItem::new(t!("project-new-terminal")).on_click(move |_, _, cx| {
                let root: PathBuf = root.clone();
                let space = terminal_space.clone();
                shell::later(cx, move |shell, cx| {
                    shell.enter_space(here, Some(space), cx);
                    shell.spawn_at(host, root, Place::Window(here), cx);
                })
            }));
    }
    // Every conversation it offers, those the list leaves out while an
    // agent works there too (D392).
    if !resumable.is_empty() {
        let doomed = resumable.clone();
        let resumable = resumable.clone();
        let space = folder.space();
        menu = menu.submenu(t!("project-resume"), window, cx, move |menu, _, _| {
            resumable.iter().fold(menu, |menu, conversation| {
                let resumed = conversation.clone();
                let space = space.clone();
                menu.item(PopupMenuItem::new(menu_title(&conversation.title)).on_click(move |_, _, cx| {
                    let resumed = resumed.clone();
                    let space = space.clone();
                    shell::later(cx, move |shell, cx| {
                        shell.enter_space(here, Some(space), cx);
                        shell.resume(host, &resumed, Place::Window(here), cx);
                    })
                }))
            })
        });
        // The same conversations, out for good (D444): those the list
        // leaves out while an agent works there are reached here only.
        menu = menu.submenu(t!("project-delete-conversation"), window, cx, move |menu, _, _| {
            doomed.iter().fold(menu, |menu, conversation| {
                let doomed = conversation.clone();
                menu.item(PopupMenuItem::new(menu_title(&conversation.title)).on_click(move |_, _, cx| {
                    let doomed = doomed.clone();
                    shell::later(cx, move |shell, cx| shell.delete_conversation(host, &doomed, cx))
                }))
            })
        });
    }
    let renamed = folder.clone();
    menu = menu.item(PopupMenuItem::new(t!("project-rename")).on_click(move |_, window, cx| {
        let renamed = renamed.clone();
        let _ = list.update(cx, |list, cx| list.start_folder_rename(renamed, window, cx));
    }));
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

/// What the line of idle worktrees says on hover (D391): which, by `names`
/// and how many `more`, then a sentence for those `merged` and those `old`
/// enough to clean up, each only when there are any.
fn idle_about(names: &[String], more: usize, merged: usize, old: usize) -> String {
    let mut about = match more {
        0 => t!("worktrees-idle-about", names = names.join(", ")),
        more => t!("worktrees-idle-about-more", names = names.join(", "), more = more),
    };
    if merged > 0 {
        about = format!("{about} {}", t!("worktrees-idle-merged", count = merged));
    }
    if old > 0 {
        about = format!("{about} {}", t!("worktrees-idle-old", count = old));
    }
    about
}

/// A conversation's title as a menu item holds it: its first line, cut
/// short. A title is often the whole first prompt.
fn menu_title(title: &str) -> String {
    const MOST: usize = 48;
    let line = title.lines().next().unwrap_or_default().trim();
    match line.char_indices().nth(MOST) {
        Some((at, _)) => format!("{}…", line[..at].trim_end()),
        None => line.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D391: the idle line says which, then what the host knows of them.
    #[test]
    fn the_idle_line_says_which_and_what_is_known() {
        let names: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        assert_eq!(idle_about(&names[..2], 0, 0, 0), t!("worktrees-idle-about", names = "a, b"));
        let all = idle_about(&names, 3, 2, 1);
        assert!(all.starts_with(&t!("worktrees-idle-about-more", names = "a, b, c, d", more = 3)), "{all}");
        assert!(all.contains(&t!("worktrees-idle-merged", count = 2)), "{all}");
        assert!(all.ends_with(&t!("worktrees-idle-old", count = 1)), "{all}");
    }

    #[test]
    fn a_long_title_is_cut_for_the_menu() {
        assert_eq!(menu_title("Fix the tests"), "Fix the tests");
        assert_eq!(menu_title("first line\nsecond"), "first line");
        let long = "a".repeat(60);
        assert_eq!(menu_title(&long).chars().count(), 49);
        assert!(menu_title(&long).ends_with('…'));
    }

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
