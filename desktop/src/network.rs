//! A network left behind (the laptop on another Wi-Fi, woken elsewhere):
//! WebKit lets go of its connections to valet. Otherwise it goes on sending
//! everything on the one it had (HTTP/2: one connection for all), from an
//! address this machine no longer has. Nothing answers, every page waits, and
//! valet's pages show as they were kept offline, until the system gives that
//! connection up, a quarter of an hour later.

use std::collections::HashSet;
use std::net::IpAddr;
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::fd::OwnedFd;

use webkit2gtk::NetworkProxyMode;
use webkit2gtk::WebContextExt;
use webkit2gtk::WebViewExt;
use webkit2gtk::WebsiteDataManagerExt;

/// This machine's addresses, to see which went (`gone`).
pub struct Addresses(HashSet<IpAddr>);

impl Addresses {
    pub fn now() -> Addresses {
        Addresses(addresses())
    }

    /// Whether one of the addresses known went since; knows the new ones.
    pub fn gone(&mut self) -> bool {
        let now = addresses();
        let gone: Vec<&IpAddr> = self.0.difference(&now).collect();
        let any = !gone.is_empty();
        if any {
            eprintln!("valet: {gone:?} gone, connections dropped");
        }
        self.0 = now;
        any
    }
}

/// Calls `changed` (from another thread) whenever an address comes or goes.
pub fn watch(changed: impl Fn() + Send + 'static) {
    let Some(socket) = address_events() else {
        eprintln!("valet: addresses not watched: {}", std::io::Error::last_os_error());
        return;
    };
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            // SAFETY: reads into `buf`, of its length.
            let n = unsafe { libc::recv(socket.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
            if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                // ENOBUFS (too many at once) still means a change.
                if std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOBUFS) {
                    return;
                }
            }
            changed();
        }
    });
}

/// WebKit closes its connections when its proxy settings change: there and back.
pub fn drop_connections(webview: &webkit2gtk::WebView) {
    let Some(data) = webview.context().and_then(|c| c.website_data_manager()) else { return };
    data.set_network_proxy_settings(NetworkProxyMode::NoProxy, None);
    data.set_network_proxy_settings(NetworkProxyMode::Default, None);
}

/// A socket the kernel tells of every address added or removed.
fn address_events() -> Option<OwnedFd> {
    // SAFETY: a new socket, owned at once; `sa` is a sockaddr_nl of its size.
    unsafe {
        let fd = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_ROUTE);
        if fd < 0 {
            return None;
        }
        let socket = OwnedFd::from_raw_fd(fd);
        let mut sa: libc::sockaddr_nl = std::mem::zeroed();
        sa.nl_family = libc::AF_NETLINK as u16;
        sa.nl_groups = (libc::RTMGRP_IPV4_IFADDR | libc::RTMGRP_IPV6_IFADDR) as u32;
        let len = std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t;
        (libc::bind(fd, (&sa as *const libc::sockaddr_nl).cast(), len) == 0).then_some(socket)
    }
}

/// The addresses this machine has, but loopback's.
fn addresses() -> HashSet<IpAddr> {
    let mut found = HashSet::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list`, read below and freed once.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return found;
        }
        let mut at = list;
        while let Some(a) = at.as_ref() {
            if let Some(ip) = a.ifa_addr.as_ref().and_then(|s| ip_of(s))
                && !ip.is_loopback()
            {
                found.insert(ip);
            }
            at = a.ifa_next;
        }
        libc::freeifaddrs(list);
    }
    found
}

/// SAFETY: `s` is a sockaddr as getifaddrs gives it, as long as its family says.
unsafe fn ip_of(s: &libc::sockaddr) -> Option<IpAddr> {
    match s.sa_family as i32 {
        libc::AF_INET => {
            let v4 = unsafe { &*(s as *const libc::sockaddr).cast::<libc::sockaddr_in>() };
            Some(IpAddr::from(u32::from_be(v4.sin_addr.s_addr).to_be_bytes()))
        }
        libc::AF_INET6 => {
            let v6 = unsafe { &*(s as *const libc::sockaddr).cast::<libc::sockaddr_in6>() };
            Some(IpAddr::from(v6.sin6_addr.s6_addr))
        }
        _ => None,
    }
}
