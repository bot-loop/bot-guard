//! CIDR 해석과 겹침 판정. 주소 해석은 표준 라이브러리에 맡긴다.

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};

/// 호스트 비트가 0인 대역 하나. `Display`는 표준 표기다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    net: Net,
    len: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Net {
    V4(u32),
    V6(u128),
}

impl Cidr {
    /// `<주소>/<길이>`만 받는다. IPv6는 여러 표기를 받고 zone은 받지 않는다.
    pub fn parse(s: &str) -> Option<Cidr> {
        let (addr, len) = s.split_once('/')?;
        if !len.bytes().all(|b| b.is_ascii_digit()) || (len.len() > 1 && len.starts_with('0')) {
            return None;
        }
        let len: u32 = len.parse().ok()?;
        let (net, host_bits_zero) = if let Ok(v4) = addr.parse::<Ipv4Addr>() {
            let bits = v4.to_bits();
            (Net::V4(bits), len <= 32 && head4(bits, len) == bits)
        } else {
            let bits = addr.parse::<Ipv6Addr>().ok()?.to_bits();
            (Net::V6(bits), len <= 128 && head6(bits, len) == bits)
        };
        host_bits_zero.then_some(Cidr { net, len })
    }

    /// IPv4와 IPv6는 겹치지 않는 것으로 본다. IPv4가 든 IPv6 대역은 `reserved`가 막는다.
    pub fn overlaps(&self, other: &Cidr) -> bool {
        let len = self.len.min(other.len);
        match (self.net, other.net) {
            (Net::V4(a), Net::V4(b)) => head4(a, len) == head4(b, len),
            (Net::V6(a), Net::V6(b)) => head6(a, len) == head6(b, len),
            _ => false,
        }
    }

    /// 접두 길이.
    #[allow(clippy::len_without_is_empty)] // 원소 수가 아니라 비트 수라 빈 상태가 없다
    pub fn len(&self) -> u32 {
        self.len
    }

    pub fn is_v4(&self) -> bool {
        matches!(self.net, Net::V4(_))
    }
}

impl fmt::Display for Cidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.net {
            Net::V4(bits) => write!(f, "{}/{}", Ipv4Addr::from_bits(bits), self.len),
            Net::V6(bits) => write!(f, "{}/{}", Ipv6Addr::from_bits(bits), self.len),
        }
    }
}

/// 앞 `len`비트만 남긴다. `len`이 0이면 이동량이 비트 폭과 같아 `checked_shl`이 None을 준다.
fn head4(bits: u32, len: u32) -> u32 {
    bits & u32::MAX.checked_shl(32 - len).unwrap_or(0)
}

fn head6(bits: u128, len: u32) -> u128 {
    bits & u128::MAX.checked_shl(128 - len).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_table() {
        let accepted = [
            ("203.0.113.0/24", "203.0.113.0/24"),
            ("203.0.113.7/32", "203.0.113.7/32"),
            ("0.0.0.0/0", "0.0.0.0/0"),
            ("2001:db8::/32", "2001:db8::/32"),
            ("2001:0DB8:0:0::/64", "2001:db8::/64"),
            ("::/0", "::/0"),
            ("2001:db8::1/128", "2001:db8::1/128"),
        ];
        for (input, canonical) in accepted {
            let cidr = Cidr::parse(input).unwrap_or_else(|| panic!("거부됨: {input}"));
            assert_eq!(cidr.to_string(), canonical);
            assert_eq!(cidr.is_v4(), !input.contains(':'), "{input}");
        }
        assert_eq!(Cidr::parse("203.0.113.0/24").unwrap().len(), 24);

        for input in [
            "",
            "203.0.113.7",
            "203.0.113.7/",
            "/24",
            "203.0.113.0/33",
            "203.0.113.0/024",
            "203.0.113.0/+24",
            "203.0.113.0/-1",
            "203.0.113.0/24/24",
            "203.0.113.0/99999999999",
            "203.0.113.1/24",
            "203.0.113.007/32",
            "203.0.113/24",
            " 203.0.113.0/24",
            "203.0.113.0/24 ",
            "203.0.113.0/24,198.51.100.0/24",
            "2001:db8::1/32",
            "2001:db8::/129",
            "fe80::%eth0/64",
            "fe80::1%1/128",
            "example.com/24",
        ] {
            assert_eq!(Cidr::parse(input), None, "{input:?}");
        }
    }

    #[test]
    fn overlap_table() {
        let cases = [
            ("203.0.113.0/24", "203.0.113.128/25", true),
            ("203.0.113.0/25", "203.0.113.128/25", false),
            ("203.0.113.0/24", "203.0.113.0/24", true),
            ("0.0.0.0/0", "203.0.113.7/32", true),
            ("203.0.113.7/32", "203.0.113.8/32", false),
            ("2001:db8::/32", "2001:db8:1::/48", true),
            ("2001:db8::/48", "2001:db8:1::/48", false),
            ("::/0", "2001:db8::/32", true),
            ("0.0.0.0/0", "::/0", false),
        ];
        for (a, b, want) in cases {
            let (x, y) = (Cidr::parse(a).unwrap(), Cidr::parse(b).unwrap());
            assert_eq!(x.overlaps(&y), want, "{a} {b}");
            assert_eq!(y.overlaps(&x), want, "{b} {a}");
        }
    }
}
