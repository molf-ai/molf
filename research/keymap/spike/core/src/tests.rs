//! What the layers actually do, checked without a window.
//!
//! These run in `cargo test` in a tenth of a second, because everything they
//! ask about — precedence, chords, unbinding, plugin commands, the wording of
//! an error — is decided before a pixel is drawn. Only "who got the key while a
//! shell was running" needs a real window, and that lives in `demo`.

use gpui::{Action, Keymap, KeyContext, Keystroke, TestAppContext};

use crate::{
    Commands, Layer, Platform,
    actions::{self},
    commands::PluginManifest,
    edit, file,
};

const DEFAULT: &str = include_str!("../../keymaps/default.json");
const MACOS: &str = include_str!("../../keymaps/default-macos.json");
const LINUX: &str = include_str!("../../keymaps/default-linux.json");
const USER: &str = include_str!("../../keymaps/user.json");
const SCM: &str = include_str!("../../plugins/scm.json");

/// Shipped defaults for one platform. Loading these by value rather than by
/// `cfg!` is what lets both sets be tested on one machine.
fn platform_defaults(platform: Platform) -> &'static str {
    match platform {
        Platform::Macos => MACOS,
        Platform::Linux | Platform::Windows => LINUX,
    }
}

/// Build the keymap the way the application would, and hand back what matched.
fn resolve(cx: &mut TestAppContext, keys: &str, context: &[&str]) -> (Vec<String>, Vec<file::Problem>) {
    resolve_on(cx, Platform::Linux, USER, keys, context)
}

fn resolve_on(
    cx: &mut TestAppContext,
    platform: Platform,
    user: &str,
    keys: &str,
    context: &[&str],
) -> (Vec<String>, Vec<file::Problem>) {
    cx.update(|cx| {
        let mut commands = Commands::from_app(cx);
        let manifest: PluginManifest = serde_json::from_str(SCM).expect("manifest");
        commands.add_plugin(&manifest);

        let mut keymap = Keymap::default();
        let mut problems = Vec::new();
        // Weakest first, exactly as `Keymaps::apply` does it.
        let plugin_layer = crate::plugin_layer(&commands);
        for (layer, text) in [
            (Layer::Default, DEFAULT),
            (Layer::Platform, platform_defaults(platform)),
            (Layer::Plugin, plugin_layer.as_str()),
            (Layer::User, user),
        ] {
            let loaded = file::load(text, layer, &commands, cx);
            problems.extend(loaded.problems);
            keymap.add_bindings(loaded.bindings);
        }

        let stack: Vec<KeyContext> = context
            .iter()
            .map(|source| KeyContext::parse(source).expect("context"))
            .collect();
        let input: Vec<Keystroke> = keys
            .split_whitespace()
            .map(|key| Keystroke::parse(key).expect("keystroke"))
            .collect();

        let (bindings, _pending) = keymap.bindings_for_input(&input, &stack);
        (
            bindings.iter().map(|binding| describe(binding.action())).collect(),
            problems,
        )
    })
}

fn describe(action: &dyn Action) -> String {
    if let Some(run) = action.as_any().downcast_ref::<actions::Run>() {
        return format!("{}::{}", run.plugin, run.command);
    }
    if let Some(send) = action.as_any().downcast_ref::<actions::SendKeystroke>() {
        return format!("terminal::SendKeystroke({})", send.0);
    }
    action.name().to_string()
}

#[gpui::test]
fn a_user_can_take_a_key_from_the_shell(cx: &mut TestAppContext) {
    // The defaults leave ctrl-k alone — it is readline's kill-line. The user
    // decides otherwise, and molf-first means the decision holds over a
    // terminal too.
    let (matched, problems) = resolve(cx, "ctrl-k", &["Workspace", "Pane", "Terminal"]);
    assert_eq!(matched.first().map(String::as_str), Some("workspace::CommandPalette"), "{matched:?}");
    assert!(problems.is_empty(), "{problems:?}");
}

#[gpui::test]
fn a_declared_key_belongs_to_the_application_over_a_terminal(cx: &mut TestAppContext) {
    // This is molf-first in one assertion: no `Terminal` exception, no policy
    // switch — a declared binding matches with a terminal focused.
    let (matched, _) = resolve(cx, "ctrl-shift-t", &["Workspace", "Pane", "Terminal"]);
    assert_eq!(matched.first().map(String::as_str), Some("workspace::NewTerminal"), "{matched:?}");
}

#[gpui::test]
fn null_unbinds(cx: &mut TestAppContext) {
    let (matched, _) = resolve(cx, "ctrl-shift-w", &["Workspace"]);
    assert!(matched.is_empty(), "ctrl-shift-w should be unbound, got {matched:?}");
}

#[gpui::test]
fn plugin_command_is_bound_by_name(cx: &mut TestAppContext) {
    let (matched, _) = resolve(cx, "ctrl-shift-g", &["Workspace"]);
    assert_eq!(matched.first().map(String::as_str), Some("scm::commit"), "{matched:?}");
}

#[gpui::test]
fn plugin_wish_applies_but_is_weaker(cx: &mut TestAppContext) {
    let (matched, _) = resolve(cx, "ctrl-alt-c", &["Workspace"]);
    assert_eq!(matched.first().map(String::as_str), Some("scm::commit"), "{matched:?}");
}

#[gpui::test]
fn what_is_not_declared_belongs_to_the_terminal(cx: &mut TestAppContext) {
    // The other half of molf-first, and the reason the defaults are short: a
    // key nobody claimed matches nothing, so it reaches the pty untouched. No
    // allowlist of shell commands, no probing dispatch — an empty result.
    for key in ["ctrl-c", "ctrl-d", "ctrl-r", "ctrl-a", "ctrl-w"] {
        let (matched, _) = resolve(cx, key, &["Workspace", "Pane", "Terminal"]);
        assert!(matched.is_empty(), "{key} should reach the shell, got {matched:?}");
    }
}

#[gpui::test]
fn a_key_can_be_handed_back_to_the_pty(cx: &mut TestAppContext) {
    // The user gave ctrl-shift-p back to the terminal — an ordinary binding in
    // an ordinary file, no host-side rule involved.
    let (in_terminal, _) = resolve(cx, "ctrl-shift-p", &["Workspace", "Pane", "Terminal"]);
    assert_eq!(
        in_terminal.first().map(String::as_str),
        Some("terminal::SendKeystroke(ctrl-shift-p)"),
        "{in_terminal:?}"
    );

    // ...and only there: in a pane without a terminal it still opens the palette.
    let (in_pane, _) = resolve(cx, "ctrl-shift-p", &["Workspace", "Pane"]);
    assert_eq!(in_pane.first().map(String::as_str), Some("workspace::CommandPalette"), "{in_pane:?}");
}

#[gpui::test]
fn a_broken_line_does_not_break_the_file(cx: &mut TestAppContext) {
    let broken = r#"[
      {
        "bindings": {
          "ctrl-shift-t": "workspace::NewTerminal",
          "ctrl-shift-y": "workspace::SplitRigth",
          "not-a-key": "workspace::CloseTab",
          "ctrl-shift-u": "workspace::SplitDown"
        }
      }
    ]"#;

    let (bindings, problems) = cx.update(|cx| {
        let commands = Commands::from_app(cx);
        let loaded = file::load(broken, Layer::User, &commands, cx);
        (loaded.bindings.len(), loaded.problems)
    });

    assert_eq!(bindings, 2, "everything that parses is still bound");
    assert_eq!(problems.len(), 2, "{problems:?}");

    // A misspelled command: the loader says where, and what was probably meant.
    assert_eq!(problems[0].line, 5, "{}", problems[0]);
    assert!(problems[0].message.contains("did you mean"), "{}", problems[0].message);
    // A key that is not a key: caught by the same pass, in the same shape.
    assert_eq!(problems[1].line, 6, "{}", problems[1]);
    assert!(problems[1].message.contains("is not a key"), "{}", problems[1].message);
}

/// Numbers for `measurements.md`. Run with:
/// `cargo test -p molf-keymap measure -- --nocapture --ignored`
#[gpui::test]
#[ignore = "prints measurements, not an assertion"]
fn measure(cx: &mut TestAppContext) {
    use std::time::Instant;

    cx.update(|cx| {
        let mut commands = Commands::from_app(cx);
        let manifest: PluginManifest = serde_json::from_str(SCM).expect("manifest");
        commands.add_plugin(&manifest);
        let plugin_layer = crate::plugin_layer(&commands);

        // 1. What the four real layers cost.
        let started = Instant::now();
        let mut keymap = Keymap::default();
        let mut count = 0;
        for (layer, text) in [
            (Layer::Default, DEFAULT),
            (Layer::Platform, platform_defaults(Platform::current())),
            (Layer::Plugin, plugin_layer.as_str()),
            (Layer::User, USER),
        ] {
            let loaded = file::load(text, layer, &commands, cx);
            count += loaded.bindings.len();
            keymap.add_bindings(loaded.bindings);
        }
        println!("четыре слоя: {count} биндингов за {:.3} мс", started.elapsed().as_secs_f64() * 1000.0);

        // How much a rebind from the settings screen costs, comments kept.
        let started = Instant::now();
        let rounds = 1000;
        for _ in 0..rounds {
            std::hint::black_box(
                edit::rebind(USER, None, "ctrl-shift-k", "workspace::CommandPalette").expect("rebind"),
            );
        }
        println!(
            "переназначение с сохранением комментариев: {:.4} мс",
            started.elapsed().as_secs_f64() * 1000.0 / rounds as f64
        );

        // 2. A keymap the size of Zed's, to see where this stops being free.
        //    Zed ships ~1400 bindings in default-linux.json.
        let mut big = String::from("[{\"context\": \"Pane\", \"bindings\": {");
        for index in 0..1400 {
            let key = format!("ctrl-alt-{}", char::from(b'a' + (index % 26) as u8));
            big.push_str(&format!("\"{key} {index}\": \"workspace::NextTab\","));
        }
        big.push_str("}}]");

        let started = Instant::now();
        let loaded = file::load(&big, Layer::Default, &commands, cx);
        let parsed = started.elapsed();
        println!(
            "1400 биндингов: разбор и сборка {:.1} мс, проблем {}",
            parsed.as_secs_f64() * 1000.0,
            loaded.problems.len()
        );

        let mut big_keymap = Keymap::default();
        big_keymap.add_bindings(loaded.bindings);
        let stack: Vec<KeyContext> = ["Workspace", "Pane", "Terminal"]
            .iter()
            .map(|source| KeyContext::parse(source).expect("context"))
            .collect();
        let input = vec![Keystroke::parse("ctrl-c").expect("keystroke")];

        let started = Instant::now();
        let rounds = 10_000;
        for _ in 0..rounds {
            std::hint::black_box(big_keymap.bindings_for_input(&input, &stack));
        }
        let each = started.elapsed().as_secs_f64() * 1000.0 / rounds as f64;
        println!("матчинг по 1400 биндингам: {each:.4} мс на нажатие");

        let started = Instant::now();
        for _ in 0..rounds {
            std::hint::black_box(keymap.bindings_for_input(&input, &stack));
        }
        let each = started.elapsed().as_secs_f64() * 1000.0 / rounds as f64;
        println!("матчинг по {count} биндингам: {each:.4} мс на нажатие");

        // 3. The schema that feeds the user's editor.
        let started = Instant::now();
        let schema = crate::schema::keymap_schema(cx, &commands);
        let text = serde_json::to_string(&schema).expect("schema");
        println!(
            "схема: {} Б за {:.2} мс, команд {}",
            text.len(),
            started.elapsed().as_secs_f64() * 1000.0,
            commands.all().count()
        );
    });
}


#[gpui::test]
fn each_platform_gets_the_habits_of_its_own(cx: &mut TestAppContext) {
    // Not the same chord with a different modifier: on macOS `cmd-d` splits
    // because iTerm2 taught that, on Linux the habit is GNOME Terminal's
    // `ctrl-shift`. Both sets ship, one is loaded.
    let (mac, _) = resolve_on(cx, Platform::Macos, "[]", "cmd-d", &["Workspace", "Pane"]);
    assert_eq!(mac.first().map(String::as_str), Some("workspace::SplitRight"), "{mac:?}");

    let (linux, _) = resolve_on(cx, Platform::Linux, "[]", "ctrl-shift-right", &["Workspace", "Pane"]);
    assert_eq!(linux.first().map(String::as_str), Some("workspace::SplitRight"), "{linux:?}");

    // ...and neither set leaks into the other.
    let (mac_on_linux, _) = resolve_on(cx, Platform::Linux, "[]", "cmd-d", &["Workspace", "Pane"]);
    assert!(mac_on_linux.is_empty(), "{mac_on_linux:?}");

    // What is genuinely the same everywhere lives in the shared file and works
    // on both.
    for platform in [Platform::Macos, Platform::Linux] {
        let (shared, _) = resolve_on(cx, platform, "[]", "ctrl-tab", &["Workspace", "Pane"]);
        assert_eq!(shared.first().map(String::as_str), Some("workspace::NextTab"), "{platform:?}");
    }
}

#[gpui::test]
fn an_override_beats_the_platform_default_and_names_itself(cx: &mut TestAppContext) {
    let user = r#"[{ "bindings": { "cmd-shift-d": "workspace::SplitRight" } }]"#;

    let (matched, _) = resolve_on(cx, Platform::Macos, user, "cmd-shift-d", &["Workspace", "Pane"]);
    assert_eq!(matched.first().map(String::as_str), Some("workspace::SplitRight"));

    // And the interface can say where that came from — the "Source" column.
    cx.update(|cx| {
        let commands = Commands::from_app(cx);
        let keymaps = crate::Keymaps::apply(
            cx,
            &commands,
            &[(Layer::Default, DEFAULT), (Layer::Platform, MACOS), (Layer::User, user)],
        );
        let entry = keymaps.binding_for("workspace::SplitRight").expect("bound");
        assert_eq!(entry.keystrokes, "cmd-shift-d");
        assert_eq!(entry.layer, Layer::User, "an override reports itself as the user's");

        let untouched = keymaps.binding_for("workspace::NewTerminal").expect("bound");
        assert_eq!(untouched.keystrokes, "cmd-t");
        assert_eq!(untouched.layer, Layer::Platform, "{}", untouched.layer.name());
    });
}

#[test]
fn rebinding_writes_an_override_and_leaves_the_file_alone() {
    let user = r#"[
  {
    "bindings": {
      // Bigger reach than ctrl-k.
      "ctrl-k": "workspace::CommandPalette"
    }
  }
]"#;

    let rebound = edit::rebind(user, None, "ctrl-shift-k", "workspace::CommandPalette").expect("rebind");
    assert!(rebound.contains("\"ctrl-shift-k\": \"workspace::CommandPalette\""), "{rebound}");
    assert!(rebound.contains("// Bigger reach than ctrl-k."), "the comment survived:\n{rebound}");

    // Resetting deletes the override rather than writing the default back —
    // so tomorrow's better default still reaches this user.
    let reset = edit::reset(&rebound, None, "ctrl-shift-k").expect("reset");
    assert!(!reset.contains("ctrl-shift-k"), "{reset}");
    assert!(reset.contains("ctrl-k"), "the untouched binding stays: {reset}");

    // A section that does not exist yet is created, not merged into the wrong one.
    let in_terminal = edit::rebind(user, Some("Terminal"), "ctrl-shift-c", "workspace::CloseTab")
        .expect("rebind in context");
    assert!(in_terminal.contains("\"context\": \"Terminal\""), "{in_terminal}");
    assert!(in_terminal.contains("// Bigger reach than ctrl-k."), "{in_terminal}");
}

#[test]
fn unbinding_writes_null() {
    let user = "[]";
    let unbound = edit::unbind(user, None, "ctrl-shift-t").expect("unbind");
    assert!(unbound.contains("\"ctrl-shift-t\": null"), "{unbound}");
}
