//! STUN, which calls and games use to find their public address.
use super::{clean, Parser, MAX_TEXT};
use crate::traffic::Proto;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const COOKIE: u32 = 0x2112_a442;

impl Parser<'_> {
    /// Recognised by the magic cookie, so any port will do.
    pub(super) fn is_stun(&self, at: usize) -> bool {
        self.u32(at + 4) == Some(COOKIE) && self.u16(at).is_some_and(|t| t & 0xc000 == 0) && self.u16(at + 2).is_some_and(|n| n % 4 == 0)
    }

    pub(super) fn stun(&mut self, at: usize) -> Option<()> {
        self.d.proto = Proto::Stun;
        self.layer("STUN", at, self.f.len());
        let kind = self.u16(at)?;
        let what = match kind {
            0x0001 => "Binding Request",
            0x0011 => "Binding Indication",
            0x0101 => "Binding Success Response",
            0x0111 => "Binding Error Response",
            0x0003 => "Allocate Request",
            0x0103 => "Allocate Success Response",
            0x0113 => "Allocate Error Response",
            _ => "STUN message",
        };
        self.d.problem = kind & 0x0110 == 0x0110;
        self.d.info = what.into();
        self.field("Message type", format!("{what} (0x{kind:04x})"), at, at + 2);
        let length = usize::from(self.u16(at + 2)?);
        self.field("Length", length, at + 2, at + 4);
        let end = at + 20 + length;
        let mut pos = at + 20;
        for _ in 0..16 {
            if pos >= end {
                break;
            }
            let (attribute, size) = (self.u16(pos)?, usize::from(self.u16(pos + 2)?));
            let value = self.bytes(pos + 4, size)?;
            match attribute {
                0x0020 => {
                    if let Some((ip, port)) = self.xor_address(at, value) {
                        self.field("Mapped address", ip, pos + 4, pos + 4 + size);
                        self.field("Mapped port", port, pos + 6, pos + 8);
                        self.d.info = format!("{what}: {ip} port {port}");
                    }
                }
                0x8022 => self.field("Software", clean(value, MAX_TEXT), pos + 4, pos + 4 + size),
                _ => {}
            }
            // attributes are padded to four bytes
            pos += 4 + size.div_ceil(4) * 4;
        }
        Some(())
    }

    /// The address is XORed with the cookie (and, for IPv6, the transaction ID).
    fn xor_address(&self, at: usize, value: &[u8]) -> Option<(IpAddr, u16)> {
        let [_, family, p0, p1, address @ ..] = value else { return None };
        let port = u16::from_be_bytes([*p0, *p1]) ^ (COOKIE >> 16) as u16;
        let mut key = [0u8; 16];
        for (k, b) in key.iter_mut().zip(self.bytes(at + 4, 16)?) {
            *k = *b;
        }
        let mut plain = [0u8; 16];
        for (out, (a, k)) in plain.iter_mut().zip(address.iter().zip(key)) {
            *out = a ^ k;
        }
        let ip = match (family, address.len()) {
            (1, 4) => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(plain.get(..4)?).ok()?)),
            (2, 16) => IpAddr::V6(Ipv6Addr::from(plain)),
            _ => return None,
        };
        Some((ip, port))
    }
}
