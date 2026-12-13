//! The machine's network interfaces and name, from the C library (`getifaddrs`,
//! `gethostname`): what mDNS answers with and where it listens.
#![allow(unsafe_code)]

use std::ffi::CStr;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// An address of an interface that is up, not loopback, and takes multicast.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Iface {
    pub name: String,
    pub index: u32,
    pub addr: IpAddr,
    pub mask: IpAddr,
}

impl Iface {
    /// `ip` is on this interface's link: in its subnet, or an IPv6 link-local address
    /// that came in on it (`scope`: the interface it came from).
    pub fn has(&self, ip: IpAddr, scope: u32) -> bool {
        match (self.addr, self.mask, ip) {
            (IpAddr::V4(a), IpAddr::V4(m), IpAddr::V4(x)) => {
                u32::from(a) & u32::from(m) == u32::from(x) & u32::from(m)
            }
            (IpAddr::V6(a), IpAddr::V6(m), IpAddr::V6(x)) => {
                if link_local(x) {
                    return scope == self.index;
                }
                let (a, m, x) = (u128::from(a), u128::from(m), u128::from(x));
                a & m == x & m
            }
            _ => false,
        }
    }
}

pub fn link_local(a: Ipv6Addr) -> bool {
    a.segments()[0] & 0xffc0 == 0xfe80
}

fn ip(sa: *const libc::sockaddr) -> Option<IpAddr> {
    if sa.is_null() {
        return None;
    }
    // SAFETY: getifaddrs gives sockaddr of the size its family says
    unsafe {
        match i32::from((*sa).sa_family) {
            libc::AF_INET => {
                let s = &*sa.cast::<libc::sockaddr_in>();
                Some(IpAddr::V4(Ipv4Addr::from(u32::from_be(s.sin_addr.s_addr))))
            }
            libc::AF_INET6 => {
                let s = &*sa.cast::<libc::sockaddr_in6>();
                Some(IpAddr::V6(Ipv6Addr::from(s.sin6_addr.s6_addr)))
            }
            _ => None,
        }
    }
}

/// The addresses of the interfaces up, not loopback, with multicast.
pub fn interfaces() -> Vec<Iface> {
    let mut out = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: a list the C library allocates, walked read-only and freed once
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return out;
        }
        let mut p = list;
        while !p.is_null() {
            let i = &*p;
            p = i.ifa_next;
            let flags = i.ifa_flags as i32;
            if flags & libc::IFF_UP == 0
                || flags & libc::IFF_LOOPBACK != 0
                || flags & libc::IFF_MULTICAST == 0
            {
                continue;
            }
            let (Some(addr), Some(mask)) = (ip(i.ifa_addr), ip(i.ifa_netmask)) else {
                continue;
            };
            let name = CStr::from_ptr(i.ifa_name).to_string_lossy().into_owned();
            let index = libc::if_nametoindex(i.ifa_name);
            out.push(Iface {
                name,
                index,
                addr,
                mask,
            });
        }
        libc::freeifaddrs(list);
    }
    out
}

/// The machine's name, its first label (`gentooplayer` of `gentooplayer.lan`).
pub fn hostname() -> String {
    let mut b = [0u8; 256];
    // SAFETY: a buffer of its length; the name is NUL-terminated within it
    let ok = unsafe { libc::gethostname(b.as_mut_ptr().cast(), b.len()) } == 0;
    if !ok {
        return String::new();
    }
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    let name = String::from_utf8_lossy(&b[..end]);
    name.split('.').next().unwrap_or("").to_string()
}

/// The index of the interface named `name` (an IPv6 zone: `fe80::1%wlan0`).
pub fn index_of(name: &str) -> Option<u32> {
    let c = std::ffi::CString::new(name).ok()?;
    // SAFETY: a NUL-terminated name; the call only reads it
    let n = unsafe { libc::if_nametoindex(c.as_ptr()) };
    (n != 0).then_some(n)
}
