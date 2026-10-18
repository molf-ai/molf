//! "Add project…", "Add folder to project…" and "Remove project…" (S12):
//! a host or a project chosen in the picker when there is a choice, then a
//! folder — and for a new project a name — typed in a dialog. What is typed
//! is checked before the dialog closes; the edit of `settings.json` follows.

use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, SharedString, Styled as _,
    Subscription, Window, div, prelude::*,
};

use crate::gui::{
    picker::{self, Choice},
    scale::scaled_px,
    shell::{
        self,
        projects::{Refused, Shown},
    },
    table::{HostId, LOCAL},
};
use crate::t;

/// What the dialog adds.
#[derive(Clone)]
enum Target {
    Project {
        host: HostId,
    },
    /// Another folder of the project at this index of `projects`.
    Folder {
        index: usize,
        host: HostId,
    },
}

struct ProjectDialog {
    target: Target,
    folder: Entity<InputState>,
    name: Option<Entity<InputState>>,
    refused: Option<Refused>,
    _subscriptions: Vec<Subscription>,
}

/// "Add project…" from window `window_id`: on which host, when the window
/// has more than one, then the folder.
pub fn open_add(window_id: molf_layout::WindowId, window: &mut Window, cx: &mut App) {
    let shell = shell::shell(cx);
    let hosts = shell.read(cx).hosts();
    if hosts.len() < 2 {
        return open_dialog(Target::Project { host: LOCAL }, Some(window_id), window, cx);
    }
    let choices: Vec<Choice> = {
        let shell = shell.read(cx);
        hosts
            .into_iter()
            .map(|host| Choice {
                label: shell.host_name(host),
                detail: (host == LOCAL).then(|| t!("host-this-machine")),
                value: host.to_string(),
            })
            .collect()
    };
    picker::open(
        choices,
        t!("host-pick-placeholder"),
        t!("host-pick-none"),
        move |value, cx| {
            let Ok(host) = value.parse() else { return };
            open_in_active(move |window, cx| open_dialog(Target::Project { host }, Some(window_id), window, cx), cx);
        },
        window,
        cx,
    );
}

/// "Add folder to project…": which project, then the folder.
pub fn open_add_folder(window: &mut Window, cx: &mut App) {
    pick_project(t!("project-pick-placeholder"), window, cx, |index, cx| {
        open_in_active(move |window, cx| open_folder(index, window, cx), cx)
    });
}

/// "Remove project…": which project; its sessions run on under "Other".
pub fn open_remove(window: &mut Window, cx: &mut App) {
    pick_project(t!("project-pick-placeholder"), window, cx, |index, cx| {
        let shell = shell::shell(cx);
        let Some(path) = shell.read(cx).projects().into_iter().find(|p| p.index == index).map(|p| p.path) else {
            return;
        };
        shell::later(cx, move |shell, cx| shell.remove_project(index, &path, cx));
    });
}

/// The dialog for another folder of the project at `index` of `projects`.
pub fn open_folder(index: usize, window: &mut Window, cx: &mut App) {
    let Some(project) = shell::shell(cx).read(cx).projects().into_iter().find(|p| p.index == index) else { return };
    open_dialog(Target::Folder { index, host: project.host }, None, window, cx);
}

/// The projects the list shows, to choose one of.
fn pick_project(placeholder: String, window: &mut Window, cx: &mut App, chosen: impl Fn(usize, &mut App) + 'static) {
    let choices: Vec<Choice> = {
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        shell
            .projects()
            .into_iter()
            .map(|Shown { index, host, name, root, .. }| Choice {
                label: name,
                detail: Some(match shell.far_name(host) {
                    Some(far) => t!("project-pick-detail-on", path = root.display().to_string(), host = far),
                    None => root.display().to_string(),
                }),
                value: index.to_string(),
            })
            .collect()
    };
    picker::open(
        choices,
        placeholder,
        t!("project-pick-none"),
        move |value, cx| {
            if let Ok(index) = value.parse() {
                chosen(index, cx)
            }
        },
        window,
        cx,
    );
}

/// A picker's choice comes with no window; the dialog opens in the active
/// one, once the picker's own dialog has closed.
fn open_in_active(open: impl FnOnce(&mut Window, &mut App) + 'static, cx: &mut App) {
    let Some(handle) = cx.active_window() else { return };
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| open(window, cx));
    });
}

fn open_dialog(target: Target, from: Option<molf_layout::WindowId>, window: &mut Window, cx: &mut App) {
    let shell = shell::shell(cx);
    // A new project starts from where the person is: the folder of the tab
    // in front when it is on that host, else that host's home.
    let start = match (&target, from) {
        (Target::Project { host }, Some(id)) => {
            let shell = shell.read(cx);
            let (on, cwd) = shell.new_terminal_at(id, Some(*host));
            (on == *host).then(|| molf_proto::WirePath::new(cwd).display_from(shell.home_of(*host)))
        }
        _ => None,
    };
    let view = cx.new(|cx| {
        let folder = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(t!("add-project-folder-placeholder"));
            if let Some(start) = &start {
                input.set_value(start.clone(), window, cx);
            }
            input
        });
        let name = matches!(target, Target::Project { .. })
            .then(|| cx.new(|cx| InputState::new(window, cx).placeholder(t!("add-project-name-placeholder"))));
        let mut subscriptions =
            vec![cx.subscribe_in(&folder, window, |this: &mut ProjectDialog, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.confirm(window, cx),
                InputEvent::Change => {
                    this.refused = None;
                    cx.notify();
                }
                _ => {}
            })];
        if let Some(name) = &name {
            subscriptions.push(cx.subscribe_in(name, window, |this: &mut ProjectDialog, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.confirm(window, cx);
                }
            }));
        }
        ProjectDialog { target, folder, name, refused: None, _subscriptions: subscriptions }
    });
    let focus = view.read(cx).folder.read(cx).focus_handle(cx);
    let title = {
        let shell = shell.read(cx);
        match &view.read(cx).target {
            Target::Project { host } => t!("add-project-title", host = shell.host_name(*host)),
            Target::Folder { index, .. } => {
                let name = shell.projects().into_iter().find(|p| p.index == *index).map(|p| p.name).unwrap_or_default();
                t!("add-folder-title", project = name)
            }
        }
    };
    window.open_dialog(cx, move |dialog, window, _| {
        let view = view.clone();
        dialog
            .title(SharedString::from(title.clone()))
            .w(scaled_px(480., window))
            // Enter is the fields' own Add: the dialog's would close it
            // before the folder is checked.
            .on_ok(|_, _, _| false)
            .content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| window.focus(&focus, cx));
}

impl ProjectDialog {
    /// Checked against the projects as they are, and refused in the dialog;
    /// accepted, the dialog closes and the file is written.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.folder.read(cx).value().to_string();
        let name = self.name.as_ref().map(|name| name.read(cx).value().to_string()).unwrap_or_default();
        let host = match self.target {
            Target::Project { host } | Target::Folder { host, .. } => host,
        };
        if let Err(refused) = shell::shell(cx).read(cx).check_folder(host, &typed) {
            self.refused = Some(refused);
            cx.notify();
            return;
        }
        let target = self.target.clone();
        shell::later(cx, move |shell, cx| {
            // Checked a moment ago; a file that changed since is said like
            // any other refusal of a write.
            let _ = match target {
                Target::Project { host } => shell.add_project(host, &typed, &name, cx),
                Target::Folder { index, .. } => shell.add_project_folder(index, &typed, cx),
            };
        });
        window.close_dialog(cx);
    }
}

impl Render for ProjectDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let mono = theme.mono_font_family.clone();
        let about = match self.target {
            Target::Project { .. } => t!("add-project-folder-about"),
            Target::Folder { .. } => t!("add-folder-folder-about"),
        };
        let refused = self.refused.as_ref().map(|refused| match refused {
            Refused::NotAbsolute => t!("add-project-not-absolute"),
            Refused::Known(name) => t!("add-project-known", name = name.as_str()),
        });
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().child(t!("add-project-folder")))
                    .child(
                        div()
                            .debug_selector(|| "add-project-folder".into())
                            .child(Input::new(&self.folder).font_family(mono)),
                    )
                    .child(div().text_xs().text_color(muted).child(about)),
            )
            .children(self.name.as_ref().map(|name| {
                v_flex().gap_2().child(div().text_sm().child(t!("add-project-name"))).child(Input::new(name))
            }))
            .children(refused.map(|refused| {
                div().debug_selector(|| "add-project-refused".into()).text_sm().text_color(danger).child(refused)
            }))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("add-project-cancel")
                            .label(t!("dialog-cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        div().debug_selector(|| "add-project-add".into()).child(
                            Button::new("add-project-add")
                                .label(t!("add-project-add"))
                                .primary()
                                .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                        ),
                    ),
            )
    }
}
