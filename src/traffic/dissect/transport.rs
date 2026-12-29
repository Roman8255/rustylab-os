//! TCP, UDP, ICMP and ICMPv6, and which application decoder gets the payload.
use super::Parser;
use crate::traffic::{Proto, TcpSeg, Transport};

impl Parser<'_> {
    pub(super) fn transport(&mut self, proto: u8, at: usize) -> Option<()> {
        match proto {
            6 => self.tcp(at),
            17 => self.udp(at),
            1 => self.icmp(at),
            58 => self.icmpv6(at),
            2 => self.igmp(at),
            _ => {
                self.d.info = format!("IP protocol {proto}");
                Some(())
            }
        }
    }

    pub(super) fn ports(&mut self, at: usize) -> Option<(u16, u16)> {
        let s = self.u16(at)?;
        self.field("Source port", s, at, at + 2);
        self.d.src_port = Some(s);
        let d = self.u16(at + 2)?;
        self.field("Destination port", d, at + 2, at + 4);
        self.d.dst_port = Some(d);
        Some((s, d))
    }

    pub(super) fn tcp(&mut self, at: usize) -> Option<()> {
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
        self.extend(at, at + header);
        let bits = self.u8(at + 13)?;
        let flags: Vec<&str> = [(0x02, "SYN"), (0x01, "FIN"), (0x04, "RST"), (0x08, "PSH"), (0x10, "ACK"), (0x20, "URG")]
            .iter()
            .filter(|(bit, _)| bits & bit != 0)
            .map(|(_, n)| *n)
            .collect();
        let flags = flags.join(", ");
        self.d.problem = bits & 0x04 != 0;
        self.field("Flags", &flags, at + 13, at + 14);
        let window = self.u16(at + 14)?;
        self.field("Window", window, at + 14, at + 16);
        self.field("Checksum", format!("0x{:04x}", self.u16(at + 16)?), at + 16, at + 18);
        self.bytes(at, header)?;
        self.tcp_options(at + 20, at + header);
        let payload = self.rest(at + header);
        let wire = self.ip_end.unwrap_or(self.f.len()).saturating_sub(at + header);
        self.d.tcp = Some(TcpSeg { seq, ack, flags: bits, window, data: (at + header, self.f.len()), wire_len: u32::try_from(wire).unwrap_or(u32::MAX) });
        self.d.info = format!("{sp} > {dp} [{flags}] Seq={seq} Ack={ack} Win={window} Len={wire}");
        let at = at + header;
        if payload.is_empty() {
            return Some(());
        }
        if (sp == 53 || dp == 53) && payload.len() > 2 {
            return self.dns(at + 2, Proto::Dns);
        }
        if let [20..=23, 3, 0..=4, ..] = payload {
            return self.tls(at);
        }
        if payload.starts_with(b"SSH-") {
            self.ssh(at);
            return Some(());
        }
        if (sp == 1883 || dp == 1883) && self.mqtt(at) {
            return Some(());
        }
        let request = [&b"GET "[..], b"POST ", b"HEAD ", b"PUT ", b"DELETE ", b"OPTIONS ", b"PATCH ", b"CONNECT "]
            .iter()
            .any(|m| payload.starts_with(m));
        if request || payload.starts_with(b"HTTP/1.") {
            self.http(at, request);
        }
        Some(())
    }

    /// The options between the fixed header and the data. A length that does not fit ends them.
    fn tcp_options(&mut self, mut pos: usize, end: usize) -> Option<()> {
        while pos < end {
            let kind = self.u8(pos)?;
            if kind == 0 {
                break;
            }
            // no operation: one byte of padding
            if kind == 1 {
                pos += 1;
                continue;
            }
            let length = usize::from(self.u8(pos + 1)?);
            if length < 2 || pos + length > end {
                break;
            }
            let value = pos + 2;
            match (kind, length) {
                (2, 4) => self.field("Maximum segment size", self.u16(value)?, pos, pos + length),
                (3, 3) => self.field("Window scale", self.u8(value)?, pos, pos + length),
                (4, 2) => self.field("SACK permitted", "yes", pos, pos + length),
                (5, 10 | 18 | 26 | 34) => {
                    let blocks: Vec<String> = (value..pos + length)
                        .step_by(8)
                        .map_while(|b| Some(format!("{}-{}", self.u32(b)?, self.u32(b + 4)?)))
                        .collect();
                    self.field("SACK blocks", blocks.join(", "), pos, pos + length);
                }
                (8, 10) => {
                    self.field("Timestamp value", self.u32(value)?, pos + 2, pos + 6);
                    self.field("Timestamp echo reply", self.u32(value + 4)?, pos + 6, pos + 10);
                }
                _ => {}
            }
            pos += length;
        }
        Some(())
    }

    pub(super) fn udp(&mut self, at: usize) -> Option<()> {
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
            self.dns(at, Proto::Mdns)
        } else if on(53) {
            self.dns(at, Proto::Dns)
        } else if on(5355) {
            self.dns(at, Proto::Llmnr)
        } else if on(137) {
            self.nbns(at)
        } else if on(1900) {
            self.ssdp(at);
            Some(())
        } else if self.is_stun(at) {
            self.stun(at)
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

    pub(super) fn icmp(&mut self, at: usize) -> Option<()> {
        (self.d.transport, self.d.proto) = (Transport::Icmp, Proto::Icmp);
        self.d.info = "Truncated ICMP".into();
        self.layer("ICMP", at, self.f.len());
        let kind = self.u8(at)?;
        self.field("Type", kind, at, at + 1);
        let code = self.u8(at + 1)?;
        self.field("Code", code, at + 1, at + 2);
        self.field("Checksum", format!("0x{:04x}", self.u16(at + 2)?), at + 2, at + 4);
        self.d.problem = matches!(kind, 3 | 11);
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

    pub(super) fn echo(&mut self, at: usize) -> Option<()> {
        let id = self.u16(at)?;
        self.field("Identifier", id, at, at + 2);
        let seq = self.u16(at + 2)?;
        self.field("Sequence", seq, at + 2, at + 4);
        self.d.info = format!("{} id={id} seq={seq}", self.d.info);
        Some(())
    }

    pub(super) fn icmpv6(&mut self, at: usize) -> Option<()> {
        (self.d.transport, self.d.proto) = (Transport::Icmp, Proto::Icmpv6);
        self.d.info = "Truncated ICMPv6".into();
        self.layer("ICMPv6", at, self.f.len());
        let kind = self.u8(at)?;
        self.field("Type", kind, at, at + 1);
        let code = self.u8(at + 1)?;
        self.field("Code", code, at + 1, at + 2);
        self.field("Checksum", format!("0x{:04x}", self.u16(at + 2)?), at + 2, at + 4);
        self.d.problem = matches!(kind, 1..=4);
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
            133 => self.ndp_options(at + 8),
            134 => self.router_advertisement(at)?,
            135 | 136 => {
                let target = self.ip6(at + 8)?;
                self.field("Target address", target, at + 8, at + 24);
                self.d.info = format!("{} for {target}", self.d.info);
                self.ndp_options(at + 24);
            }
            _ => {}
        }
        Some(())
    }
}
