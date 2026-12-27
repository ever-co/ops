// SPDX-License-Identifier: Apache-2.0
//! The SSRF guard of outbound webhooks (api-spec §10 "Outbound webhooks": https only; the resolved addresses
//! checked against private, loopback, link-local, CGNAT / Tailscale ranges **at every attempt**; 5 s timeout; no
//! redirects). A URL is checked when the endpoint is registered and again before each delivery, against every
//! address its host resolves to; the request then goes to an address that passed (pinned), so a DNS answer that
//! changes between the check and the connection (rebinding) cannot reach an internal address.
//!
//! A self-hosted instance that delivers into its own network names those hosts in `EVER_OPS_WEBHOOKS_ALLOW_HOSTS`
//! (exact host names, empty by default — the hosted service never sets it).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use url::{Host, Url};

/// The longest URL an endpoint may have.
pub const MAX_URL_LEN: usize = 2000;

/// Why a URL is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GuardError {
    /// Not an absolute URL.
    #[error("not a valid absolute URL")]
    Malformed,
    /// Longer than [`MAX_URL_LEN`].
    #[error("longer than 2 000 characters")]
    TooLong,
    /// Not `https`.
    #[error("only https URLs receive webhooks")]
    NotHttps,
    /// A user name or password in the URL.
    #[error("a webhook URL carries no user name or password")]
    Credentials,
    /// The host is, or resolves to, an address that is not public.
    #[error("the host is not public ({0})")]
    NotPublic(String),
    /// The host does not resolve.
    #[error("the host does not resolve ({0})")]
    Unresolved(String),
}

/// A checked URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The URL.
    pub url: Url,
    /// Its host (a name, or an address literal without brackets).
    pub host: String,
    /// Its port (443 unless given).
    pub port: u16,
    /// The host is an address literal: no resolution.
    pub literal: Option<IpAddr>,
    /// The host is on the operator's allow-list (`EVER_OPS_WEBHOOKS_ALLOW_HOSTS`): no address check.
    pub allowed: bool,
}

/// Host names that never leave the network they are asked in.
const LOCAL_SUFFIXES: [&str; 5] = [".localhost", ".local", ".internal", ".home.arpa", ".lan"];

/// Whether `ip` is a public unicast address (not private, loopback, link-local, CGNAT / Tailscale, documentation,
/// benchmarking, multicast, reserved, or an IPv6 form that embeds such an IPv4 address).
#[must_use]
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn in_v4(ip: Ipv4Addr, net: [u8; 4], bits: u32) -> bool {
    let mask = if bits == 0 {
        0
    } else {
        u32::MAX << (32 - bits)
    };
    (u32::from(ip) & mask) == (u32::from(Ipv4Addr::from(net)) & mask)
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    const BLOCKED: [([u8; 4], u32); 15] = [
        ([0, 0, 0, 0], 8),       // "this network"
        ([10, 0, 0, 0], 8),      // private
        ([100, 64, 0, 0], 10),   // CGNAT (Tailscale)
        ([127, 0, 0, 0], 8),     // loopback
        ([169, 254, 0, 0], 16),  // link-local (cloud metadata)
        ([172, 16, 0, 0], 12),   // private
        ([192, 0, 0, 0], 24),    // IETF protocol assignments
        ([192, 0, 2, 0], 24),    // TEST-NET-1
        ([192, 88, 99, 0], 24),  // 6to4 relay anycast
        ([192, 168, 0, 0], 16),  // private
        ([198, 18, 0, 0], 15),   // benchmarking
        ([198, 51, 100, 0], 24), // TEST-NET-2
        ([203, 0, 113, 0], 24),  // TEST-NET-3
        ([224, 0, 0, 0], 4),     // multicast
        ([240, 0, 0, 0], 4),     // reserved, broadcast
    ];
    !BLOCKED.iter().any(|(net, bits)| in_v4(ip, *net, *bits))
}

#[allow(
    clippy::match_same_arms,
    reason = "one arm per address block, each with its own note"
)]
fn is_public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4); // ::ffff:a.b.c.d
    }
    let embedded = |hi: u16, lo: u16| Ipv4Addr::from((u32::from(hi) << 16) | u32::from(lo));
    match s {
        [0, 0, 0, 0, 0, 0, _, _] => false, // ::, ::1, and the deprecated IPv4-compatible ::a.b.c.d
        [0x64, 0xff9b, 0, 0, 0, 0, hi, lo] => is_public_v4(embedded(hi, lo)), // NAT64
        [0x64, 0xff9b, 1, ..] => false,    // local-use NAT64
        [0, 0, 0, 0, 0xffff, 0, ..] => false, // IPv4-translated ::ffff:0:a.b.c.d
        [0x100, 0, 0, 0, ..] => false,     // discard
        [0x3fff, b, ..] if b < 0x1000 => false, // documentation (3fff::/20)
        [0x2001, 0x0db8, ..] => false,     // documentation
        [0x2001, b, ..] if b < 0x200 => false, // IETF protocol assignments (Teredo, ORCHID, …)
        [0x2002, hi, lo, ..] => is_public_v4(embedded(hi, lo)), // 6to4
        [a, ..] if (a & 0xfe00) == 0xfc00 => false, // unique local (Tailscale fd7a:115c:a1e0::/48)
        [a, ..] if (a & 0xffc0) == 0xfe80 || (a & 0xffc0) == 0xfec0 => false, // link-local, site-local
        [a, ..] if (a & 0xff00) == 0xff00 => false,                           // multicast
        _ => true,
    }
}

/// Checks a URL without resolving it: absolute `https`, no credentials, at most [`MAX_URL_LEN`], and a host that is
/// a public address literal or a name that is not local (`localhost`, `*.local`, `*.internal` …) — unless the host is
/// on `allow_hosts`.
///
/// # Errors
/// [`GuardError`].
pub fn check_url(raw: &str, allow_hosts: &[String]) -> Result<Target, GuardError> {
    if raw.len() > MAX_URL_LEN {
        return Err(GuardError::TooLong);
    }
    let url = Url::parse(raw.trim()).map_err(|_| GuardError::Malformed)?;
    if url.scheme() != "https" {
        return Err(GuardError::NotHttps);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(GuardError::Credentials);
    }
    let port = url.port_or_known_default().unwrap_or(443);
    let mut url = url;
    let (host, literal) = match url.host() {
        None => return Err(GuardError::Malformed),
        Some(Host::Ipv4(v4)) => (v4.to_string(), Some(IpAddr::V4(v4))),
        Some(Host::Ipv6(v6)) => (v6.to_string(), Some(IpAddr::V6(v6))),
        Some(Host::Domain(d)) => (d.trim_end_matches('.').to_ascii_lowercase(), None),
    };
    if literal.is_none() {
        if host.is_empty() {
            return Err(GuardError::Malformed);
        }
        // the request goes to the name that was checked (no trailing dot, lower case)
        url.set_host(Some(&host))
            .map_err(|_| GuardError::Malformed)?;
    }
    let allowed = allow_hosts.iter().any(|h| h.eq_ignore_ascii_case(&host));
    if !allowed {
        if let Some(ip) = literal {
            if !is_public(ip) {
                return Err(GuardError::NotPublic(ip.to_string()));
            }
        } else if host == "localhost"
            || !host.contains('.')
            || LOCAL_SUFFIXES.iter().any(|s| host.ends_with(s))
        {
            return Err(GuardError::NotPublic(host));
        }
    }
    Ok(Target {
        url,
        host,
        port,
        literal,
        allowed,
    })
}

/// The addresses a delivery may connect to: every address the host resolved to must be public (one internal
/// answer refuses the whole set), unless the host is allowed.
///
/// # Errors
/// [`GuardError::NotPublic`], or [`GuardError::Unresolved`] for an empty answer.
pub fn check_addrs(target: &Target, addrs: &[SocketAddr]) -> Result<Vec<SocketAddr>, GuardError> {
    if addrs.is_empty() {
        return Err(GuardError::Unresolved(target.host.clone()));
    }
    // the address itself is never echoed: an error message must not map the internal network
    if !target.allowed && addrs.iter().any(|a| !is_public(a.ip())) {
        return Err(GuardError::NotPublic(format!(
            "{} resolves to an internal address",
            target.host
        )));
    }
    Ok(addrs.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap_or_else(|_| unreachable!("{s}"))
    }

    #[test]
    fn public_and_internal_addresses() {
        for public in [
            "93.184.216.34",
            "1.1.1.1",
            "8.8.8.8",
            "2606:4700:4700::1111",
            "2a00:1450:4001::200e",
            "::ffff:93.184.216.34",
            "64:ff9b::5db8:d822",
        ] {
            assert!(is_public(ip(public)), "{public} is public");
        }
        for internal in [
            "0.0.0.0",
            "10.1.2.3",
            "100.64.0.1",
            "100.100.100.100",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "192.0.2.1",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::127.0.0.1",
            "64:ff9b::a00:1",
            "2002:a00:1::1",
            "2001:db8::1",
            "2001::1",
            "fc00::1",
            "fd7a:115c:a1e0::1",
            "fe80::1",
            "ff02::1",
            "::ffff:0:a00:1",
            "3fff::1",
        ] {
            assert!(!is_public(ip(internal)), "{internal} is internal");
        }
    }

    #[test]
    fn urls() {
        let none: Vec<String> = Vec::new();
        assert!(check_url("https://hooks.example.com/ever-ops", &none).is_ok());
        let t =
            check_url("https://hooks.example.com:8443/x", &none).unwrap_or_else(|_| unreachable!());
        assert_eq!(
            (t.host.as_str(), t.port, t.literal),
            ("hooks.example.com", 8443, None)
        );
        // a trailing dot, upper case or a percent-encoded dot: the request goes to the name that was checked
        for raw in [
            "https://Hooks.Example.COM./x",
            "https://hooks.example.com%2e/x",
        ] {
            let t = check_url(raw, &none).unwrap_or_else(|_| unreachable!("{raw}"));
            assert_eq!(t.host, "hooks.example.com", "{raw}");
            assert_eq!(t.url.host_str(), Some("hooks.example.com"), "{raw}");
        }
        assert!(matches!(
            check_url("https://localhost./x", &none),
            Err(GuardError::NotPublic(_))
        ));
        assert!(check_url("https://93.184.216.34/x", &none).is_ok());
        for (bad, why) in [
            ("http://hooks.example.com/x", GuardError::NotHttps),
            ("ftp://hooks.example.com/x", GuardError::NotHttps),
            (
                "https://user:pw@hooks.example.com/x",
                GuardError::Credentials,
            ),
            ("not a url", GuardError::Malformed),
        ] {
            assert_eq!(check_url(bad, &none).err(), Some(why), "{bad}");
        }
        for bad in [
            "https://127.0.0.1/x",
            "https://0x7f.1/x",
            "https://2130706433/x",
            "https://[::1]/x",
            "https://[::ffff:169.254.169.254]/x",
            "https://169.254.169.254/latest/meta-data",
            "https://10.0.0.5/x",
            "https://localhost/x",
            "https://api.localhost/x",
            "https://metadata.google.internal/x",
            "https://printer.local/x",
            "https://intranet/x",
        ] {
            assert!(
                matches!(check_url(bad, &none), Err(GuardError::NotPublic(_))),
                "{bad} refused"
            );
        }
        assert_eq!(
            check_url(&format!("https://e.com/{}", "a".repeat(2000)), &none).err(),
            Some(GuardError::TooLong)
        );
        // the operator's allow-list (self-host only)
        let allow = vec!["hook-sink".to_owned()];
        assert!(check_url("https://hook-sink:8443/x", &allow).is_ok_and(|t| t.allowed));
        assert!(check_url("https://other-sink/x", &allow).is_err());
    }

    #[test]
    fn resolved_addresses() {
        let none: Vec<String> = Vec::new();
        let t = check_url("https://hooks.example.com/x", &none).unwrap_or_else(|_| unreachable!());
        let public: SocketAddr = "93.184.216.34:443"
            .parse()
            .unwrap_or_else(|_| unreachable!());
        let private: SocketAddr = "10.0.0.5:443".parse().unwrap_or_else(|_| unreachable!());
        assert_eq!(check_addrs(&t, &[public]), Ok(vec![public]));
        assert!(matches!(
            check_addrs(&t, &[public, private]),
            Err(GuardError::NotPublic(_))
        ));
        assert!(matches!(
            check_addrs(&t, &[]),
            Err(GuardError::Unresolved(_))
        ));
        let allow = vec!["hooks.example.com".to_owned()];
        let t = check_url("https://hooks.example.com/x", &allow).unwrap_or_else(|_| unreachable!());
        assert_eq!(check_addrs(&t, &[private]), Ok(vec![private]));
    }
}
