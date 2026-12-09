//! Which addresses a transport may connect to.
//!
//! The policy is applied to the address connected to: a host name is judged by what it resolves
//! to, never by its text.

use core::fmt;
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use hyper_util::client::legacy::connect::dns::Name;

/// The metadata address some clouds serve inside the shared range.
const SHARED_METADATA: Ipv4Addr = Ipv4Addr::new(100, 100, 100, 200);

/// The metadata address some clouds serve inside the unique local range.
const LOCAL_METADATA: Ipv6Addr = Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254);

/// What an address reaches.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Reach {
    Public,
    /// This machine.
    Loopback,
    /// A private network.
    Private,
    /// Link-local, metadata, multicast, broadcast or reserved.
    Never,
}

/// The addresses a transport may connect to.
///
/// Link-local and metadata addresses, multicast, broadcast and reserved ranges are always
/// refused. Loopback and private ranges are allowed unless denied. An IPv6 address carrying an
/// IPv4 one is judged as that IPv4 address.
///
/// ```
/// use keri_http_client::AddressPolicy;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let policy = AddressPolicy::new().deny_private();
/// assert!(policy.admits("203.0.113.7".parse()?));
/// assert!(policy.admits("127.0.0.1".parse()?));
/// assert!(!policy.admits("10.0.0.1".parse()?));
/// assert!(!policy.admits("169.254.169.254".parse()?));
/// assert!(!policy.admits("::ffff:169.254.169.254".parse()?));
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AddressPolicy {
    loopback: bool,
    private: bool,
}

impl Default for AddressPolicy {
    fn default() -> Self {
        Self::new()
    }
}

impl AddressPolicy {
    /// Allows loopback and private ranges.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            loopback: true,
            private: true,
        }
    }

    /// Refuses this machine: loopback and the unspecified address.
    #[must_use]
    pub const fn deny_loopback(mut self) -> Self {
        self.loopback = false;
        self
    }

    /// Refuses private networks: the private and shared IPv4 ranges and unique local IPv6.
    #[must_use]
    pub const fn deny_private(mut self) -> Self {
        self.private = false;
        self
    }

    /// Returns whether a connection to `address` is allowed.
    #[must_use]
    pub fn admits(self, address: IpAddr) -> bool {
        let reach = match address {
            IpAddr::V4(address) => reach_v4(address),
            IpAddr::V6(address) => reach_v6(address),
        };
        match reach {
            Reach::Public => true,
            Reach::Loopback => self.loopback,
            Reach::Private => self.private,
            Reach::Never => false,
        }
    }

    /// Returns whether `host` is allowed, when it is an address written out. A name is, until
    /// it is resolved.
    pub(crate) fn admits_literal(self, host: &str) -> bool {
        let address = host.trim_start_matches('[').trim_end_matches(']');
        address.parse().map_or(true, |address| self.admits(address))
    }
}

fn reach_v4(address: Ipv4Addr) -> Reach {
    let [first, second, _, _] = address.octets();
    if address.is_link_local() || address.is_multicast() || first >= 240 || address == SHARED_METADATA {
        Reach::Never
    } else if address.is_loopback() || first == 0 {
        Reach::Loopback
    } else if address.is_private() || (first == 100 && (64..128).contains(&second)) {
        Reach::Private
    } else {
        Reach::Public
    }
}

fn reach_v6(address: Ipv6Addr) -> Reach {
    if let Some(carried) = carried(address) {
        return reach_v4(carried);
    }
    let [first, ..] = address.segments();
    if address.is_multicast() || first & 0xffc0 == 0xfe80 || address == LOCAL_METADATA {
        Reach::Never
    } else if address.is_loopback() || address.is_unspecified() {
        Reach::Loopback
    } else if first & 0xfe00 == 0xfc00 {
        Reach::Private
    } else {
        Reach::Public
    }
}

/// The IPv4 address an IPv6 one carries: mapped, compatible, NAT64 or 6to4.
fn carried(address: Ipv6Addr) -> Option<Ipv4Addr> {
    let v4 = |high: u16, low: u16| {
        let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
        Ipv4Addr::new(a, b, c, d)
    };
    match address.segments() {
        [0, 0, 0, 0, 0, 0, 0, 0 | 1] => None,
        [0, 0, 0, 0, 0, 0 | 0xffff, high, low] | [0x0064, 0xff9b, 0, 0, 0, 0, high, low] | [0x2002, high, low, ..] => {
            Some(v4(high, low))
        }
        _ => None,
    }
}

/// The addresses of a host, once looked up.
pub type LookupFuture = Pin<Box<dyn Future<Output = io::Result<Vec<IpAddr>>> + Send>>;

/// Looks up the addresses of a host name.
pub trait Resolver: fmt::Debug + Send + Sync + 'static {
    /// Returns the addresses of `host`.
    fn lookup(&self, host: &str) -> LookupFuture;
}

/// The system's resolver.
#[derive(Clone, Copy, Debug)]
pub(crate) struct System;

impl Resolver for System {
    fn lookup(&self, host: &str) -> LookupFuture {
        let host = host.to_owned();
        Box::pin(async move {
            let found = tokio::net::lookup_host((host, 0)).await?;
            Ok(found.map(|address| address.ip()).collect())
        })
    }
}

/// A host whose every address the policy refuses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Denied;

impl fmt::Display for Denied {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the host has no address this transport may connect to")
    }
}

impl std::error::Error for Denied {}

type Failure = Box<dyn std::error::Error + Send + Sync>;

/// A resolver that hands the connector only the addresses the policy allows.
#[derive(Clone, Debug)]
pub(crate) struct Guarded {
    pub(crate) resolver: Arc<dyn Resolver>,
    pub(crate) policy: AddressPolicy,
}

impl tower_service::Service<Name> for Guarded {
    type Response = std::vec::IntoIter<SocketAddr>;
    type Error = Failure;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Failure>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Failure>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, name: Name) -> Self::Future {
        let (lookup, policy) = (self.resolver.lookup(name.as_str()), self.policy);
        Box::pin(async move {
            let found = lookup.await?;
            if found.is_empty() {
                return Err(io::Error::new(io::ErrorKind::NotFound, "the host has no address").into());
            }
            let allowed: Vec<SocketAddr> = found
                .into_iter()
                .filter(|address| policy.admits(*address))
                .map(|address| SocketAddr::new(address, 0))
                .collect();
            if allowed.is_empty() {
                return Err(Denied.into());
            }
            Ok(allowed.into_iter())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;

    fn reach(address: &str) -> Result<Reach, Box<dyn Error>> {
        Ok(match address.parse()? {
            IpAddr::V4(address) => reach_v4(address),
            IpAddr::V6(address) => reach_v6(address),
        })
    }

    #[test]
    fn each_range_is_told_apart() -> Result<(), Box<dyn Error>> {
        for (address, expected) in [
            ("203.0.113.7", Reach::Public),
            ("100.63.255.255", Reach::Public),
            ("100.128.0.0", Reach::Public),
            ("172.32.0.1", Reach::Public),
            ("2001:db8::1", Reach::Public),
            ("127.0.0.1", Reach::Loopback),
            ("127.255.255.254", Reach::Loopback),
            ("0.0.0.0", Reach::Loopback),
            ("0.1.2.3", Reach::Loopback),
            ("::1", Reach::Loopback),
            ("::", Reach::Loopback),
            ("10.1.2.3", Reach::Private),
            ("172.16.0.1", Reach::Private),
            ("172.31.255.255", Reach::Private),
            ("192.168.1.1", Reach::Private),
            ("100.64.0.1", Reach::Private),
            ("fc00::1", Reach::Private),
            ("fd12:3456::1", Reach::Private),
            ("169.254.169.254", Reach::Never),
            ("169.254.0.1", Reach::Never),
            ("100.100.100.200", Reach::Never),
            ("224.0.0.1", Reach::Never),
            ("240.0.0.1", Reach::Never),
            ("255.255.255.255", Reach::Never),
            ("fe80::1", Reach::Never),
            ("febf::1", Reach::Never),
            ("ff02::1", Reach::Never),
            ("fd00:ec2::254", Reach::Never),
        ] {
            assert_eq!(reach(address)?, expected, "{address}");
        }
        Ok(())
    }

    #[test]
    fn an_address_carrying_another_is_judged_as_it() -> Result<(), Box<dyn Error>> {
        for (address, expected) in [
            ("::ffff:169.254.169.254", Reach::Never),
            ("::ffff:a9fe:a9fe", Reach::Never),
            ("::ffff:127.0.0.1", Reach::Loopback),
            ("::ffff:10.0.0.1", Reach::Private),
            ("::ffff:203.0.113.7", Reach::Public),
            ("::169.254.169.254", Reach::Never),
            ("::127.0.0.1", Reach::Loopback),
            ("64:ff9b::169.254.169.254", Reach::Never),
            ("64:ff9b::10.0.0.1", Reach::Private),
            ("2002:a9fe:a9fe::1", Reach::Never),
            ("2002:7f00:0001::1", Reach::Loopback),
            ("2002:cb00:7107::1", Reach::Public),
        ] {
            assert_eq!(reach(address)?, expected, "{address}");
        }
        Ok(())
    }

    #[test]
    fn a_policy_allows_what_was_not_denied() -> Result<(), Box<dyn Error>> {
        let (public, loopback, private, never): (IpAddr, IpAddr, IpAddr, IpAddr) = (
            "203.0.113.7".parse()?,
            "127.0.0.1".parse()?,
            "10.0.0.1".parse()?,
            "169.254.169.254".parse()?,
        );
        for (policy, expected) in [
            (AddressPolicy::default(), [true, true, true, false]),
            (AddressPolicy::new().deny_loopback(), [true, false, true, false]),
            (AddressPolicy::new().deny_private(), [true, true, false, false]),
            (
                AddressPolicy::new().deny_private().deny_loopback(),
                [true, false, false, false],
            ),
        ] {
            let admitted = [public, loopback, private, never].map(|address| policy.admits(address));
            assert_eq!(admitted, expected, "{policy:?}");
        }
        Ok(())
    }

    #[test]
    fn a_name_is_not_judged_by_its_text() {
        let policy = AddressPolicy::new().deny_loopback();
        assert!(policy.admits_literal("witness.example"));
        assert!(policy.admits_literal("169.254.169.254.example"));
        assert!(policy.admits_literal("localhost"));
        assert!(!policy.admits_literal("127.0.0.1"));
        assert!(!policy.admits_literal("[::1]"));
        assert!(!policy.admits_literal("[::ffff:169.254.169.254]"));
        assert!(policy.admits_literal("[2001:db8::1]"));
    }
}
