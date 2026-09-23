//! The seam between the registry and GPUI: the action types exist, GPUI reads
//! arguments the way the registry describes them, and installing bindings
//! leaves the widget library's alone.
//!
//! Here rather than in `molf-keymap` so that crate keeps no GPUI in its
//! dev-dependencies and really tests without it.

use gpui::{KeyBinding, KeyContext, Keystroke, TestAppContext, actions};
use molf_keymap::{ArgType, Args, COMMANDS, install, load};
use molf_platform::Platform;
use serde_json::{Value, json};

actions!(library, [FocusNext]);

/// Arguments of the shape the registry declares.
fn example(args: &Args) -> Option<Value> {
    let one = |kind: &ArgType| match kind {
        ArgType::Number => json!(3),
        ArgType::String => json!("text"),
        ArgType::Choice(choices) => json!(choices[0]),
    };
    match args {
        Args::None => None,
        Args::Value(_, kind) => Some(one(kind)),
        Args::Fields(fields) => Some(Value::Object(
            fields
                .iter()
                .map(|(name, kind)| (name.to_string(), one(kind)))
                .collect(),
        )),
    }
}

#[gpui::test]
fn every_command_is_an_action_and_every_action_of_ours_is_a_command(cx: &mut TestAppContext) {
    cx.update(|cx| {
        for spec in COMMANDS {
            let built = cx.build_action(spec.id, example(&spec.args));
            assert!(built.is_ok(), "{}: {:?}", spec.id, built.err());
            assert_eq!(built.unwrap().name(), spec.id);
        }

        let namespaces: Vec<&str> = COMMANDS
            .iter()
            .map(|spec| spec.id.split_once("::").unwrap().0)
            .collect();
        for name in cx.all_action_names() {
            let namespace = name.split_once("::").map_or("", |(namespace, _)| namespace);
            if namespaces.contains(&namespace) {
                assert!(
                    COMMANDS.iter().any(|spec| spec.id == *name),
                    "{name} is an action without a registry entry, so without a name"
                );
            }
        }
    });
}

#[gpui::test]
fn gpui_reads_arguments_the_way_the_registry_describes_them(cx: &mut TestAppContext) {
    cx.update(|cx| {
        use molf_keymap::actions::{terminal::SendKeystroke, workspace};

        let tab = cx
            .build_action("workspace::ActivateTab", Some(json!(3)))
            .unwrap();
        assert!(tab.partial_eq(&workspace::ActivateTab(3)));

        let focus = cx
            .build_action("workspace::FocusPane", Some(json!({ "dir": "left" })))
            .unwrap();
        assert!(focus.partial_eq(&workspace::FocusPane {
            dir: molf_keymap::Direction::Left
        }));

        let sent = cx
            .build_action("terminal::SendKeystroke", Some(json!("ctrl-shift-t")))
            .unwrap();
        assert!(sent.partial_eq(&SendKeystroke("ctrl-shift-t".to_string())));

        // What the registry refuses, GPUI refuses too.
        assert!(
            cx.build_action("workspace::FocusPane", Some(json!({ "dir": "west" })))
                .is_err()
        );
        assert!(
            cx.build_action("workspace::FocusPane", Some(json!({ "dir": "up", "x": 1 })))
                .is_err()
        );
        assert!(
            cx.build_action("workspace::ActivateTab", Some(json!("three")))
                .is_err()
        );
    });
}

#[gpui::test]
fn gpui_accepts_every_shipped_binding_of_both_platforms(cx: &mut TestAppContext) {
    cx.update(|cx| {
        for platform in Platform::ALL {
            let loaded = load(platform, None);
            let refused = install(cx, &loaded);
            assert_eq!(refused, [], "{platform:?}");
            let installed = cx.key_bindings().borrow().bindings().count();
            assert_eq!(
                installed,
                loaded.bindings.len(),
                "{platform:?}: reinstalling replaces"
            );
        }
    });
}

fn resolve(cx: &gpui::App, key: &str, path: &[&str]) -> Option<String> {
    let contexts: Vec<KeyContext> = path
        .iter()
        .map(|name| KeyContext::parse(name).unwrap())
        .collect();
    let (bindings, _) = cx
        .key_bindings()
        .borrow()
        .bindings_for_input(&[Keystroke::parse(key).unwrap()], &contexts);
    bindings
        .first()
        .map(|binding| binding.action().name().to_string())
}

#[gpui::test]
fn gpui_resolves_the_way_the_loader_says(cx: &mut TestAppContext) {
    cx.update(|cx| {
        install(cx, &load(Platform::Linux, None));
        // The order of sections in the shipped file is what makes this work.
        assert_eq!(resolve(cx, "ctrl-shift-t", &["Workspace", "Terminal"]).as_deref(), Some("workspace::NewTerminal"));
        assert_eq!(resolve(cx, "ctrl-shift-f", &["Workspace", "Terminal"]).as_deref(), Some("terminal::Find"));
        assert_eq!(resolve(cx, "ctrl-shift-f", &["Workspace", "Terminal", "SearchBar"]).as_deref(), Some("terminal::Find"));
        assert_eq!(resolve(cx, "ctrl-c", &["Workspace", "Terminal"]).as_deref(), Some("terminal::SendKeystroke"));

        // Acceptance 2: the key is given back to the pty in the terminal only…
        let user = r#"{ "bindings": [
          { "context": "Terminal", "bindings": { "ctrl-shift-t": ["terminal::SendKeystroke", "ctrl-shift-t"] } },
          { "bindings": { "ctrl-shift-b": null, "ctrl-shift-d": "workspace::SplitDown" } }
        ] }"#;
        let loaded = load(Platform::Linux, Some(user));
        assert_eq!(install(cx, &loaded), []);
        assert_eq!(resolve(cx, "ctrl-shift-t", &["Workspace", "Terminal"]).as_deref(), Some("terminal::SendKeystroke"));
        assert_eq!(resolve(cx, "ctrl-shift-t", &["Workspace", "SessionList"]).as_deref(), Some("workspace::NewTerminal"));
        // …`null` silences the default, and the person's row beats it.
        assert_eq!(resolve(cx, "ctrl-shift-b", &["Workspace"]), None);
        assert_eq!(resolve(cx, "ctrl-shift-d", &["Workspace"]).as_deref(), Some("workspace::SplitDown"));

        // …and deleting the rows gives the defaults back without a restart.
        install(cx, &load(Platform::Linux, None));
        assert_eq!(resolve(cx, "ctrl-shift-t", &["Workspace", "Terminal"]).as_deref(), Some("workspace::NewTerminal"));
        assert_eq!(resolve(cx, "ctrl-shift-b", &["Workspace"]).as_deref(), Some("workspace::FocusSidebar"));
        assert_eq!(resolve(cx, "ctrl-shift-d", &["Workspace"]).as_deref(), Some("workspace::SplitRight"));
    });
}

#[gpui::test]
fn the_widget_librarys_bindings_survive_a_reinstall(cx: &mut TestAppContext) {
    cx.update(|cx| {
        // What gpui-component does at start: keys on the root, no meta.
        cx.bind_keys([KeyBinding::new("tab", FocusNext, None)]);

        for _ in 0..3 {
            install(cx, &load(Platform::Linux, None));
        }
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        let library: Vec<_> = keymap
            .bindings()
            .filter(|binding| binding.action().name() == "library::FocusNext")
            .collect();
        assert_eq!(library.len(), 1, "kept, and not duplicated");
        drop(keymap);

        // An input field keeps `tab`; a terminal, being deeper, gets it as bytes.
        assert_eq!(
            resolve(cx, "tab", &["Workspace", "Input"]).as_deref(),
            Some("library::FocusNext")
        );
        assert_eq!(
            resolve(cx, "tab", &["Workspace", "Terminal"]).as_deref(),
            Some("terminal::SendKeystroke")
        );
    });
}
