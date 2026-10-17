//! The machine's network interfaces and their addresses, by the name a
//! person sees: `wlan0`, `en0`, on Windows the adapter's friendly name —
//! "Ethernet", "Wi-Fi", "Tailscale", as Settings shows it.

use std::net::IpAddr;

/// Every interface with its addresses, loopback and link-local included: the
/// caller chooses. `getifaddrs` on Unix; on Windows `GetAdaptersAddresses`,
/// adapters that are up.
#[cfg(unix)]
pub fn interfaces() -> Vec<(String, Vec<IpAddr>)> {
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: the list is ours until `freeifaddrs`.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return Vec::new();
    }
    let mut out: Vec<(String, Vec<IpAddr>)> = Vec::new();
    let mut entry = list;
    // SAFETY: a linked list the call made, read before it is freed.
    unsafe {
        while !entry.is_null() {
            let e = &*entry;
            let name = std::ffi::CStr::from_ptr(e.ifa_name).to_string_lossy().into_owned();
            let ip = match e.ifa_addr.as_ref().map(|a| i32::from(a.sa_family)) {
                Some(libc::AF_INET) => {
                    let v4 = &*(e.ifa_addr as *const libc::sockaddr_in);
                    Some(IpAddr::V4(std::net::Ipv4Addr::from(u32::from_be(v4.sin_addr.s_addr))))
                }
                Some(libc::AF_INET6) => {
                    let v6 = &*(e.ifa_addr as *const libc::sockaddr_in6);
                    Some(IpAddr::V6(std::net::Ipv6Addr::from(v6.sin6_addr.s6_addr)))
                }
                _ => None,
            };
            if let Some(ip) = ip {
                match out.iter_mut().find(|(known, _)| *known == name) {
                    Some((_, ips)) => ips.push(ip),
                    None => out.push((name, vec![ip])),
                }
            }
            entry = e.ifa_next;
        }
        libc::freeifaddrs(list);
    }
    out
}

/// Every adapter that is up, with its unicast addresses.
#[cfg(windows)]
pub fn interfaces() -> Vec<(String, Vec<IpAddr>)> {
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

#[cfg(test)]
mod tests {
    /// The loopback is there on every machine, with its address.
    #[test]
    fn the_loopback_is_listed() {
        let all = super::interfaces();
        assert!(all.iter().any(|(_, ips)| ips.iter().any(|ip| ip.is_loopback())), "{all:?}");
    }
}
