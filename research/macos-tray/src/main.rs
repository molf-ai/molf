//! The spike behind TR7: a status item in a process started the way the
//! daemon starts the tray — from a child that did `fork` and `setsid`.
//!
//! Three roles, one binary:
//! - `--tray SECS`: make an `NSStatusItem`, turn the event loop by hand for
//!   SECS seconds, and print what AppKit gave: whether the item's button has
//!   a window (it is on the bar), whether it is visible, the window number.
//! - `--daemonish SECS`: what the daemon does (lifecycle.rs): fork, the
//!   parent leaves, the child `setsid`s, sends its stdio to a log and starts
//!   `--tray SECS` as the daemon would start `molf --tray`, then waits for it.
//! - `--direct SECS`: `--tray` without the fork, for comparison.
//! - `--run SECS`: the same item under `NSApplication.run` — AppKit's own
//!   loop instead of the hand-turned one — left by `exit` from a thread.
//!
//! Run each from the Aqua session (`launchctl bootstrap gui/UID` of a plist)
//! and from a plain ssh shell (the Background session); `log.md` has what
//! came out.

use std::{
    io::Write,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let secs: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(5);
    match args.get(1).map(String::as_str) {
        Some("--tray") => tray(secs),
        Some("--direct") => tray(secs),
        Some("--run") => run(secs),
        Some("--daemonish") => daemonish(secs),
        _ => {
            eprintln!("usage: macos-tray-spike --tray|--direct|--daemonish [SECS]");
            std::process::exit(2);
        }
    }
}

fn say(what: &str) {
    let mut out = std::io::stderr();
    let _ = writeln!(out, "[{}] {what}", std::process::id());
}

/// lifecycle.rs's `daemonise`, then `start_tray` from main.rs.
fn daemonish(secs: u64) {
    let log = std::env::var("SPIKE_LOG").unwrap_or_else(|_| "/tmp/macos-tray-spike.log".into());
    match unsafe { libc::fork() } {
        -1 => panic!("fork: {}", std::io::Error::last_os_error()),
        0 => {}
        _ => std::process::exit(0),
    }
    if unsafe { libc::setsid() } == -1 {
        panic!("setsid: {}", std::io::Error::last_os_error());
    }
    use std::os::fd::AsRawFd;
    let file = std::fs::OpenOptions::new().create(true).append(true).open(&log).expect("log file");
    let null = std::fs::File::open("/dev/null").expect("/dev/null");
    unsafe {
        libc::dup2(null.as_raw_fd(), 0);
        libc::dup2(file.as_raw_fd(), 1);
        libc::dup2(file.as_raw_fd(), 2);
    }
    say(&format!("daemonish: session leader, sid={} pgid={}", unsafe { libc::getsid(0) }, unsafe { libc::getpgrp() }));
    let exe = std::env::current_exe().expect("current exe");
    let mut child = Command::new(exe)
        .arg("--tray")
        .arg(secs.to_string())
        .stdin(Stdio::null())
        .spawn()
        .expect("spawn --tray");
    say(&format!("daemonish: started --tray as {}", child.id()));
    let status = child.wait().expect("wait");
    say(&format!("daemonish: --tray ended with {status}"));
}

#[cfg(target_os = "macos")]
fn tray(secs: u64) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSEventMask, NSImage, NSMenu, NSMenuItem, NSStatusBar,
        NSVariableStatusItemLength,
    };
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSString};

    say(&format!(
        "tray: sid={} pgid={} ppid={} audit-session via launchctl: see log",
        unsafe { libc::getsid(0) },
        unsafe { libc::getpgrp() },
        unsafe { libc::getppid() }
    ));
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    let policy_ok = app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    say(&format!("tray: NSApplication shared, accessory policy set = {policy_ok}"));

    let bar = NSStatusBar::systemStatusBar();
    let item = bar.statusItemWithLength(NSVariableStatusItemLength);
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("pawprint.fill"), None);
    let button = item.button(mtm).expect("a status item has a button");
    if let Some(image) = &image {
        image.setTemplate(true);
        button.setImage(Some(image));
    }
    let menu = NSMenu::new(mtm);
    let line = NSMenuItem::new(mtm);
    line.setTitle(&NSString::from_str("molf spike"));
    line.setEnabled(false);
    menu.addItem(&line);
    item.setMenu(Some(&menu));
    say(&format!("tray: item made, image={} visible={}", image.is_some(), item.isVisible()));
    app.finishLaunching();

    let started = Instant::now();
    let mut turns = 0u64;
    let mut reported = false;
    while started.elapsed() < Duration::from_secs(secs) {
        let until = NSDate::dateWithTimeIntervalSinceNow(0.1);
        let event = unsafe {
            app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&until), NSDefaultRunLoopMode, true)
        };
        if let Some(event) = event {
            app.sendEvent(&event);
        }
        app.updateWindows();
        turns += 1;
        if !reported && started.elapsed() > Duration::from_millis(500) {
            reported = true;
            let window = button.window();
            say(&format!(
                "tray: after {turns} turns: button.window={} number={:?} visible={} on-active-space={:?}",
                window.is_some(),
                window.as_ref().map(|w| w.windowNumber()),
                item.isVisible(),
                window.as_ref().map(|w| w.isOnActiveSpace()),
            ));
        }
    }
    say(&format!("tray: leaving after {turns} turns; item visible={}", item.isVisible()));
    bar.removeStatusItem(&item);
}

#[cfg(target_os = "macos")]
fn run(secs: u64) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSImage, NSStatusBar, NSVariableStatusItemLength};
    use objc2_foundation::NSString;

    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let bar = NSStatusBar::systemStatusBar();
    let item = bar.statusItemWithLength(NSVariableStatusItemLength);
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("pawprint.fill"), None);
    let button = item.button(mtm).expect("a status item has a button");
    if let Some(image) = &image {
        image.setTemplate(true);
        button.setImage(Some(image));
    }
    say(&format!("run: item made, visible={}; NSApplication.run for {secs} s", item.isVisible()));
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(secs));
        say("run: leaving");
        std::process::exit(0);
    });
    app.run();
}

#[cfg(not(target_os = "macos"))]
fn tray(_secs: u64) {
    say("tray: not macOS");
}

#[cfg(not(target_os = "macos"))]
fn run(_secs: u64) {
    say("run: not macOS");
}
