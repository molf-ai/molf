//! `MOLF_SNAPSHOTS=DIR` in a build with the `snapshots` feature: the window
//! drawn by the real renderer, offscreen, against a real daemon in scratch
//! directories, each scene written as a PNG. This is how the look is held
//! against the design without a screen to look at.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, UNIX_EPOCH},
};

use gpui::{AnyWindowHandle, VisualTestAppContext};
use molf_layout::Place;
use molf_platform::{Dirs, Platform};
use molf_proto::{AgentInfo, AgentState, Ask, SessionId, Update};
use molf_settings::{GuiSettings, Store};

use super::shell::{self, Shell};
use crate::{fonts, themes};

pub fn run(out: PathBuf) -> i32 {
    let scratch = std::env::temp_dir().join(format!("molf-snapshots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).expect("scratch directory");
    // `/var` is `/private/var`: the shells report the real path.
    let scratch = scratch.canonicalize().unwrap_or(scratch);
    let home = scratch.join("home");
    let mut dirs = Dirs::new(
        scratch.join("config"),
        scratch.join("state"),
        PathBuf::from(format!("/tmp/molf-snap-{}", std::process::id())),
    );
    dirs.home = Some(home.clone());
    for dir in [&out, &home.join("projects/molf/docs"), &home.join("nixos"), &dirs.config] {
        std::fs::create_dir_all(dir).expect("scratch directories");
    }
    std::fs::write(dirs.settings_file(), r#"{ "appearance": { "mode": "dark" }, "agent": { "notify": "never" } }"#)
        .expect("scratch settings");
    std::fs::write(
        dirs.daemon_file(),
        r#"{ "remote": { "enabled": true, "listen": ["127.0.0.1:0"] }, "voice": { "enabled": true } }"#,
    )
    .expect("scratch daemon settings");
    let mut cx = VisualTestAppContext::with_asset_source(
        gpui_platform::current_platform(false),
        Arc::new(crate::assets::Assets),
    );
    cx.update(|cx| {
        fonts::register(cx);
        gpui_component::init(cx);
        themes::init(cx);
        let settings = Store::<GuiSettings>::open(dirs.settings_file(), Platform::current());
        themes::apply(&settings.settings().appearance, cx.window_appearance(), cx);
        cx.set_global(super::connection::Connection::default());
        cx.set_global(Offscreen);
        let keymap = molf_keymap::Keymap::open(dirs.keymap_file(), Platform::current());
        Shell::start(dirs.clone(), settings, keymap, None, false, cx);
    });
    pump(&mut cx, Duration::from_secs(3));

    stage(&mut cx, &home);
    pump(&mut cx, Duration::from_secs(1));
    capture(&mut cx, &out, "01-window-dark");
    dispatch(&mut cx, Box::new(molf_keymap::actions::workspace::CommandPalette));
    capture(&mut cx, &out, "03-palette-commands");
    close_dialogs(&mut cx);
    dispatch(&mut cx, Box::new(molf_keymap::actions::workspace::SwitchSession));
    capture(&mut cx, &out, "04-palette-sessions");
    close_dialogs(&mut cx);
    dispatch(&mut cx, Box::new(molf_keymap::actions::daemon::PairPhone));
    capture(&mut cx, &out, "05-pair");
    close_dialogs(&mut cx);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, _| {
            // No microphone here: a recording nobody feeds stays open.
            shell.voice.open_with(|ended| Ok(molf_voice::Recorder::fed(molf_voice::SAMPLE_RATE, ended).0));
        })
    });
    dispatch(&mut cx, Box::new(molf_keymap::actions::voice::Dictate));
    pump(&mut cx, Duration::from_secs(2));
    capture(&mut cx, &out, "06-dictation");
    dispatch(&mut cx, Box::new(molf_keymap::actions::voice::Cancel));
    cx.update(super::settings::open);
    pump(&mut cx, Duration::from_secs(1));
    for pane in 0..10 {
        cx.update(|cx| super::settings::show_pane(pane, cx));
        pump(&mut cx, Duration::from_millis(400));
        capture_last(&mut cx, &out, &format!("10-settings-{pane:02}"));
    }
    cx.update(|cx| shell::later(cx, |shell, cx| shell.select_mode(molf_settings::gui::Mode::Light, cx)));
    pump(&mut cx, Duration::from_secs(1));
    capture(&mut cx, &out, "02-window-light");

    cx.update(|cx| shell::later(cx, |shell, cx| shell.quit_and_stop(cx)));
    pump(&mut cx, Duration::from_secs(1));
    let _ = std::fs::remove_dir_all(&scratch);
    0
}

/// Windows open away from every screen: the renderer draws them all the same.
pub struct Offscreen;

impl gpui::Global for Offscreen {}

/// The design's window: an agent that asks, one at work, one done, a build
/// beside the agent, one in another window's place and one hidden.
fn stage(cx: &mut VisualTestAppContext, home: &Path) {
    let molf = home.join("projects/molf");
    let script = |text: &str| vec!["-c".to_string(), format!("printf '{text}'; exec sleep 100000")];
    let transcript = "\\033[2mrunning 212 tests\\033[0m\\r\\ntest reconnect::backoff_caps ...... \\033[32mok\\033[0m\\r\\ntest pair::secret_is_single_use ... \\033[32mok\\033[0m\\r\\ntest pair::unknown_cert_refused ... \\033[31mFAILED\\033[0m\\r\\n\\r\\n\\033[32m●\\033[0m \\033[1mRead\\033[0m(molf-daemon/src/remote.rs)\\r\\n  ⎿  Read 412 lines\\r\\n\\r\\n Edit \\033[34mmolf-daemon/src/remote.rs\\033[0m?\\r\\n\\033[33m❯ 1. Yes\\033[0m\\r\\n  2. Yes, and don'\\''t ask again\\r\\n  3. No, tell me what to do instead\\r\\n";
    let build = "\\033[36m~/projects/molf\\033[0m \\033[32m❯\\033[0m cargo build --release\\r\\n   \\033[1;32mCompiling\\033[0m molf-layout v0.1.0\\r\\n   \\033[1;32mCompiling\\033[0m molf-daemon v0.1.0\\r\\n   \\033[1;32mCompiling\\033[0m molf v0.1.0\\r\\n    \\033[1;32mFinished\\033[0m `release` profile [optimized] in 41.07s\\r\\n\\033[36m~/projects/molf\\033[0m \\033[32m❯\\033[0m ";
    cx.update(|cx| {
        let shell = shell::shell(cx);
        shell.update(cx, |shell, cx| {
            let window = shell.model().active_window();
            let Some(group) = shell.model().window(window).map(|w| w.active_group()) else { return };
            shell.spawn_program(molf.clone(), "/bin/sh", script(transcript), Place::Window(window), cx);
            shell.spawn_program(home.join("nixos"), "/bin/sh", script(""), Place::Window(window), cx);
            shell.spawn_program(molf.clone(), "/bin/sh", script(""), Place::Window(window), cx);
            let right = Place::Edge { group, side: molf_layout::Side::Right };
            shell.spawn_program(molf.clone(), "/bin/sh", script(build), right, cx);
        });
    });
    pump(cx, Duration::from_secs(2));
    let ids: Vec<SessionId> = cx.update(|cx| shell::shell(cx).read(cx).sessions().iter().map(|info| info.id).collect());
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let names = ["~", "fix the tests", "nixos", "review voice plan", "build"];
            for (id, name) in ids.iter().zip(names) {
                shell.rename(*id, Some(name.to_string()), cx);
            }
            if let Some(first) = ids.get(1) {
                shell.set_pinned(*first, true, cx);
            }
        })
    });
    // The daemon's answers to the renames come first: its lists know no
    // agent here, and would take back what is set below.
    pump(cx, Duration::from_secs(2));
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
            let agents = [
                (1, AgentState::Waiting, Some(Ask::Edit("molf-daemon/src/remote.rs".into())), None),
                (2, AgentState::Working, None, None),
                (3, AgentState::Done, None, Some(now - 4 * 60)),
            ];
            for (index, state, ask, since) in agents {
                let Some(mut info) = ids.get(index).and_then(|id| shell.session(*id)).cloned() else { continue };
                info.agent = Some(AgentInfo { name: "claude".into(), state, what: None, seen: false, ask, since });
                shell.on_update(Update::SessionChanged { session: info }, cx);
            }
            if let Some(tab) = ids.get(1).and_then(|id| shell.model().tab_of(shell::layout_id(*id))) {
                let _ = shell.apply(cx, |ws| ws.select(tab));
            }
        })
    });
}

/// An action into the first window, as its key would send it.
fn dispatch(cx: &mut VisualTestAppContext, action: Box<dyn gpui::Action>) {
    let Some(window) = cx.update(|cx| cx.windows().first().copied()) else { return };
    let _ = cx.update_window(window, move |_, window, cx| window.dispatch_action(action, cx));
    pump(cx, Duration::from_millis(600));
}

fn close_dialogs(cx: &mut VisualTestAppContext) {
    use gpui_component::WindowExt as _;
    let Some(window) = cx.update(|cx| cx.windows().first().copied()) else { return };
    let _ = cx.update_window(window, |_, window, cx| window.close_all_dialogs(cx));
    pump(cx, Duration::from_millis(300));
}

fn pump(cx: &mut VisualTestAppContext, time: Duration) {
    let end = Instant::now() + time;
    while Instant::now() < end {
        cx.advance_clock(Duration::from_millis(16));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(16));
    }
}

/// The window opened last, alone: the Settings window.
fn capture_last(cx: &mut VisualTestAppContext, out: &Path, name: &str) {
    let Some(window) = cx.update(|cx| cx.windows().last().copied()) else { return };
    save(cx, window, &out.join(format!("{name}.png")), name);
}

fn save(cx: &mut VisualTestAppContext, window: AnyWindowHandle, path: &Path, name: &str) {
    match cx.capture_screenshot(window) {
        Ok(image) => {
            let file = std::fs::File::create(path).expect("snapshot file");
            let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), image.width(), image.height());
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let written = encoder.write_header().and_then(|mut writer| writer.write_image_data(image.as_raw()));
            match written {
                Ok(()) => eprintln!("{}", path.display()),
                Err(error) => eprintln!("{name}: {error}"),
            }
        }
        Err(error) => eprintln!("{name}: {error}"),
    }
}

fn capture(cx: &mut VisualTestAppContext, out: &Path, name: &str) {
    let windows: Vec<AnyWindowHandle> = cx.update(|cx| cx.windows());
    for (index, window) in windows.into_iter().enumerate() {
        save(cx, window, &out.join(format!("{name}-{index}.png")), name);
    }
}
