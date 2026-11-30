//! The scenarios of `mobile-live`, one file each (pairing, the
//! terminal, managing sessions, selection on the phone and pictures), and
//! what several of them share: a fresh app paired with a daemon.

mod background;
mod manage;
mod pairing;
mod pictures;
mod select;
mod terminal;
mod voice;

use molf_proto::PairingClosedReason;

pub(super) use self::{
    background::background, manage::manage, pairing::hosts, pairing::sessions, pictures::pictures, select::select,
    terminal::terminal, voice::voice,
};
use super::{
    daemon::{self, Daemon},
    emulator::Emulator,
};

/// The name of the first host as the list of hosts shows it —
/// the machine's hostname, whatever this one is called.
fn desk_name(emulator: &Emulator) -> Result<String, String> {
    let name = molf_platform::system::hostname().to_string();
    emulator.wait_for_text(&name)?;
    Ok(name)
}

/// Pairs a fresh app with `daemon` and returns the desk's client. The
/// permissions a person would grant at the prompts are granted here
/// beforehand: a system dialog over the app is not a screen to read.
fn pair_fresh(emulator: &Emulator, daemon: &Daemon) -> Result<daemon::Desk, String> {
    let desk = daemon.connect()?;
    desk.subscribe()?;
    let link = desk.open_pairing()?.replace("127.0.0.1", "10.0.2.2");
    emulator.fresh_install()?;
    emulator.grant_permissions()?;
    emulator.open_link(&link)?;
    desk.wait_for_pairing(PairingClosedReason::Paired)?;
    // Should the system still ask, answer as a person would.
    emulator.wait_for_text_allowing("No sessions")?;
    Ok(desk)
}
