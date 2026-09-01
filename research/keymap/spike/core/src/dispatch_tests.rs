//! Does the action actually arrive — in a window, through a focus tree.
//!
//! The layer tests answer "which binding wins". This one answers the question
//! after it: the binding is matched, the action is built, and something has to
//! *receive* it. That is where the plugin question gets settled — a plugin
//! command is one action type carrying two ids, so the listener has to read the
//! ids off the dispatched action, not off the one it registered with.

use std::{cell::RefCell, rc::Rc};

use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, Keymap, ParentElement,
    Render, TestAppContext, Window, div,
};

use crate::{Commands, Layer, actions, commands::PluginManifest, file};

const DEFAULT: &str = include_str!("../../keymaps/default.json");
const PLATFORM: &str = include_str!("../../keymaps/default-linux.json");
const USER: &str = include_str!("../../keymaps/user.json");
const SCM: &str = include_str!("../../plugins/scm.json");

/// A window shaped like molf's: a workspace holding a pane holding a terminal.
/// Each level declares its own key context, which is the whole reason a key can
/// mean one thing over a shell and another over a tab strip.
struct Workbench {
    /// The focus lives on the *terminal*, not on the workspace: GPUI builds the
    /// context stack from the path to the focused node, so a binding written
    /// for `Terminal` is dead unless the terminal is what holds focus. Found by
    /// this test failing — with focus on the root, `ctrl-c` in a terminal did
    /// nothing at all.
    terminal_focus: FocusHandle,
    log: Rc<RefCell<Vec<String>>>,
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.focus(&self.terminal_focus, cx);
        let log = self.log.clone();
        let terminal_log = self.log.clone();
        let unclaimed_log = self.log.clone();
        let plugin_log = self.log.clone();

        div()
            .key_context("Workspace")
            .on_action(move |_: &actions::NewTerminal, _, _| {
                log.borrow_mut().push("workspace::NewTerminal".into())
            })
            .on_action(move |run: &actions::Run, _, _| {
                // The ids come off the dispatched action. `on_boxed_action`
                // would hand back the action it was *registered* with instead
                // (gpui/src/elements/div.rs:453) — which is exactly wrong for a
                // carrier action, and the reason this listener is typed.
                plugin_log.borrow_mut().push(format!("{}::{}", run.plugin, run.command))
            })
            .child(
                div().key_context("Pane").child(
                    div()
                        .key_context("Terminal")
                        .track_focus(&self.terminal_focus)
                        .on_action(move |send: &actions::SendKeystroke, _, _| {
                            terminal_log.borrow_mut().push(format!("pty <- {}", send.0))
                        })
                        // What a terminal really is: the handler for everything
                        // no binding claimed. GPUI runs bindings first and only
                        // then key-down listeners, so this fires exactly when
                        // the keymap stayed silent — which is why molf-first
                        // needs no allowlist and no probing dispatch.
                        .on_key_down(move |event: &KeyDownEvent, _, _| {
                            unclaimed_log
                                .borrow_mut()
                                .push(format!("pty <- {}", event.keystroke.unparse()))
                        }),
                ),
            )
    }
}

fn window(cx: &mut TestAppContext) -> (gpui::AnyWindowHandle, Rc<RefCell<Vec<String>>>) {
    let log = Rc::new(RefCell::new(Vec::new()));

    cx.update(|cx| {
        let mut commands = Commands::from_app(cx);
        let manifest: PluginManifest = serde_json::from_str(SCM).expect("manifest");
        commands.add_plugin(&manifest);
        let plugin_layer = crate::plugin_layer(&commands);

        let mut keymap = Keymap::default();
        for (layer, text) in [
            (Layer::Default, DEFAULT),
            (Layer::Platform, PLATFORM),
            (Layer::Plugin, plugin_layer.as_str()),
            (Layer::User, USER),
        ] {
            keymap.add_bindings(file::load(text, layer, &commands, cx).bindings);
        }
        cx.bind_keys(keymap.bindings().cloned().collect::<Vec<_>>());
    });

    let handle =
        cx.add_window(|_, cx| Workbench { terminal_focus: cx.focus_handle(), log: log.clone() });
    (handle.into(), log)
}

#[gpui::test]
fn a_default_key_reaches_its_handler(cx: &mut TestAppContext) {
    let (handle, log) = window(cx);
    cx.simulate_keystrokes(handle, "ctrl-shift-t");
    assert_eq!(log.borrow().as_slice(), ["workspace::NewTerminal"]);
}

#[gpui::test]
fn an_unclaimed_key_reaches_the_pty(cx: &mut TestAppContext) {
    let (handle, log) = window(cx);
    cx.simulate_keystrokes(handle, "ctrl-c");
    assert_eq!(log.borrow().as_slice(), ["pty <- ctrl-c"]);
}

#[gpui::test]
fn a_key_handed_back_reaches_the_pty_too(cx: &mut TestAppContext) {
    // ctrl-shift-p is claimed by the defaults and returned to the terminal by
    // the user's file. It arrives through the action, not through the key-down
    // listener — but it arrives.
    let (handle, log) = window(cx);
    cx.simulate_keystrokes(handle, "ctrl-shift-p");
    assert_eq!(log.borrow().as_slice(), ["pty <- ctrl-shift-p"]);
}

#[gpui::test]
fn a_plugin_command_arrives_with_its_ids(cx: &mut TestAppContext) {
    let (handle, log) = window(cx);
    cx.simulate_keystrokes(handle, "ctrl-shift-g");
    assert_eq!(log.borrow().as_slice(), ["scm::commit"]);
}
