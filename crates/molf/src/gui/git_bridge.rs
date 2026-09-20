//! Panel inputs and subscription ownership, independent of the dock view.
use super::{Notice, Workspace};
use crate::gui::state::{GitPanelState, TabAddress, WindowId};
use futures::{StreamExt as _, channel::mpsc};
use gpui::{App, Context};
use molf_client::Client;
use molf_proto::{Call, CallResult, GitContextSource, WirePath};
use std::{collections::HashMap, path::PathBuf, sync::Arc};

pub struct GitInput {
    pub source: GitContextSource,
    pub saved: GitPanelState,
    pub client: Option<Arc<Client>>,
}

pub(super) struct Control {
    client: Arc<Client>,
    queue: mpsc::UnboundedSender<Call>,
    interests: HashMap<WindowId, PathBuf>,
}

impl Workspace {
    pub fn allocate_git_context(&mut self, window: WindowId) -> u32 {
        let id = self.next_git_context;
        self.next_git_context = id.checked_add(1).expect("Git context ID space exhausted");
        if let Some(record) = self.windows.get_mut(&window) {
            record.git_context = Some(id);
        }
        id
    }

    pub fn git_panel_input(&self, window: WindowId, cx: &App) -> GitInput {
        let record = self.windows.get(&window);
        let source = record
            .and_then(|r| r.active_tab)
            .and_then(|id| self.tabs.get(&id))
            .map(|tab| match &tab.address {
                TabAddress::Terminal { session } => GitContextSource::Session { session: *session },
                TabAddress::File { root, path, .. } => GitContextSource::Path {
                    path: WirePath::new(root.join(path)),
                },
                TabAddress::Diff { root, .. } => GitContextSource::Path {
                    path: WirePath::new(root),
                },
                _ => GitContextSource::None,
            })
            .unwrap_or(GitContextSource::None);
        GitInput {
            source,
            saved: record.map(|r| r.git.clone()).unwrap_or_default(),
            client: self.client(cx),
        }
    }

    pub fn save_git_panel(
        &mut self,
        window: WindowId,
        saved: GitPanelState,
        cx: &mut Context<Self>,
    ) {
        if let Some(record) = self.windows.get_mut(&window) {
            record.git = saved;
        }
        // The caller can be a panel that dock serialization will read.
        let workspace = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |ws, cx| ws.save(cx));
        });
    }

    pub fn git_control(&mut self, call: Call, cx: &mut Context<Self>) {
        let Some(client) = self.client(cx) else {
            return;
        };
        if self
            .git_control
            .as_ref()
            .is_none_or(|control| !Arc::ptr_eq(&control.client, &client))
        {
            let (queue, mut calls) = mpsc::unbounded::<Call>();
            self.git_control = Some(Control {
                client: client.clone(),
                queue,
                interests: HashMap::new(),
            });
            cx.spawn(async move |workspace, cx| {
                // A late asynchronous Watch must not recreate an interest after
                // its Unwatch. Await acknowledgements in subscription order;
                // Git mutations never enter this queue and are never replayed.
                while let Some(call) = calls.next().await {
                    match client.request(call).await {
                        Ok(CallResult::Error(error)) => {
                            let _ = workspace.update(cx, |_, cx| {
                                cx.emit(Notice(crate::errors::describe(&error)))
                            });
                        }
                        Err(_) => break,
                        _ => {}
                    }
                }
            })
            .detach();
        }
        if let Some(control) = &self.git_control {
            let _ = control.queue.unbounded_send(call);
        }
    }

    pub fn git_interest(
        &mut self,
        window: WindowId,
        root: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let previous = self
            .git_control
            .as_mut()
            .and_then(|control| control.interests.remove(&window));
        if let Some(previous) = previous {
            if !self
                .git_control
                .as_ref()
                .is_some_and(|control| control.interests.values().any(|root| root == &previous))
                && root.as_ref() != Some(&previous)
            {
                self.git_control(
                    Call::GitUnwatch {
                        root: WirePath::new(previous),
                    },
                    cx,
                );
            }
        }
        if let Some(root) = root {
            // Repeated Watch also delivers the current snapshot to a newly
            // visible second panel without starting a second service watcher.
            self.git_control(
                Call::GitWatch {
                    root: WirePath::new(&root),
                },
                cx,
            );
            if let Some(control) = &mut self.git_control {
                control.interests.insert(window, root);
            }
        }
    }

    pub(super) fn git_window_closed(&mut self, window: WindowId, cx: &mut Context<Self>) {
        self.git_interest(window, None, cx);
        if let Some(id) = self
            .windows
            .get(&window)
            .and_then(|record| record.git_context)
        {
            self.git_control(Call::GitContextUnwatch { id }, cx);
        }
    }
}
