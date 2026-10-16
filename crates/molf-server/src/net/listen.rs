//! Where the daemon listens for phones (MB5, D126): `net.listen` names
//! interfaces or addresses, never everything; the addresses of a named
//! interface are read from the kernel and followed as they come and go.

use std::{
    io,
    net::{IpAddr, SocketAddr, TcpListener},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use molf_platform::wake::{self, Ready, Waker};

use crate::hub::Hub;

/// One entry of `net.listen`, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListenSpec {
    Interface { name: String, port: u16 },
    Address(SocketAddr),
}

impl ListenSpec {
    /// `<interface>:<port>`, `<ip>:<port>` or `[<ipv6>]:<port>`. A wildcard
    /// is refused here: it is not an address of anything (D126).
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if let Ok(addr) = text.parse::<SocketAddr>() {
            if addr.ip().is_unspecified() {
                return Err("a wildcard address is not an interface; name one".into());
            }
            return Ok(ListenSpec::Address(addr));
        }
        let Some((name, port)) = text.rsplit_once(':') else {
            return Err("expected <interface>:<port> or <ip>:<port>".into());
        };
        // A space is allowed: Windows names its interfaces "Ethernet 2",
        // "Loopback Pseudo-Interface 1".
        if name.is_empty() || name == "*" || name.contains('/') {
            return Err("expected <interface>:<port> or <ip>:<port>".into());
        }
        let port: u16 = port.parse().map_err(|_| format!("{port:?} is not a port"))?;
        Ok(ListenSpec::Interface { name: name.to_string(), port })
    }

    /// The socket addresses this entry means right now.
    pub fn resolve(&self, addresses: &dyn AddressSource) -> Vec<SocketAddr> {
        match self {
            ListenSpec::Address(addr) => vec![*addr],
            ListenSpec::Interface { name, port } => addresses
                .addresses(name)
                .into_iter()
                // A link-local IPv6 address needs a scope to be reached and
                // is not one a phone can be given.
                .filter(|ip| !matches!(ip, IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80))
                .map(|ip| SocketAddr::new(ip, *port))
                .collect(),
        }
    }
}

/// The kernel's addresses by interface name, behind a trait so a test can
/// make an interface appear and disappear.
pub trait AddressSource: Send + Sync {
    fn addresses(&self, interface: &str) -> Vec<IpAddr>;

    /// Every interface with an address, loopback left out: what the
    /// settings window offers to listen on (C13). Link-local IPv6 is left
    /// out as in `resolve`.
    fn interfaces(&self) -> Vec<(String, Vec<IpAddr>)> {
        Vec::new()
    }
}

/// `getifaddrs`, the real thing.
pub struct SystemAddresses;

/// What the kernel calls the loopback interface: `lo` on Linux, `lo0` on
/// the BSDs and macOS, its friendly name on Windows. Tests listen on it;
/// nothing else names it.
pub const LOOPBACK: &str = if cfg!(target_os = "macos") {
    "lo0"
} else if cfg!(windows) {
    "Loopback Pseudo-Interface 1"
} else {
    "lo"
};

/// `GetAdaptersAddresses` on Windows, by each adapter's friendly name —
/// "Ethernet", "Wi-Fi", "Tailscale": the name a person sees in Settings.
#[cfg(windows)]
impl AddressSource for SystemAddresses {
    fn addresses(&self, interface: &str) -> Vec<IpAddr> {
        adapters().into_iter().find(|(name, _)| name == interface).map(|(_, ips)| ips).unwrap_or_default()
    }

    fn interfaces(&self) -> Vec<(String, Vec<IpAddr>)> {
        adapters()
            .into_iter()
            .map(|(name, ips)| {
                let ips = ips
                    .into_iter()
                    .filter(|ip| {
                        !ip.is_loopback() && !matches!(ip, IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80)
                    })
                    .collect::<Vec<_>>();
                (name, ips)
            })
            .filter(|(_, ips)| !ips.is_empty())
            .collect()
    }
}

/// Every adapter that is up, with its unicast addresses.
#[cfg(windows)]
fn adapters() -> Vec<(String, Vec<IpAddr>)> {
    use windows_sys::Win32::{
        Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS},
        NetworkManagement::{
            IpHelper::{GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH},
            Ndis::IfOperStatusUp,
        },
        Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6},
    };
    let mut size = 16 * 1024u32;
    let mut buffer: Vec<u64> = Vec::new();
    for _ in 0..4 {
        buffer = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: a buffer of `size` bytes, 8-aligned as the structures want.
        let rc = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC),
                GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST,
                std::ptr::null(),
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if rc == ERROR_SUCCESS {
            break;
        }
        if rc != ERROR_BUFFER_OVERFLOW {
            return Vec::new();
        }
    }
    let mut out = Vec::new();
    let mut adapter = buffer.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    // SAFETY: a linked list the call wrote into `buffer`, which outlives it.
    unsafe {
        while !adapter.is_null() {
            let a = &*adapter;
            if a.OperStatus == IfOperStatusUp {
                let len = (0..).take_while(|&i| *a.FriendlyName.add(i) != 0).count();
                let name = String::from_utf16_lossy(std::slice::from_raw_parts(a.FriendlyName, len));
                let mut ips = Vec::new();
                let mut unicast = a.FirstUnicastAddress;
                while !unicast.is_null() {
                    let sockaddr = (*unicast).Address.lpSockaddr;
                    if !sockaddr.is_null() {
                        match (*sockaddr).sa_family {
                            family if family == AF_INET => {
                                let v4 = &*(sockaddr as *const SOCKADDR_IN);
                                ips.push(IpAddr::V4(std::net::Ipv4Addr::from(u32::from_be(v4.sin_addr.S_un.S_addr))));
                            }
                            family if family == AF_INET6 => {
                                let v6 = &*(sockaddr as *const SOCKADDR_IN6);
                                ips.push(IpAddr::V6(std::net::Ipv6Addr::from(v6.sin6_addr.u.Byte)));
                            }
                            _ => {}
                        }
                    }
                    unicast = (*unicast).Next;
                }
                out.push((name, ips));
            }
            adapter = a.Next;
        }
    }
    out
}

#[cfg(unix)]
impl AddressSource for SystemAddresses {
    fn addresses(&self, interface: &str) -> Vec<IpAddr> {
        let Ok(addrs) = nix::ifaddrs::getifaddrs() else { return Vec::new() };
        let mut out = Vec::new();
        for addr in addrs {
            if addr.interface_name != interface {
                continue;
            }
            let Some(address) = addr.address else { continue };
            if let Some(v4) = address.as_sockaddr_in() {
                out.push(IpAddr::V4(v4.ip()));
            } else if let Some(v6) = address.as_sockaddr_in6() {
                out.push(IpAddr::V6(v6.ip()));
            }
        }
        out
    }

    fn interfaces(&self) -> Vec<(String, Vec<IpAddr>)> {
        let Ok(addrs) = nix::ifaddrs::getifaddrs() else { return Vec::new() };
        let mut out: Vec<(String, Vec<IpAddr>)> = Vec::new();
        for addr in addrs {
            let Some(address) = addr.address else { continue };
            let ip = if let Some(v4) = address.as_sockaddr_in() {
                IpAddr::V4(v4.ip())
            } else if let Some(v6) = address.as_sockaddr_in6() {
                IpAddr::V6(v6.ip())
            } else {
                continue;
            };
            if ip.is_loopback() || matches!(ip, IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80) {
                continue;
            }
            match out.iter_mut().find(|(name, _)| *name == addr.interface_name) {
                Some((_, ips)) => ips.push(ip),
                None => out.push((addr.interface_name.clone(), vec![ip])),
            }
        }
        out
    }
}

/// How long `accept` waits after failing before the next try.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// One bound address and the thread that accepts on it. Closed by
/// `close`, which is what a vanished address or `enabled: false` does.
pub struct Listener {
    pub local: SocketAddr,
    closing: Arc<AtomicBool>,
    waker: Arc<Waker>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Listener {
    pub fn bind(addr: SocketAddr, hub: Weak<Hub>) -> io::Result<Self> {
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        let local = listener.local_addr()?;
        let (waker, mut reader) = wake::pair()?;
        let waker = Arc::new(waker);
        let closing = Arc::new(AtomicBool::new(false));
        let (closing_flag, wake) = (closing.clone(), waker.clone());
        let thread = std::thread::Builder::new().name(format!("listen {local}")).spawn(move || {
            loop {
                if closing_flag.load(Ordering::Acquire) {
                    return;
                }
                loop {
                    match listener.accept() {
                        Ok((stream, peer)) => {
                            // BSD hands the listener's O_NONBLOCK down to
                            // the accepted socket, Linux does not: left as
                            // it came, the TLS handshake on macOS met
                            // WouldBlock and every phone saw an EOF.
                            if let Err(error) = stream.set_nonblocking(false) {
                                tracing::warn!(%peer, "accepted socket not made blocking: {error}");
                                continue;
                            }
                            let Some(hub) = hub.upgrade() else { return };
                            super::accept::accept(stream, peer, hub);
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                        Err(error) => {
                            tracing::warn!(%local, "accept failed: {error}");
                            std::thread::sleep(ACCEPT_BACKOFF);
                            break;
                        }
                    }
                }
                match reader.wait(molf_platform::socket::raw(&listener), &wake, None) {
                    Ok(Ready::Socket | Ready::Woken | Ready::Timeout) => {}
                    Err(error) => {
                        tracing::warn!(%local, "listener wait failed: {error}");
                        return;
                    }
                }
            }
        })?;
        tracing::info!(%local, "listening for phones");
        Ok(Self { local, closing, waker, thread: Some(thread) })
    }

    pub fn close(mut self) {
        self.closing.store(true, Ordering::Release);
        self.waker.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        tracing::info!(local = %self.local, "closed the listener");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_name_an_interface_or_one_address_and_never_everything() {
        assert_eq!(
            ListenSpec::parse("tailscale0:7337"),
            Ok(ListenSpec::Interface { name: "tailscale0".into(), port: 7337 })
        );
        assert_eq!(ListenSpec::parse("192.168.1.5:7337"), Ok(ListenSpec::Address("192.168.1.5:7337".parse().unwrap())));
        assert_eq!(ListenSpec::parse("[fd7a::1]:7337"), Ok(ListenSpec::Address("[fd7a::1]:7337".parse().unwrap())));
        for wildcard in ["0.0.0.0:7337", "[::]:7337", "*:7337"] {
            assert!(ListenSpec::parse(wildcard).is_err(), "{wildcard} was accepted");
        }
        assert_eq!(
            ListenSpec::parse("Ethernet 2:7337"),
            Ok(ListenSpec::Interface { name: "Ethernet 2".into(), port: 7337 }),
            "Windows' names have spaces"
        );
        assert!(ListenSpec::parse("wlan0").is_err());
        assert!(ListenSpec::parse("wlan0:port").is_err());
    }

    #[test]
    fn an_interface_resolves_to_its_addresses_without_link_local_v6() {
        struct Fake;
        impl AddressSource for Fake {
            fn addresses(&self, interface: &str) -> Vec<IpAddr> {
                assert_eq!(interface, "wlan0");
                vec!["192.168.1.5".parse().unwrap(), "fe80::1".parse().unwrap(), "fd7a::1".parse().unwrap()]
            }
        }
        let spec = ListenSpec::parse("wlan0:7337").unwrap();
        let addrs = spec.resolve(&Fake);
        assert_eq!(addrs, vec!["192.168.1.5:7337".parse().unwrap(), "[fd7a::1]:7337".parse().unwrap()]);
    }

    #[test]
    fn the_loopback_interface_is_where_the_system_source_is_tried() {
        let addrs = SystemAddresses.addresses(LOOPBACK);
        assert!(addrs.contains(&IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)), "{addrs:?}");
    }
}

