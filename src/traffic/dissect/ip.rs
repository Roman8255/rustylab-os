//! IPv4 and IPv6 with its extension headers.
use super::Parser;
use crate::traffic::{Proto, Transport};

impl Parser<'_> {
    pub(super) fn ipv4(&mut self, at: usize) -> Option<()> {
        self.d.info = "Truncated IPv4".into();
        self.layer("IPv4", at, at + 20);
        let first = self.u8(at)?;
        let header = usize::from(first & 0x0f) * 4;
        self.field("Version", first >> 4, at, at + 1);
        if first >> 4 != 4 || header < 20 {
            self.d.info = "Malformed IPv4 header".into();
            return Some(());
        }
        self.extend(at, at + header);
        self.field("Header length", header, at, at + 1);
        self.field("DSCP", self.u8(at + 1)? >> 2, at + 1, at + 2);
        let total = usize::from(self.u16(at + 2)?);
        self.field("Total length", total, at + 2, at + 4);
        self.field("Identification", format!("0x{:04x}", self.u16(at + 4)?), at + 4, at + 6);
        let frag = self.u16(at + 6)?;
        let offset = usize::from(frag & 0x1fff) * 8;
        let more = frag & 0x2000 != 0;
        self.field("Flags", if frag & 0x4000 != 0 { "Don't fragment" } else if more { "More fragments" } else { "None" }, at + 6, at + 7);
        self.field("Fragment offset", offset, at + 6, at + 8);
        self.field("TTL", self.u8(at + 8)?, at + 8, at + 9);
        let proto = self.u8(at + 9)?;
        self.field("Protocol", proto, at + 9, at + 10);
        self.field("Header checksum", format!("0x{:04x}", self.u16(at + 10)?), at + 10, at + 12);
        let src = self.ip4(at + 12)?;
        self.field("Source", src, at + 12, at + 16);
        self.d.src_ip = Some(src.into());
        let dst = self.ip4(at + 16)?;
        self.field("Destination", dst, at + 16, at + 20);
        self.d.dst_ip = Some(dst.into());
        // Segmentation offload leaves the length at zero: take the rest of the frame.
        if total != 0 {
            if total < header {
                self.d.info = "Malformed IPv4 length".into();
                return Some(());
            }
            self.ip_end = Some(at + total);
            self.cut(at + total);
        }
        self.bytes(at, header)?;
        if offset != 0 {
            self.later_fragment(proto, offset);
            return Some(());
        }
        self.transport(proto, at + header)
    }

    /// A fragment that does not start the datagram has no transport header.
    pub(super) fn later_fragment(&mut self, proto: u8, offset: usize) {
        (self.d.transport, self.d.proto) = match proto {
            6 => (Transport::Tcp, Proto::Tcp),
            17 => (Transport::Udp, Proto::Udp),
            1 => (Transport::Icmp, Proto::Icmp),
            58 => (Transport::Icmp, Proto::Icmpv6),
            2 => (Transport::Other, Proto::Igmp),
            _ => (Transport::Other, Proto::Other),
        };
        self.d.info = format!("IP fragment, offset {offset}, protocol {proto}");
    }

    pub(super) fn ipv6(&mut self, at: usize) -> Option<()> {
        self.d.info = "Truncated IPv6".into();
        self.layer("IPv6", at, at + 40);
        let word = self.u32(at)?;
        self.field("Version", word >> 28, at, at + 1);
        if word >> 28 != 6 {
            self.d.info = "Malformed IPv6 header".into();
            return Some(());
        }
        self.field("Flow label", format!("0x{:05x}", word & 0xf_ffff), at + 1, at + 4);
        let length = usize::from(self.u16(at + 4)?);
        self.field("Payload length", length, at + 4, at + 6);
        let mut next = self.u8(at + 6)?;
        self.field("Next header", next, at + 6, at + 7);
        self.field("Hop limit", self.u8(at + 7)?, at + 7, at + 8);
        let src = self.ip6(at + 8)?;
        self.field("Source", src, at + 8, at + 24);
        self.d.src_ip = Some(src.into());
        let dst = self.ip6(at + 24)?;
        self.field("Destination", dst, at + 24, at + 40);
        self.d.dst_ip = Some(dst.into());
        if length != 0 {
            self.ip_end = Some(at + 40 + length);
            self.cut(at + 40 + length);
        }
        let mut pos = at + 40;
        for _ in 0..8 {
            let (name, size) = match next {
                0 => ("IPv6 hop-by-hop options", (usize::from(self.u8(pos + 1)?) + 1) * 8),
                43 => ("IPv6 routing header", (usize::from(self.u8(pos + 1)?) + 1) * 8),
                60 => ("IPv6 destination options", (usize::from(self.u8(pos + 1)?) + 1) * 8),
                51 => ("Authentication header", (usize::from(self.u8(pos + 1)?) + 2) * 4),
                44 => ("IPv6 fragment header", 8),
                _ => break,
            };
            self.layer(name, pos, pos + size);
            let kind = next;
            next = self.u8(pos)?;
            self.field("Next header", next, pos, pos + 1);
            self.bytes(pos, size)?;
            if kind == 44 {
                let offset = usize::from(self.u16(pos + 2)? >> 3) * 8;
                self.field("Fragment offset", offset, pos + 2, pos + 4);
                if offset != 0 {
                    self.later_fragment(next, offset);
                    return Some(());
                }
            }
            pos += size;
        }
        self.transport(next, pos)
    }
}
