#![no_main]

//! Fuzzes the address policy: no panic, an IPv6 address carrying an IPv4 one judged as it, and
//! a stricter policy never allowing more.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use keri_http_client::AddressPolicy;
use libfuzzer_sys::fuzz_target;

fn policies() -> [AddressPolicy; 4] {
    let open = AddressPolicy::new();
    [
        open,
        open.deny_loopback(),
        open.deny_private(),
        open.deny_loopback().deny_private(),
    ]
}

fn check(address: IpAddr) {
    let [open, .., strict] = policies();
    assert!(open.admits(address) || !strict.admits(address));
    for policy in policies() {
        assert!(open.admits(address) || !policy.admits(address));
        assert!(policy.admits(address) || !strict.admits(address));
        if let IpAddr::V4(inner) = address {
            let [a, b, c, d] = inner.octets();
            let (high, low) = (u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d]));
            for carrier in [
                Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, high, low),
                Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, high, low),
                Ipv6Addr::new(0x2002, high, low, 0, 0, 0, 0, 1),
            ] {
                assert_eq!(policy.admits(IpAddr::V6(carrier)), policy.admits(address));
            }
        }
    }
}

fuzz_target!(|data: &[u8]| {
    if let Ok(address) = core::str::from_utf8(data).unwrap_or_default().parse() {
        check(address);
    }
    if let Some(bytes) = data.first_chunk::<4>() {
        check(IpAddr::V4(Ipv4Addr::from(*bytes)));
    }
    if let Some(bytes) = data.first_chunk::<16>() {
        check(IpAddr::V6(Ipv6Addr::from(*bytes)));
    }
});
