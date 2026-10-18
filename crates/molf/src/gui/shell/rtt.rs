//! The round trip to each host reached over the network (D289): a call that
//! carries nothing — `ConnectionStats` — every few seconds, timed from the
//! request to its answer. It travels behind whatever else is on the link,
//! screens included, so it is what a keystroke waits for before its echo
//! can come back: the number a person at 200 ms from their machine wants to
//! see, not the network's ping. No change to the protocol (D286).

use std::time::{Duration, Instant};

use gpui_kit::Context;
use molf_proto::Call;

use super::Shell;
use crate::gui::table::HostId;

/// How often each host is asked.
const EVERY: Duration = Duration::from_secs(2);
/// An answer this late is given up on, and the host asked again.
const GIVE_UP: Duration = Duration::from_secs(20);
/// The session list's times are minutes: it is told to redraw this often.
const MINUTE_TICKS: u32 = 15;

/// One host's round trip.
#[derive(Default)]
pub(in crate::gui) struct Rtt {
    /// The last one measured.
    last: Option<Duration>,
    /// The call out now: its number and when it left.
    out: Option<(u64, Instant)>,
    next: u64,
}

impl Shell {
    /// From the start of the window process, for as long as it runs. Not in
    /// the tests' shell: their clock does not move by itself.
    pub(super) fn start_pings(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut ticks = 0u32;
            loop {
                cx.background_executor().timer(EVERY).await;
                ticks += 1;
                let minute = ticks.is_multiple_of(MINUTE_TICKS);
                if this.update(cx, |shell, cx| shell.ping_hosts(minute, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub(in crate::gui) fn ping_hosts(&mut self, minute: bool, cx: &mut Context<Self>) {
        let far: Vec<HostId> = self
            .links
            .iter()
            .filter(|(host, link)| !link.reach.is_local() && self.connected_to(**host))
            .map(|(host, _)| *host)
            .collect();
        self.rtt.retain(|host, _| far.contains(host));
        let mut late = false;
        for host in far {
            let rtt = self.rtt.entry(host).or_default();
            if let Some((_, sent)) = rtt.out {
                let waiting = sent.elapsed();
                // Still out: the wait is the round trip so far, said once it
                // is longer than the last one measured.
                late |= rtt.last.is_some_and(|last| waiting > last);
                if waiting < GIVE_UP {
                    continue;
                }
            }
            let (seq, sent) = (rtt.next, Instant::now());
            rtt.next += 1;
            rtt.out = Some((seq, sent));
            self.request(host, Call::ConnectionStats, move |shell, _, cx| {
                let Some(rtt) = shell.rtt.get_mut(&host) else { return };
                if rtt.out.is_some_and(|(out, _)| out == seq) {
                    rtt.last = Some(sent.elapsed());
                    rtt.out = None;
                    cx.notify();
                }
            });
        }
        if late || minute {
            cx.notify();
        }
    }

    /// The round trip to `host` as it stands: the last one measured, or the
    /// wait for the one out now when that is already longer. `None` for this
    /// machine and before the first answer.
    pub fn rtt(&self, host: HostId) -> Option<Duration> {
        let rtt = self.rtt.get(&host)?;
        let waiting = rtt.out.map(|(_, sent)| sent.elapsed());
        match (rtt.last, waiting) {
            (Some(last), Some(waiting)) => Some(last.max(waiting)),
            (last, _) => last,
        }
    }
}
