//! Folder account choices use paths and accounts from that folder's host.

use crate::{
    gui::{
        shell::{self, Shell},
        table::HostId,
    },
    t,
};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{Context, Window};
use molf_core::accounts::{label, most_used, rounded, short_label};
use molf_proto::{Call, CallResult, Provider, WirePath};
use std::path::Path;

pub(in crate::gui) fn menu(
    mut menu: PopupMenu,
    host: HostId,
    folder: &Path,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    shell::later(cx, move |shell, cx| shell.refresh_usage(host, cx));
    for provider in Provider::ALL {
        let Some(accounts) =
            shell::shell(cx).read(cx).accounts_of(host, provider).cloned().filter(|accounts| !accounts.list.is_empty())
        else {
            continue;
        };
        let folder = WirePath::from(folder);
        let title = match provider {
            Provider::Claude => t!("project-claude-account"),
            Provider::Codex => t!("project-codex-account"),
        };
        menu = menu.submenu(title, window, cx, move |menu, _, _| {
            let inherited = !accounts.folders.projects.iter().any(|p| p.folder == folder);
            let cleared = folder.clone();
            let menu = menu
                .item(PopupMenuItem::new(t!("project-account-inherit")).checked(inherited).on_click(move |_, _, cx| {
                    let folder = cleared.clone();
                    shell::later(cx, move |shell, cx| shell.set_project_account(host, provider, folder, None, cx));
                }))
                .separator();
            accounts.list.iter().fold(menu, |menu, account| {
                let title = match most_used(account) {
                    Some(percent) => t!("project-account-used", account = label(account), percent = rounded(percent)),
                    None => label(account),
                };
                let active = accounts.account_for(folder.as_path()) == &account.dir;
                let (folder, dir) = (folder.clone(), account.dir.clone());
                menu.item(PopupMenuItem::new(title).checked(active).on_click(move |_, _, cx| {
                    let (folder, dir) = (folder.clone(), dir.clone());
                    shell::later(cx, move |shell, cx| shell.set_project_account(host, provider, folder, Some(dir), cx));
                }))
            })
        });
    }
    menu
}

impl Shell {
    pub(in crate::gui) fn set_project_account(
        &mut self,
        host: HostId,
        provider: Provider,
        folder: WirePath,
        account: Option<WirePath>,
        _: &mut Context<Self>,
    ) {
        if !self.connected_to(host) {
            return;
        }
        self.request(host, Call::SetProjectAccount { provider, folder, account }, move |shell, result, cx| {
            if let CallResult::Error(error) = result {
                shell.fail(host, &error, cx);
            }
        });
    }

    pub(in crate::gui) fn project_account_about(&self, host: HostId, folder: &Path) -> Vec<String> {
        Provider::ALL
            .into_iter()
            .filter_map(|provider| {
                let accounts = self.accounts_of(host, provider)?;
                let project = accounts.project_for(folder)?;
                let account = accounts
                    .list
                    .iter()
                    .find(|a| a.dir == project.account)
                    .map(short_label)
                    .unwrap_or_else(|| project.account.display());
                Some(match provider {
                    Provider::Claude => t!("project-claude-account-about", account = account),
                    Provider::Codex => t!("project-codex-account-about", account = account),
                })
            })
            .collect()
    }
}
