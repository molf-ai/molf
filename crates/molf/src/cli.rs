//! `molf --status` and `molf --stop` (TR8): the daemon from a terminal, where
//! there is no tray. Both connect as watchers — neither starts a daemon, and
//! neither keeps one that was about to leave. `molf --pair` and
//! `molf --devices` (MB4) are the pairing dialog and the device list for a
//! machine without a window; `--pair` starts the daemon like the window
//! does, since without one there would be nothing to pair with.

use std::{
    sync::{
        atomic::AtomicBool,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

use molf_client::{Client, Event};
use molf_platform::Dirs;
use molf_proto::{Call, CallResult, Encoding, PairingClosedReason, RefusedReason, Update};

use crate::t;

/// How long an answer may take. The daemon answers these at once; a daemon
/// that does not is itself the news.
const ANSWER: Duration = Duration::from_secs(5);
/// How long a leaving process waits for its close frame to be written.
const GOODBYE: Duration = Duration::from_millis(500);

/// How long `--stop` waits for the daemon to be gone: its own wait for the
/// shells (DM4) plus the time to write what it holds.
const GONE: Duration = Duration::from_secs(10);

/// 0 — running, 1 — not running, 2 — running and not answering.
pub fn status(dirs: &Dirs) -> i32 {
    let Some((client, _)) = connect(dirs) else {
        println!("{}", t!("cli-daemon-not-running"));
        return 1;
    };
    let answer = client.call_blocking(Call::ListSessions, ANSWER);
    // Said goodbye before `exit` cuts the thread off (PR1): a reset in the
    // daemon's log for every `--status` would make the log cry wolf.
    client.close(GOODBYE);
    match answer {
        CallResult::Sessions { sessions } => {
            println!("{}", t!("cli-daemon-running", count = sessions.len()));
            0
        }
        other => {
            // What came instead is for `MOLF_LOG`, not for the person (rule 3
            // of AGENTS.md: no fragments in a catalogue slot).
            tracing::debug!(?other, "the daemon answered ListSessions with something else");
            eprintln!("{}", t!("cli-daemon-no-answer"));
            2
        }
    }
}

/// A daemon that is not there is success with nothing to do (DM22 in the
/// archive): the person wanted it gone, and it is.
pub fn stop(dirs: &Dirs) -> i32 {
    let Some((client, closed)) = connect(dirs) else {
        println!("{}", t!("cli-daemon-not-running"));
        return 0;
    };
    client.send(Call::Shutdown);
    // Returns once the daemon is really gone, so that `molf --stop && molf`
    // starts a new one rather than finding the old one on its way out.
    if closed.recv_timeout(GONE).is_ok() {
        println!("{}", t!("cli-daemon-stopped"));
        0
    } else {
        eprintln!("{}", t!("cli-daemon-not-stopped"));
        2
    }
}

/// The pairing code in the terminal (MB4): starts the daemon when none
/// answers, shows the QR and the link, and waits until the window closes —
/// paired, failed, or expired. 0 — paired; 1 — not paired; 2 — no daemon.
pub fn pair(dirs: &Dirs) -> i32 {
    let name = format!("molf-cli/{}", env!("CARGO_PKG_VERSION"));
    let never = AtomicBool::new(false);
    let connected = molf_client::connect_or_start(
        &dirs.socket(),
        Encoding::MessagePack,
        &name,
        || crate::gui::link::spawn_daemon(dirs),
        &never,
    );
    let (framed, hello) = match connected {
        Ok(connected) => connected,
        Err(error) => {
            eprintln!("{}", t!("cli-daemon-not-started", error = error.to_string()));
            return 2;
        }
    };
    let (events, updates) = channel::<Option<(u64, PairingClosedReason)>>();
    let client = Client::start(
        framed,
        hello,
        Box::new(move |event| match event {
            Event::Update(update) => {
                if let Update::PairingClosed { id, reason } = *update {
                    let _ = events.send(Some((id, reason)));
                }
            }
            Event::Closed { .. } => {
                let _ = events.send(None);
            }
        }),
    );
    let Ok(client) = client else {
        eprintln!("{}", t!("cli-daemon-no-answer"));
        return 2;
    };
    match client.call_blocking(Call::OpenPairing, ANSWER) {
        CallResult::PairingOpened { id, link, addrs, fingerprint, name, expires_in_secs } => {
            println!("{}", t!("cli-pair-scan"));
            println!();
            match qrcode::QrCode::new(link.as_bytes()) {
                Ok(code) => {
                    use qrcode::render::unicode::Dense1x2;
                    let picture =
                        code.render::<Dense1x2>().dark_color(Dense1x2::Light).light_color(Dense1x2::Dark).build();
                    println!("{picture}");
                }
                Err(error) => tracing::warn!("the pairing link does not fit a QR code: {error}"),
            }
            println!();
            println!("{link}");
            println!();
            println!(
                "{}",
                t!("cli-pair-this-computer", name = name, fingerprint = short(&fingerprint), addrs = addrs.join(", "))
            );
            println!("{}", t!("cli-pair-waiting", minutes = expires_in_secs.div_ceil(60)));
            wait_for_pairing(&updates, id, Duration::from_secs(expires_in_secs) + ANSWER)
        }
        CallResult::Error(error) => {
            let text = match error.reason() {
                Some(RefusedReason::RemoteDisabled) => {
                    t!("cli-pair-remote-disabled", path = dirs.daemon_file().display().to_string())
                }
                Some(RefusedReason::NoAddress) => t!("cli-pair-no-address"),
                _ => t!("cli-pair-error", error = error.to_string()),
            };
            eprintln!("{text}");
            1
        }
        other => {
            tracing::debug!(?other, "the daemon answered OpenPairing with something else");
            eprintln!("{}", t!("cli-daemon-no-answer"));
            2
        }
    }
}

fn wait_for_pairing(updates: &Receiver<Option<(u64, PairingClosedReason)>>, id: u64, wait: Duration) -> i32 {
    let deadline = Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match updates.recv_timeout(left) {
            // A code this process did not open: nothing of ours closed.
            Ok(Some((other, _))) if other != id => continue,
            Ok(Some((_, PairingClosedReason::Paired))) => {
                println!("{}", t!("cli-pair-paired"));
                return 0;
            }
            Ok(Some((_, PairingClosedReason::Failed))) => {
                eprintln!("{}", t!("cli-pair-failed"));
                return 1;
            }
            Ok(Some((_, PairingClosedReason::Expired))) | Err(_) => {
                eprintln!("{}", t!("cli-pair-expired"));
                return 1;
            }
            Ok(None) => {
                eprintln!("{}", t!("cli-daemon-gone"));
                return 2;
            }
        }
    }
}

/// The paired phones, or with `revoke` one of them forgotten. Lists by
/// the first eight digits of the fingerprint; `--revoke` takes the whole
/// one or a prefix that names exactly one device.
pub fn devices(dirs: &Dirs, revoke: Option<&str>) -> i32 {
    let Some((client, _)) = connect(dirs) else {
        println!("{}", t!("cli-daemon-not-running"));
        return 1;
    };
    let devices = match client.call_blocking(Call::ListDevices, ANSWER) {
        CallResult::Devices { devices } => devices,
        other => {
            tracing::debug!(?other, "the daemon answered ListDevices with something else");
            eprintln!("{}", t!("cli-daemon-no-answer"));
            return 2;
        }
    };
    let Some(prefix) = revoke else {
        if devices.is_empty() {
            println!("{}", t!("cli-devices-none"));
        }
        for device in &devices {
            println!("{}", t!("cli-device-line", name = device.name.clone(), fingerprint = short(&device.fingerprint)));
            let seen = match device.last_seen {
                Some(at) => t!("cli-device-seen", at = civil(at)),
                None => t!("cli-device-never-seen"),
            };
            println!("{}", t!("cli-device-dates", paired = civil(device.paired_at), seen = seen));
        }
        return 0;
    };
    let prefix = prefix.trim().to_ascii_lowercase();
    let matching: Vec<_> = devices.iter().filter(|d| d.fingerprint.starts_with(&prefix)).collect();
    let [device] = matching.as_slice() else {
        eprintln!("{}", t!("cli-device-not-found", fingerprint = prefix));
        return 1;
    };
    match client.call_blocking(Call::RevokeDevice { fingerprint: device.fingerprint.clone() }, ANSWER) {
        CallResult::Ok => {
            println!(
                "{}",
                t!("cli-device-revoked", name = device.name.clone(), fingerprint = short(&device.fingerprint))
            );
            0
        }
        other => {
            tracing::debug!(?other, "RevokeDevice was not carried out");
            eprintln!("{}", t!("cli-device-not-found", fingerprint = prefix));
            1
        }
    }
}

fn short(fingerprint: &str) -> String {
    fingerprint.chars().take(8).collect()
}

/// `YYYY-MM-DD HH:MM` in UTC from seconds since the epoch: what the device
/// list shows of a date, without a calendar crate for two lines of output.
pub(crate) fn civil(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rest = secs % 86_400;
    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rest / 3600, (rest % 3600) / 60)
}

fn connect(dirs: &Dirs) -> Option<(std::sync::Arc<Client>, std::sync::mpsc::Receiver<()>)> {
    let name = format!("molf-cli/{}", env!("CARGO_PKG_VERSION"));
    let (framed, hello) = molf_client::connect_watcher(&dirs.socket(), Encoding::MessagePack, &name).ok()?;
    let (closed, gone) = channel();
    let client = Client::start(
        framed,
        hello,
        Box::new(move |event| {
            if let Event::Closed { .. } = event {
                let _ = closed.send(());
            }
        }),
    )
    .ok()?;
    Some((client, gone))
}

#[cfg(test)]
mod tests {
    #[test]
    fn civil_dates_are_what_a_calendar_says() {
        assert_eq!(super::civil(0), "1970-01-01 00:00");
        assert_eq!(super::civil(1_790_380_800), "2026-09-26 00:00");
        assert_eq!(super::civil(951_782_400 + 3660), "2000-02-29 01:01");
    }
}
