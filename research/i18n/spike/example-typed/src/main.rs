//! The same interface strings as `../example`, but reached through generated
//! functions instead of a macro over a runtime loader.

mod l10n;

use l10n::{L10n, L10nLanguage};

fn tab_labels(strs: &L10nLanguage, exit_code: Option<i32>, open_tabs: usize) -> Vec<String> {
    vec![
        strs.msg_tab_close().to_string(),
        strs.msg_tab_close_tooltip().to_string(),
        match exit_code {
            Some(code) => strs.msg_agent_exited(code).to_string(),
            None => strs.msg_agent_running().to_string(),
        },
        strs.msg_tabs_open(open_tabs).to_string(),
    ]
}

fn main() {
    let strs = L10n::En.load();
    for line in tab_labels(&strs, None, 1) {
        println!("{line}");
    }
    for line in tab_labels(&strs, Some(130), 5) {
        println!("{line}");
    }
    println!("{}", strs.msg_plugin_not_responding("scm"));
}
