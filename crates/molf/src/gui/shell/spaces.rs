//! Window-side project workspaces (W13): the sidebar supplies identities;
//! the layout owns their trees, including the ones not on view.

use std::collections::HashMap;

use gpui_kit::Context;
use molf_layout::{Place, Space, WindowId};

use super::{Shell, projects::ListFolder};
use crate::{gui::table::Key, t};

/// Keep the window as well as the space: a requested group can be parked
/// or removed before the daemon answers.
#[derive(Clone)]
pub(in crate::gui) struct SpawnPlace {
    pub place: Place,
    pub workspace: Option<(WindowId, Option<Space>)>,
}

impl ListFolder {
    pub fn space(&self) -> Space {
        Space { host: self.host, root: self.root.as_ref().map(|root| root.to_string_lossy().into_owned()) }
    }
}

impl Shell {
    pub fn workspaces_on(&self) -> bool {
        self.settings().sidebar.workspaces == molf_settings::gui::Workspaces::Projects
    }

    pub fn spaces(&self) -> HashMap<Key, Space> {
        self.list_folders()
            .into_iter()
            .flat_map(|folder| {
                let space = folder.space();
                folder.rows.into_iter().map(move |row| (row.key, space.clone()))
            })
            .collect()
    }

    pub fn space_of(&self, session: Key) -> Option<Space> {
        self.workspaces_on().then(|| self.spaces().remove(&session)).flatten()
    }

    pub fn space_folder(&self, space: &Space) -> Option<ListFolder> {
        self.list_folders().into_iter().find(|folder| folder.space() == *space)
    }

    pub fn space_name(&self, space: &Space) -> String {
        if space.root.is_none() {
            use crate::gui::sessions::project::{Mine, other_name};
            return other_name(
                Mine::of(self.far_name(space.host).is_none(), self.remote_hosts()),
                cfg!(target_os = "macos"),
            );
        }
        self.space_folder(space).map(|folder| folder.name).unwrap_or_else(|| {
            let root = space.root.as_deref().unwrap_or_default();
            crate::gui::look::folder_tail(root)
        })
    }

    pub fn enter_space(&mut self, window: WindowId, space: Option<Space>, cx: &mut Context<Self>) {
        if self.workspaces_on() {
            // Mouse-down in the list made its group active. Park the
            // island with its last front group, not the list's neighbour.
            let front = self.front_of(window).and_then(|key| self.model().tab_of(key));
            self.apply(cx, |ws| {
                if let Some(tab) = front {
                    ws.select(tab)?;
                }
                ws.switch_space(window, space)
            })
            .ok();
        }
    }

    /// Only unsorted trees are filed. A cwd update never moves a tab that
    /// the person has already placed in a workspace.
    pub(in crate::gui) fn sort_spaces(&mut self, cx: &mut Context<Self>) {
        let needed = if self.workspaces_on() {
            self.model().has_unsorted()
        } else {
            self.model().windows().iter().any(|w| w.space().is_some() || !w.parked().is_empty())
        };
        if needed {
            self.apply(cx, |_| ());
        }
    }

    /// Sidebar order, then orphan trees kept by this window. The picker
    /// includes empty projects; keyboard cycling skips them.
    pub fn project_spaces(&self, window: WindowId, populated: bool) -> Vec<Option<Space>> {
        let Some(window) = self.model().window(window) else { return Vec::new() };
        let owns = |space: &Space| {
            (window.space() == Some(space) && window.tabs().any(|tab| tab.session().is_some()))
                || window.parked().iter().any(|tree| tree.space.as_ref() == Some(space))
        };
        let mut spaces = Vec::new();
        for folder in self.list_folders() {
            let space = folder.space();
            if (!populated || !folder.rows.is_empty() || owns(&space)) && !spaces.contains(&Some(space.clone())) {
                spaces.push(Some(space));
            }
        }
        for tree in window.parked() {
            if !spaces.contains(&tree.space) {
                spaces.push(tree.space.clone());
            }
        }
        if window.tabs().any(|tab| tab.session().is_some()) {
            let current = window.space().cloned();
            if !spaces.contains(&current) {
                spaces.push(current);
            }
        }
        spaces
    }

    pub fn switch_project(&mut self, window: WindowId, delta: isize, cx: &mut Context<Self>) {
        if !self.workspaces_on() {
            return;
        }
        let spaces = self.project_spaces(window, true);
        if spaces.is_empty() {
            return;
        }
        let current = self.model().window(window).and_then(|w| w.space()).cloned();
        let next = match spaces.iter().position(|space| space == &current) {
            Some(index) => (index as isize + delta).rem_euclid(spaces.len() as isize) as usize,
            None if delta < 0 => spaces.len() - 1,
            None => 0,
        };
        self.enter_space(window, spaces[next].clone(), cx);
    }

    pub fn project_choices(&self, window: WindowId) -> Vec<crate::gui::picker::Choice> {
        if !self.workspaces_on() {
            return Vec::new();
        }
        self.project_spaces(window, false)
            .into_iter()
            .map(|space| {
                let label =
                    space.as_ref().map_or_else(|| t!("project-switch-unsorted"), |space| self.space_name(space));
                let owns = self.model().window(window).is_some_and(|w| {
                    w.all_tabs().any(|tab| tab.session().is_some() && w.space_of_tab(tab.id) == Some(space.as_ref()))
                });
                let detail = space.as_ref().map(|space| {
                    let host = self.host_name(space.host);
                    if owns { t!("project-switch-open-here", host = host) } else { host }
                });
                crate::gui::picker::Choice {
                    label,
                    detail,
                    value: serde_json::to_string(&space).expect("space serializes"),
                }
            })
            .collect()
    }

    pub(in crate::gui) fn spawn_place(&self, place: Place) -> SpawnPlace {
        let window = match place {
            Place::Window(window) => Some(window),
            Place::Group { group, .. } | Place::Edge { group, .. } => self.model().find_group(group),
            Place::NewWindow { .. } => None,
        };
        let workspace = window.and_then(|id| Some((id, self.model().window(id)?.space().cloned())));
        SpawnPlace { place, workspace }
    }
}
