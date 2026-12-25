//! Turns the bytes of one Ethernet frame into [`Decoded`]. Never panics, whatever the input.
//!
//! All offsets are positions in the frame, so field ranges are right by construction.
//! `Parser::f` is cut to the IP and UDP lengths as they become known, which keeps the
//! Ethernet padding out of the payload. A header that is cut short ends the parsing
//! (`?`) and leaves everything understood up to there.
//!
//! `server_name` is set from the question of unicast DNS (queries and responses), the
//! TLS ClientHello and the HTTP Host header. mDNS questions are service discovery, not
//! places somebody visits, so they do not count.
use super::{Decoded, Field, Layer, Proto, Transport};
use std::fmt::Display;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const MAX_NAME: usize = 253;
const MAX_TEXT: usize = 120;

pub fn dissect(frame: &[u8]) -> Decoded {
    let mut p = Parser { f: frame, ip_end: None, d: Decoded::default() };
    // `None` only means "the frame ended early".
    let _ = p.ethernet();
    p.d
}

/// Printable ASCII only, at most `max` characters.
fn clean(b: &[u8], max: usize) -> String {
    b.iter().take(max).map(|&c| if (0x20..0x7f).contains(&c) { c as char } else { '.' }).collect()
}

fn mac(b: [u8; 6]) -> String {
    let [a, b1, c, d, e, f] = b;
    format!("{a:02X}:{b1:02X}:{c:02X}:{d:02X}:{e:02X}:{f:02X}")
}

fn hex(b: &[u8]) -> String {
    b.iter().take(20).map(|c| format!("{c:02x}")).collect()
}

struct Parser<'a> {
    f: &'a [u8],
    /// Where the IP packet ends on the wire, which a short capture may not reach.
    ip_end: Option<usize>,
    d: Decoded,
}

impl<'a> Parser<'a> {
    fn bytes(&self, at: usize, n: usize) -> Option<&'a [u8]> {
        self.f.get(at..at.checked_add(n)?)
    }
    fn arr<const N: usize>(&self, at: usize) -> Option<[u8; N]> {
        self.bytes(at, N)?.try_into().ok()
    }
    fn u8(&self, at: usize) -> Option<u8> {
        self.f.get(at).copied()
    }
    fn u16(&self, at: usize) -> Option<u16> {
        self.arr(at).map(u16::from_be_bytes)
    }
    fn u32(&self, at: usize) -> Option<u32> {
        self.arr(at).map(u32::from_be_bytes)
    }
    fn ip4(&self, at: usize) -> Option<Ipv4Addr> {
        self.arr::<4>(at).map(Ipv4Addr::from)
    }
    fn ip6(&self, at: usize) -> Option<Ipv6Addr> {
        self.arr::<16>(at).map(Ipv6Addr::from)
    }
    fn rest(&self, at: usize) -> &'a [u8] {
        self.f.get(at..).unwrap_or_default()
    }
    /// Nothing past `end` belongs to the packet.
    fn cut(&mut self, end: usize) {
        if let Some(f) = self.f.get(..end) {
            self.f = f;
        }
    }
    fn range(&self, a: usize, b: usize) -> (usize, usize) {
        let b = b.min(self.f.len());
        (a.min(b), b)
    }
    fn layer(&mut self, name: &'static str, a: usize, b: usize) {
        let range = self.range(a, b);
        self.d.layers.push(Layer { name, range, fields: Vec::new() });
    }
    /// Adds a field to the newest layer.
    fn field(&mut self, name: &'static str, value: impl Display, a: usize, b: usize) {
        let range = self.range(a, b);
        if let Some(l) = self.d.layers.last_mut() {
            l.fields.push(Field { name, value: value.to_string(), range });
        }
    }

    fn ethernet(&mut self) -> Option<()> {
        self.d.info = "Truncated frame".into();
        self.layer("Ethernet", 0, 14);
        let dst = mac(self.arr(0)?);
        self.field("Destination", &dst, 0, 6);
        self.d.dst_mac = dst;
        let src = mac(self.arr(6)?);
        self.field("Source", &src, 6, 12);
        self.d.src_mac = src;
        let mut kind = self.u16(12)?;
        self.field("Type", format!("0x{kind:04x}"), 12, 14);
        let mut at = 14;
        for _ in 0..4 {
            if kind != 0x8100 && kind != 0x88a8 {
                break;
            }
            self.layer("802.1Q VLAN", at, at + 4);
            let tag = self.u16(at)?;
            self.field("Priority", tag >> 13, at, at + 1);
            self.field("VLAN ID", tag & 0x0fff, at, at + 2);
            kind = self.u16(at + 2)?;
            self.field("Type", format!("0x{kind:04x}"), at + 2, at + 4);
            at += 4;
        }
        match kind {
            0x0806 => self.arp(at),
            0x0800 => self.ipv4(at),
            0x86dd => self.ipv6(at),
            0..=1500 => {
                self.d.info = format!("802.3 frame, length {kind}");
                Some(())
            }
            _ => {
                self.d.info = format!("Ethernet type 0x{kind:04x}");
                Some(())
            }
        }
    }

    fn arp(&mut self, at: usize) -> Option<()> {
        self.d.proto = Proto::Arp;
        self.d.info = "Truncated ARP".into();
        self.layer("ARP", at, at + 28);
        let (hw, proto) = (self.u16(at)?, self.u16(at + 2)?);
        self.field("Hardware type", hw, at, at + 2);
        self.field("Protocol type", format!("0x{proto:04x}"), at + 2, at + 4);
        let lens = (self.u8(at + 4)?, self.u8(at + 5)?);
        let op = self.u16(at + 6)?;
        let what = match op { 1 => "request", 2 => "reply", _ => "other" };
        self.field("Operation", format!("{what} ({op})"), at + 6, at + 8);
        if hw != 1 || proto != 0x0800 || lens != (6, 4) {
            self.d.info = "ARP for an unsupported address type".into();
            return Some(());
        }
        let sm = mac(self.arr(at + 8)?);
        self.field("Sender MAC", &sm, at + 8, at + 14);
        let si = self.ip4(at + 14)?;
        self.field("Sender IP", si, at + 14, at + 18);
        self.d.src_ip = Some(si.into());
        let tm = mac(self.arr(at + 18)?);
        self.field("Target MAC", &tm, at + 18, at + 24);
        let ti = self.ip4(at + 24)?;
        self.field("Target IP", ti, at + 24, at + 28);
        self.d.dst_ip = Some(ti.into());
        self.d.info = match op {
            1 => format!("Who has {ti}? Tell {si}"),
            2 => format!("{si} is at {sm}"),
            _ => format!("ARP operation {op}"),
        };
        Some(())
    }

    fn ipv4(&mut self, at: usize) -> Option<()> {
        self.d.info = "Truncated IPv4".into();
        self.layer("IPv4", at, at + 20);
        let first = self.u8(at)?;
        let header = usize::from(first & 0x0f) * 4;
        self.field("Version", first >> 4, at, at + 1);
        if first >> 4 != 4 || header < 20 {
            self.d.info = "Malformed IPv4 header".into();
            return Some(());
        }
        let r = self.range(at, at + header);
        if let Some(l) = self.d.layers.last_mut() {
            l.range = r;
        }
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
    fn later_fragment(&mut self, proto: u8, offset: usize) {
        (self.d.transport, self.d.proto) = match proto {
            6 => (Transport::Tcp, Proto::Tcp),
            17 => (Transport::Udp, Proto::Udp),
            1 => (Transport::Icmp, Proto::Icmp),
            58 => (Transport::Icmp, Proto::Icmpv6),
            _ => (Transport::Other, Proto::Other),
        };
        self.d.info = format!("IP fragment, offset {offset}, protocol {proto}");
    }

    fn ipv6(&mut self, at: usize) -> Option<()> {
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

    fn transport(&mut self, proto: u8, at: usize) -> Option<()> {
        match proto {
            6 => self.tcp(at),
            17 => self.udp(at),
            1 => self.icmp(at),
            58 => self.icmpv6(at),
            _ => {
                self.d.info = format!("IP protocol {proto}");
                Some(())
            }
        }
    }

    fn ports(&mut self, at: usize) -> Option<(u16, u16)> {
        let s = self.u16(at)?;
        self.field("Source port", s, at, at + 2);
        self.d.src_port = Some(s);
        let d = self.u16(at + 2)?;
        self.field("Destination port", d, at + 2, at + 4);
        self.d.dst_port = Some(d);
        Some((s, d))
    }

    fn tcp(&mut self, at: usize) -> Option<()> {
        (self.d.transport, self.d.proto) = (Transport::Tcp, Proto::Tcp);
        self.d.info = "Truncated TCP".into();
        self.layer("TCP", at, at + 20);
        let (sp, dp) = self.ports(at)?;
        let seq = self.u32(at + 4)?;
        self.field("Sequence number", seq, at + 4, at + 8);
        let ack = self.u32(at + 8)?;
        self.field("Acknowledgment number", ack, at + 8, at + 12);
        let header = usize::from(self.u8(at + 12)? >> 4) * 4;
        self.field("Header length", header, at + 12, at + 13);
        if header < 20 {
            self.d.info = "Malformed TCP header".into();
            return Some(());
        }
        let r = self.range(at, at + header);
        if let Some(l) = self.d.layers.last_mut() {
            l.range = r;
        }
        let bits = self.u8(at + 13)?;
        let flags: Vec<&str> = [(0x02, "SYN"), (0x01, "FIN"), (0x04, "RST"), (0x08, "PSH"), (0x10, "ACK"), (0x20, "URG")]
            .iter()
            .filter(|(bit, _)| bits & bit != 0)
            .map(|(_, n)| *n)
            .collect();
        let flags = flags.join(", ");
        self.field("Flags", &flags, at + 13, at + 14);
        let window = self.u16(at + 14)?;
        self.field("Window", window, at + 14, at + 16);
        self.field("Checksum", format!("0x{:04x}", self.u16(at + 16)?), at + 16, at + 18);
        self.bytes(at, header)?;
        let payload = self.rest(at + header);
        self.d.info = format!("{sp} > {dp} [{flags}] Seq={seq} Ack={ack} Win={window} Len={}", self.ip_end.unwrap_or(self.f.len()).saturating_sub(at + header));
        let at = at + header;
        if payload.is_empty() {
            return Some(());
        }
        if (sp == 53 || dp == 53) && payload.len() > 2 {
            return self.dns(at + 2, false);
        }
        if let [20..=23, 3, 0..=4, ..] = payload {
            return self.tls(at);
        }
        let request = [&b"GET "[..], b"POST ", b"HEAD ", b"PUT ", b"DELETE ", b"OPTIONS ", b"PATCH ", b"CONNECT "]
            .iter()
            .any(|m| payload.starts_with(m));
        if request || payload.starts_with(b"HTTP/1.") {
            self.http(at, request);
        }
        Some(())
    }

    fn udp(&mut self, at: usize) -> Option<()> {
        (self.d.transport, self.d.proto) = (Transport::Udp, Proto::Udp);
        self.d.info = "Truncated UDP".into();
        self.layer("UDP", at, at + 8);
        let (sp, dp) = self.ports(at)?;
        let length = usize::from(self.u16(at + 4)?);
        self.field("Length", length, at + 4, at + 6);
        if length < 8 {
            self.d.info = "Malformed UDP length".into();
            return Some(());
        }
        self.field("Checksum", format!("0x{:04x}", self.u16(at + 6)?), at + 6, at + 8);
        self.cut(at + length);
        let at = at + 8;
        self.d.info = format!("{sp} > {dp} Len={}", length - 8);
        let on = |p: u16| sp == p || dp == p;
        if on(5353) {
            self.dns(at, true)
        } else if on(53) {
            self.dns(at, false)
        } else if on(67) || on(68) {
            self.dhcp(at)
        } else if on(123) {
            self.ntp(at)
        } else if on(443) {
            self.quic(at)
        } else {
            Some(())
        }
    }

    fn icmp(&mut self, at: usize) -> Option<()> {
        (self.d.transport, self.d.proto) = (Transport::Icmp, Proto::Icmp);
        self.d.info = "Truncated ICMP".into();
        self.layer("ICMP", at, self.f.len());
        let kind = self.u8(at)?;
        self.field("Type", kind, at, at + 1);
        let code = self.u8(at + 1)?;
        self.field("Code", code, at + 1, at + 2);
        self.field("Checksum", format!("0x{:04x}", self.u16(at + 2)?), at + 2, at + 4);
        self.d.info = match kind {
            0 => "Echo (ping) reply".into(),
            3 => format!("Destination unreachable (code {code})"),
            8 => "Echo (ping) request".into(),
            11 => "Time to live exceeded".into(),
            _ => format!("ICMP type {kind}, code {code}"),
        };
        if kind == 0 || kind == 8 {
            self.echo(at + 4)?;
        }
        Some(())
    }

    fn echo(&mut self, at: usize) -> Option<()> {
        let id = self.u16(at)?;
        self.field("Identifier", id, at, at + 2);
        let seq = self.u16(at + 2)?;
        self.field("Sequence", seq, at + 2, at + 4);
        self.d.info = format!("{} id={id} seq={seq}", self.d.info);
        Some(())
    }

    fn icmpv6(&mut self, at: usize) -> Option<()> {
        (self.d.transport, self.d.proto) = (Transport::Icmp, Proto::Icmpv6);
        self.d.info = "Truncated ICMPv6".into();
        self.layer("ICMPv6", at, self.f.len());
        let kind = self.u8(at)?;
        self.field("Type", kind, at, at + 1);
        let code = self.u8(at + 1)?;
        self.field("Code", code, at + 1, at + 2);
        self.field("Checksum", format!("0x{:04x}", self.u16(at + 2)?), at + 2, at + 4);
        self.d.info = match kind {
            1 => format!("Destination unreachable (code {code})"),
            128 => "Echo (ping) request".into(),
            129 => "Echo (ping) reply".into(),
            130..=132 | 143 => "Multicast listener message".into(),
            133 => "Router solicitation".into(),
            134 => "Router advertisement".into(),
            135 => "Neighbor solicitation".into(),
            136 => "Neighbor advertisement".into(),
            _ => format!("ICMPv6 type {kind}, code {code}"),
        };
        match kind {
            128 | 129 => self.echo(at + 4)?,
            135 | 136 => {
                let target = self.ip6(at + 8)?;
                self.field("Target address", target, at + 8, at + 24);
                self.d.info = format!("{} for {target}", self.d.info);
            }
            _ => {}
        }
        Some(())
    }

    fn dns(&mut self, at: usize, multicast: bool) -> Option<()> {
        self.d.proto = if multicast { Proto::Mdns } else { Proto::Dns };
        let label = if multicast { "mDNS" } else { "DNS" };
        self.d.info = format!("Truncated {label}");
        self.layer(label, at, self.f.len());
        let msg = self.rest(at);
        let id = self.u16(at)?;
        self.field("Transaction ID", format!("0x{id:04x}"), at, at + 2);
        let flags = self.u16(at + 2)?;
        let response = flags & 0x8000 != 0;
        self.field("Flags", format!("0x{flags:04x} ({})", if response { "response" } else { "query" }), at + 2, at + 4);
        let questions = self.u16(at + 4)?;
        self.field("Questions", questions, at + 4, at + 6);
        let answers = self.u16(at + 6)?;
        self.field("Answers", answers, at + 6, at + 8);
        self.bytes(at, 12)?;
        let kind_of = if response { "Response" } else { "Query" };
        self.d.info = kind_of.into();
        if response && flags & 0x000f != 0 {
            self.d.info = match flags & 0x000f {
                3 => "Response: no such name".into(),
                c => format!("Response: error {c}"),
            };
        }
        let mut pos = 12;
        for i in 0..questions.min(16) {
            let (name, next) = dns_name(msg, pos)?;
            self.field("Name", &name, at + pos, at + next);
            let kind = self.u16(at + next)?;
            self.field("Type", dns_type(kind), at + next, at + next + 2);
            // The top bit of the class asks for a unicast answer in mDNS.
            self.u16(at + next + 2)?;
            pos = next + 4;
            if i == 0 {
                self.d.info = format!("{} {} {name}", self.d.info, dns_type(kind));
                if !multicast && !name.is_empty() {
                    self.d.server_name = Some(name);
                }
            }
        }
        // (alias, name originally asked for) along CNAME chains.
        let mut aliases: Vec<(String, String)> = Vec::new();
        let mut shown = 0;
        for _ in 0..answers.min(64) {
            let (owner, next) = dns_name(msg, pos)?;
            let kind = self.u16(at + next)?;
            let size = usize::from(self.u16(at + next + 8)?);
            let data = next + 10;
            self.bytes(at + data, size)?;
            let asked = aliases.iter().find(|(a, _)| *a == owner).map(|(_, n)| n.clone()).unwrap_or_else(|| owner.clone());
            let (value, address) = match (kind, size) {
                (1, 4) => {
                    let ip = IpAddr::from(self.ip4(at + data)?);
                    (ip.to_string(), Some(ip))
                }
                (28, 16) => {
                    let ip = IpAddr::from(self.ip6(at + data)?);
                    (ip.to_string(), Some(ip))
                }
                (5, _) => {
                    let target = dns_name(msg, data)?.0;
                    aliases.push((target.clone(), asked.clone()));
                    (format!("CNAME {target}"), None)
                }
                (12, _) => (dns_name(msg, data)?.0, None),
                _ => (format!("{} record", dns_type(kind)), None),
            };
            self.field("Answer", format!("{owner}: {value}"), at + pos, at + data + size);
            if let Some(ip) = address {
                if response && !asked.is_empty() {
                    self.d.names.push((ip, asked));
                }
            }
            if response && shown < 3 {
                self.d.info = format!("{}{} {value}", self.d.info, if shown == 0 { ":" } else { "," });
                shown += 1;
            }
            pos = data + size;
        }
        Some(())
    }

    fn dhcp(&mut self, at: usize) -> Option<()> {
        self.d.proto = Proto::Dhcp;
        self.d.info = "Truncated DHCP".into();
        self.layer("DHCP", at, self.f.len());
        let op = self.u8(at)?;
        self.field("Operation", if op == 1 { "Boot request" } else { "Boot reply" }, at, at + 1);
        let xid = self.u32(at + 4)?;
        self.field("Transaction ID", format!("0x{xid:08x}"), at + 4, at + 8);
        self.field("Client address", self.ip4(at + 12)?, at + 12, at + 16);
        let yours = self.ip4(at + 16)?;
        self.field("Your address", yours, at + 16, at + 20);
        let client = mac(self.arr(at + 28)?);
        self.field("Client MAC", &client, at + 28, at + 34);
        if self.u32(at + 236)? != 0x6382_5363 {
            self.d.info = "BOOTP".into();
            return Some(());
        }
        let mut pos = at + 240;
        let (mut kind, mut host) = (None, None);
        // Stops at the end option or at the end of the bytes.
        while let Some(code) = self.u8(pos) {
            if code == 255 {
                break;
            }
            if code == 0 {
                pos += 1;
                continue;
            }
            let Some(size) = self.u8(pos + 1).map(usize::from) else { break };
            let Some(value) = self.bytes(pos + 2, size) else { break };
            let end = pos + 2 + size;
            match (code, value) {
                (53, [t]) => {
                    let name = match t { 1 => "Discover", 2 => "Offer", 3 => "Request", 4 => "Decline", 5 => "ACK", 6 => "NAK", 7 => "Release", 8 => "Inform", _ => "Unknown" };
                    self.field("Message type", name, pos, end);
                    kind = Some(name);
                }
                (12, _) => {
                    let name = clean(value, 63);
                    self.field("Host name", &name, pos, end);
                    host = Some(name);
                }
                (50, &[a, b, c, d]) => self.field("Requested address", Ipv4Addr::new(a, b, c, d), pos, end),
                (54, &[a, b, c, d]) => self.field("Server", Ipv4Addr::new(a, b, c, d), pos, end),
                _ => {}
            }
            pos = end;
        }
        let kind = kind.unwrap_or("message");
        self.d.info = format!("DHCP {kind} for {client}");
        if let Some(h) = host {
            self.d.info = format!("{} ({h})", self.d.info);
        }
        if !yours.is_unspecified() {
            self.d.info = format!("{}: {yours}", self.d.info);
        }
        Some(())
    }

    fn ntp(&mut self, at: usize) -> Option<()> {
        self.d.proto = Proto::Ntp;
        self.d.info = "Truncated NTP".into();
        self.layer("NTP", at, at + 48);
        let first = self.u8(at)?;
        let (version, mode) = ((first >> 3) & 7, first & 7);
        let mode = match mode { 1 => "symmetric active", 2 => "symmetric passive", 3 => "client", 4 => "server", 5 => "broadcast", _ => "control" };
        self.field("Version", version, at, at + 1);
        self.field("Mode", mode, at, at + 1);
        self.field("Stratum", self.u8(at + 1)?, at + 1, at + 2);
        self.field("Transmit timestamp", self.u32(at + 40)?, at + 40, at + 48);
        self.d.info = format!("NTP version {version}, {mode}");
        Some(())
    }

    /// Only long headers are recognised; nothing is decrypted.
    fn quic(&mut self, at: usize) -> Option<()> {
        let first = self.u8(at)?;
        if first & 0x80 == 0 {
            return Some(());
        }
        let version = self.u32(at + 1)?;
        let dcid_len = usize::from(self.u8(at + 5)?);
        // Version negotiation has version 0 and need not set the fixed bit.
        if version != 0 && (first & 0x40 == 0 || dcid_len > 20) {
            return Some(());
        }
        let dcid = self.bytes(at + 6, dcid_len)?;
        let scid_at = at + 6 + dcid_len;
        let scid_len = usize::from(self.u8(scid_at)?);
        let scid = self.bytes(scid_at + 1, scid_len)?;
        let kind = match (version, (first >> 4) & 3) {
            (0, _) => "Version negotiation",
            (1, 0) => "Initial",
            (1, 1) => "0-RTT",
            (1, 2) => "Handshake",
            (1, 3) => "Retry",
            _ => "Long header",
        };
        self.d.proto = Proto::Quic;
        self.layer("QUIC", at, self.f.len());
        self.field("Packet type", kind, at, at + 1);
        self.field("Version", format!("0x{version:08x}"), at + 1, at + 5);
        self.field("Destination connection ID", hex(dcid), at + 6, scid_at);
        self.field("Source connection ID", hex(scid), scid_at + 1, scid_at + 1 + scid_len);
        self.d.info = format!("{kind}, DCID={}", hex(dcid));
        Some(())
    }

    fn tls(&mut self, at: usize) -> Option<()> {
        self.d.proto = Proto::Tls;
        self.d.info = "TLS".into();
        self.layer("TLS", at, self.f.len());
        let kind = self.u8(at)?;
        let what = match kind { 20 => "Change Cipher Spec", 21 => "Alert", 22 => "Handshake", _ => "Application Data" };
        self.field("Content type", what, at, at + 1);
        self.field("Version", format!("0x{:04x}", self.u16(at + 1)?), at + 1, at + 3);
        let length = usize::from(self.u16(at + 3)?);
        self.field("Length", length, at + 3, at + 5);
        self.d.info = what.into();
        if kind != 22 {
            return Some(());
        }
        let hs = self.u8(at + 5)?;
        let name = match hs { 1 => "Client Hello", 2 => "Server Hello", 11 => "Certificate", 16 => "Client Key Exchange", _ => "Handshake" };
        self.field("Handshake type", name, at + 5, at + 6);
        self.d.info = name.into();
        if hs != 1 {
            return Some(());
        }
        // Often the hello goes on in the next segment: read what is there.
        let session = at + 43;
        let ciphers = session + 1 + usize::from(self.u8(session)?);
        let compression = ciphers + 2 + usize::from(self.u16(ciphers)?);
        let extensions = compression + 1 + usize::from(self.u8(compression)?);
        let end = extensions + 2 + usize::from(self.u16(extensions)?);
        let mut pos = extensions + 2;
        while pos < end {
            let (ext, size) = (self.u16(pos)?, usize::from(self.u16(pos + 2)?));
            if ext == 0 {
                // list length, name type, name length, name
                if self.u8(pos + 6)? != 0 {
                    break;
                }
                let n = usize::from(self.u16(pos + 7)?);
                let host = clean(self.bytes(pos + 9, n)?, MAX_NAME).to_ascii_lowercase();
                if !host.is_empty() {
                    self.field("Server name (SNI)", &host, pos + 9, pos + 9 + n);
                    self.d.info = format!("Client Hello (SNI={host})");
                    self.d.server_name = Some(host);
                }
                break;
            }
            pos += 4 + size;
        }
        Some(())
    }

    fn http(&mut self, at: usize, request: bool) {
        let data = self.rest(at);
        let head = data.get(..data.len().min(8192)).unwrap_or(data);
        let mut lines = head.split(|&b| b == b'\n').take(64).map(|l| l.strip_suffix(b"\r").unwrap_or(l));
        let Some(first) = lines.next() else { return };
        // Not every "GET " is HTTP.
        if request && !first.windows(7).any(|w| w == b"HTTP/1.") {
            return;
        }
        self.d.proto = Proto::Http;
        self.layer("HTTP", at, self.f.len());
        let line = clean(first, MAX_TEXT);
        self.field(if request { "Request line" } else { "Status line" }, &line, at, at + first.len());
        self.d.info = line;
        let mut pos = at;
        let mut length = first.len();
        for header in lines {
            // Skip the previous line and its line break.
            pos += length + if self.u8(pos + length) == Some(b'\r') { 2 } else { 1 };
            length = header.len();
            if header.is_empty() {
                break;
            }
            let Some(colon) = header.iter().position(|&b| b == b':') else { continue };
            let (key, value) = header.split_at(colon);
            // A line without its end may be cut short, and half a name is a wrong name.
            let whole = matches!(self.u8(pos + length), Some(b'\r' | b'\n'));
            if !request || !whole || !key.eq_ignore_ascii_case(b"host") {
                continue;
            }
            let host = clean(value.get(1..).unwrap_or_default().trim_ascii(), MAX_NAME).to_ascii_lowercase();
            self.field("Host", &host, pos, pos + length);
            let name = match host.strip_prefix('[') {
                Some(v6) => v6.split(']').next(),
                None => host.split(':').next(),
            };
            self.d.server_name = name.filter(|n| !n.is_empty()).map(str::to_string);
        }
    }
}

fn dns_type(kind: u16) -> String {
    match kind {
        1 => "A".into(),
        2 => "NS".into(),
        5 => "CNAME".into(),
        6 => "SOA".into(),
        12 => "PTR".into(),
        15 => "MX".into(),
        16 => "TXT".into(),
        28 => "AAAA".into(),
        33 => "SRV".into(),
        65 => "HTTPS".into(),
        255 => "ANY".into(),
        n => format!("TYPE{n}"),
    }
}

/// The name at `start` of a DNS message and the position after it. Pointer jumps and
/// the total length are limited, so loops in a hostile message end.
fn dns_name(msg: &[u8], start: usize) -> Option<(String, usize)> {
    let mut name = String::new();
    let mut pos = start;
    let mut after = None;
    let mut jumps = 0;
    loop {
        let len = usize::from(*msg.get(pos)?);
        match len & 0xc0 {
            0 if len == 0 => break,
            0 => {
                let label = msg.get(pos + 1..pos + 1 + len)?;
                if name.len() + len + 1 > MAX_NAME {
                    return None;
                }
                if !name.is_empty() {
                    name.push('.');
                }
                name.push_str(&clean(label, 63).to_ascii_lowercase());
                pos += 1 + len;
            }
            0xc0 => {
                jumps += 1;
                if jumps > 16 {
                    return None;
                }
                after.get_or_insert(pos + 2);
                pos = (len & 0x3f) << 8 | usize::from(*msg.get(pos + 1)?);
            }
            _ => return None,
        }
    }
    Some((name, after.unwrap_or(pos + 1)))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Every range lies inside the frame and no string can upset a terminal or a page.
    pub fn check(frame: &[u8]) -> Decoded {
        let d = dissect(frame);
        let mut texts = vec![&d.info, &d.src_mac, &d.dst_mac];
        texts.extend(d.server_name.as_ref());
        texts.extend(d.names.iter().map(|n| &n.1));
        for l in &d.layers {
            assert!(l.range.0 <= l.range.1 && l.range.1 <= frame.len(), "{l:?}");
            for f in &l.fields {
                assert!(f.range.0 <= f.range.1 && f.range.1 <= frame.len(), "{f:?}");
                texts.push(&f.value);
            }
        }
        for t in texts {
            assert!(t.len() <= 1200 && !t.chars().any(char::is_control), "{t:?}");
        }
        d
    }

    /// Every length of a good frame. A cut frame never names a different server.
    pub fn truncate(frame: &[u8]) {
        let whole = check(frame).server_name;
        for n in 0..frame.len() {
            let part = check(&frame[..n]).server_name;
            assert!(part.is_none() || part == whole, "{n}: {part:?} {whole:?}");
        }
    }

    /// Frames with the same key are decoded along the same path.
    pub fn shape(d: &Decoded) -> (&'static str, Vec<&'static str>, bool) {
        let fields = d.layers.iter().flat_map(|l| l.fields.iter().map(|f| f.name)).collect();
        (d.proto.label(), fields, d.src_port < d.dst_port)
    }

    fn eth(kind: u16, body: &[u8]) -> Vec<u8> {
        let mut f = vec![2, 0x4c, 0xab, 0, 0, 1, 2, 0x4c, 0xab, 0, 0, 10];
        f.extend(kind.to_be_bytes());
        f.extend_from_slice(body);
        f
    }

    fn ip4(proto: u8, frag: u16, body: &[u8]) -> Vec<u8> {
        let mut p = vec![0x45, 0];
        p.extend((20 + body.len() as u16).to_be_bytes());
        p.extend([0, 1]);
        p.extend(frag.to_be_bytes());
        p.extend([64, proto, 0, 0, 10, 0, 0, 10, 192, 0, 2, 7]);
        p.extend_from_slice(body);
        p
    }

    fn ip6(next: u8, body: &[u8]) -> Vec<u8> {
        let mut p = vec![0x60, 0, 0, 0];
        p.extend((body.len() as u16).to_be_bytes());
        p.extend([next, 64]);
        for last in [1u8, 2] {
            p.extend([0xfd, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, last]);
        }
        p.extend_from_slice(body);
        p
    }

    fn udp(sp: u16, dp: u16, body: &[u8]) -> Vec<u8> {
        let mut u = Vec::new();
        for v in [sp, dp, 8 + body.len() as u16, 0] {
            u.extend(v.to_be_bytes());
        }
        u.extend_from_slice(body);
        u
    }

    fn tcp(sp: u16, dp: u16, body: &[u8]) -> Vec<u8> {
        let mut t = Vec::new();
        t.extend(sp.to_be_bytes());
        t.extend(dp.to_be_bytes());
        t.extend([0, 0, 0, 1, 0, 0, 0, 2, 0x50, 0x18, 1, 0, 0, 0, 0, 0]);
        t.extend_from_slice(body);
        t
    }

    fn name(n: &str) -> Vec<u8> {
        let mut v = Vec::new();
        for l in n.split('.') {
            v.push(l.len() as u8);
            v.extend(l.bytes());
        }
        v.push(0);
        v
    }

    /// shop.example.com, CNAME edge.example.net, A 192.0.2.9
    fn dns_answer() -> Vec<u8> {
        let mut m = vec![0x12, 0x34, 0x81, 0x80, 0, 1, 0, 2, 0, 0, 0, 0];
        m.extend(name("Shop.example.com"));
        m.extend([0, 1, 0, 1]);
        let target = name("edge.example.net");
        m.extend([0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, target.len() as u8]);
        let at = m.len() as u8;
        m.extend(target);
        m.extend([0xc0, at, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, 9]);
        m
    }

    fn odd_frames() -> Vec<Vec<u8>> {
        let echo = [8u8, 0, 0, 0, 0, 1, 0, 2, 1, 2, 3, 4];
        let mut vlan = vec![0x00, 0x05, 0x08, 0x00];
        vlan.extend(ip4(1, 0, &echo));
        let mut hop = vec![58, 0, 1, 4, 0, 0, 0, 0];
        hop.extend([135, 0, 0, 0, 0, 0, 0, 0]);
        hop.extend([0xfd; 16]);
        let mut fragment = vec![17, 0, 0, 1, 0, 0, 0, 9];
        fragment.extend(udp(5000, 53, &dns_answer()));
        let mut route = vec![44, 0, 0, 0, 0, 0, 0, 0];
        route.extend([6, 0, 0x05, 0xa9, 0, 0, 0, 9, 1, 2, 3, 4]);
        vec![
            eth(0x8100, &vlan),
            eth(0x86dd, &ip6(0, &hop)),
            eth(0x86dd, &ip6(44, &fragment)),
            eth(0x86dd, &ip6(43, &route)),
            eth(0x0800, &ip4(17, 0x00b9, &[1; 32])),
            eth(0x0800, &ip4(17, 0, &udp(53, 40000, &dns_answer()))),
            eth(0x0800, &ip4(6, 0, &tcp(40000, 53, &[&[0, 60], dns_answer().as_slice()].concat()))),
            eth(0x0800, &ip4(6, 0, &tcp(40000, 8080, b"GET /a HTTP/1.1\r\nAccept: */*\r\nhOsT: Example.org:8080\r\n\r\n"))),
        ]
    }

    #[test]
    fn dns_answers_map_to_the_asked_name() {
        let f = eth(0x0800, &ip4(17, 0, &udp(53, 40000, &dns_answer())));
        let d = check(&f);
        assert_eq!(d.proto, Proto::Dns);
        assert_eq!(d.server_name.as_deref(), Some("shop.example.com"));
        assert_eq!(d.names, vec![("192.0.2.9".parse().unwrap(), "shop.example.com".to_string())]);
        assert_eq!(d.info, "Response A shop.example.com: CNAME edge.example.net, 192.0.2.9");
    }

    #[test]
    fn odd_frames_are_understood() {
        let d: Vec<Decoded> = odd_frames().iter().map(|f| check(f)).collect();
        assert_eq!(d[0].proto, Proto::Icmp);
        assert!(d[0].layers.iter().any(|l| l.name == "802.1Q VLAN"));
        assert_eq!(d[1].proto, Proto::Icmpv6);
        assert!(d[1].info.starts_with("Neighbor solicitation for fd"));
        assert_eq!(d[2].proto, Proto::Dns);
        assert_eq!((d[3].transport, d[3].src_port), (Transport::Tcp, None));
        assert_eq!((d[4].proto, d[4].src_port), (Proto::Udp, None));
        assert_eq!(d[6].proto, Proto::Dns);
        assert_eq!(d[7].proto, Proto::Http);
        assert_eq!(d[7].info, "GET /a HTTP/1.1");
        assert_eq!(d[7].server_name.as_deref(), Some("example.org"));
        let host = d[7].layers.last().unwrap().fields.iter().find(|f| f.name == "Host").unwrap();
        assert_eq!(&odd_frames()[7][host.range.0..host.range.1], b"hOsT: Example.org:8080");
    }

    #[test]
    fn short_captures_report_the_wire_length() {
        for f in [eth(0x0800, &ip4(6, 0, &tcp(1, 2, &[0; 1000]))), eth(0x86dd, &ip6(17, &udp(1, 2, &[0; 1000])))] {
            assert!(check(&f[..96]).info.ends_with("Len=1000"));
        }
    }

    #[test]
    fn padding_is_not_payload() {
        let mut f = eth(0x0800, &ip4(6, 0, &tcp(1, 2, &[])));
        f.extend([0; 6]);
        assert!(check(&f).info.ends_with("Len=0"));
    }

    #[test]
    fn pointer_loops_end() {
        assert_eq!(dns_name(&[0xc0, 0], 0), None);
        assert_eq!(dns_name(&[1, b'a', 0xc0, 0], 0), None);
        assert_eq!(dns_name(&[0xc0, 2, 0xc0, 0], 0), None);
    }

    #[test]
    fn odd_frames_survive_truncation() {
        for f in odd_frames() {
            truncate(&f);
        }
    }

    #[test]
    fn random_input_never_panics() {
        let mut state = 1u64;
        let mut next = move || {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as usize
        };
        let mut seeds = odd_frames();
        // One sample frame of every kind that the generator makes.
        let mut kinds = std::collections::HashSet::new();
        for p in super::super::sample::packets(0, 60_000_000) {
            let d = dissect(&p.data);
            if kinds.insert(shape(&d)) {
                seeds.push(p.data);
            }
        }
        assert!(seeds.iter().any(|f| shape(&dissect(f)).1.contains(&"Server name (SNI)")));
        // Damaged copies of good frames reach much deeper than noise does.
        for round in 0..20_000 {
            let mut f = seeds[round % seeds.len()].clone();
            for _ in 0..1 + next() % 6 {
                let at = next() % f.len();
                f[at] = match next() % 4 { 0 => 0, 1 => 0xff, 2 => 0xc0, _ => next() as u8 };
            }
            if next() % 3 == 0 {
                f.truncate(next() % (f.len() + 1));
            }
            check(&f);
        }
        // Noise as is, and noise behind valid headers on the ports that are decoded.
        for round in 0..5000 {
            let noise: Vec<u8> = (0..next() % 400).map(|_| next() as u8).collect();
            check(&noise);
            let port = [53, 5353, 67, 123, 443, 80][round % 6];
            check(&eth(0x0800, &ip4(17, 0, &udp(40000, port, &noise))));
            let mut start = match round % 3 { 0 => vec![22, 3, 1, 1, 0, 1], 1 => b"GET / HTTP/1.1\r\n".to_vec(), _ => vec![0, 9] };
            start.extend(&noise);
            check(&eth(0x0800, &ip4(6, 0, &tcp(40000, port, &start))));
            check(&eth(0x86dd, &ip6((next() % 61) as u8, &noise)));
            check(&eth([0x0806, 0x8100, 0x0800, 0x86dd][round % 4], &noise));
        }
    }
}
