//! Which IP addresses are nobody else's business.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// The IPv4 address inside an IPv6 one: mapped, compatible, SIIT, or translated by NAT64.
fn embedded(a: Ipv6Addr) -> Option<Ipv4Addr> {
    let [s0, s1, s2, s3, s4, s5, hi, lo] = a.segments();
    let v4 = Ipv4Addr::from((u32::from(hi) << 16) | u32::from(lo));
    match [s0, s1, s2, s3, s4, s5] {
        [0, 0, 0, 0, 0, 0 | 0xffff] | [0, 0, 0, 0, 0xffff, 0] | [0x64, 0xff9b, 0, 0, 0, 0] => Some(v4),
        _ => None,
    }
}

/// AWS EC2 IPv6 instance metadata service (IMDS).
const AWS_IMDS_V6: Ipv6Addr = Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254);

/// Link-local and cloud metadata addresses (169.254.0.0/16, 100.100.100.200, fe80::/10,
/// fd00:ec2::254), refused whatever the network policy, as Firecrawl Local's guard does.
pub fn never_reachable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_link_local() || a == Ipv4Addr::new(100, 100, 100, 200),
        IpAddr::V6(a) => match embedded(a) {
            Some(v4) => never_reachable(v4.into()),
            None => a.is_unicast_link_local() || a == AWS_IMDS_V6,
        },
    }
}

/// Whether an address is not one of the public internet's.
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let [x, y, z, _] = a.octets();
            a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_documentation()
                || x == 0
                || x >= 224
                || (x == 100 && (64..128).contains(&y))
                || (x == 192 && y == 0 && z == 0)
                || (x == 198 && (y == 18 || y == 19))
        }
        IpAddr::V6(a) => {
            let [s0, s1, s2, ..] = a.segments();
            if a.is_loopback() || a.is_unspecified() || a.segments()[..6] == [0x64, 0xff9b, 0, 0, 0, 0] || (s0 == 0x64 && s1 == 0xff9b && s2 == 1) {
                return true;
            }
            match embedded(a) {
                Some(v4) => is_private(v4.into()),
                // 6to4 has the IPv4 address after its prefix.
                None if s0 == 0x2002 => is_private(Ipv4Addr::from((u32::from(s1) << 16) | u32::from(s2)).into()),
                None => a.is_unique_local() || a.is_multicast() || (s0 & 0xff80) == 0xfe80 || (s0 == 0x2001 && s1 == 0xdb8) || s0 == 0x100,
            }
        }
    }
}

/// Addresses that some networks answer for public names: 198.18.0.0/15 by proxies that hand out one
/// for every name, 64:ff9b::/96 where IPv6 is translated to IPv4.
pub fn stands_for_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.octets()[0] == 198 && matches!(a.octets()[1], 18 | 19),
        IpAddr::V6(a) => a.segments()[..6] == [0x64, 0xff9b, 0, 0, 0, 0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_local_and_metadata_addresses_are_never_reachable() {
        for a in [
            "169.254.169.254",
            "100.100.100.200",
            "::ffff:169.254.169.254",
            "::ffff:0:169.254.169.254",
            "64:ff9b::a9fe:a9fe",
            "::169.254.1.1",
            "fe80::1",
            "febf::1",
            "fd00:ec2::254",
        ] {
            assert!(never_reachable(a.parse().unwrap()) && is_private(a.parse().unwrap()), "{a}");
        }
        for a in ["127.0.0.1", "93.184.215.14", "10.0.0.1", "2606:4700::1111"] {
            assert!(!never_reachable(a.parse().unwrap()), "{a}");
        }
    }

    #[test]
    fn private_addresses_in_all_their_forms() {
        for a in [
            "127.0.0.1",
            "10.0.0.8",
            "192.168.1.1",
            "172.16.0.1",
            "172.31.9.9",
            "100.64.0.1",
            "0.0.0.0",
            "198.18.0.7",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fd00::1",
            "fec0::1",
            "::ffff:10.0.0.1",
            "::10.0.0.1",
            "2002:0a00:0001::",
            "ff02::1",
            "64:ff9b::5db8:d70e",
            "64:ff9b:1::1",
            "::ffff:0:10.0.0.1",
        ] {
            assert!(is_private(a.parse().unwrap()), "{a}");
        }
        for a in ["8.8.8.8", "93.184.215.14", "172.32.0.1", "100.128.0.1", "198.20.0.1", "2606:4700::1111", "::ffff:8.8.8.8", "2002:0808:0808::"] {
            assert!(!is_private(a.parse().unwrap()), "{a}");
        }
        assert!(stands_for_public("198.18.0.7".parse().unwrap()) && stands_for_public("64:ff9b::5db8:d70e".parse().unwrap()));
        assert!(!stands_for_public("10.0.0.1".parse().unwrap()));
    }
}
