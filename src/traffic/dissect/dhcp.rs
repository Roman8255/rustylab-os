//! DHCP and BOOTP.
use super::{clean, hex, join, mac, Parser, MAX_TEXT};
use crate::traffic::Proto;
use std::net::Ipv4Addr;

fn addresses(value: &[u8]) -> String {
    join(value.chunks_exact(4).filter_map(|c| <[u8; 4]>::try_from(c).ok()).map(|a| Ipv4Addr::from(a).to_string()))
}

impl Parser<'_> {
    pub(super) fn dhcp(&mut self, at: usize) -> Option<()> {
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
            let text = |v: &[u8]| clean(v, MAX_TEXT);
            let seconds = |v: &[u8]| <[u8; 4]>::try_from(v).ok().map(|b| format!("{} s", u32::from_be_bytes(b)));
            let (name, shown) = match (code, value) {
                (53, [t]) => {
                    let name = match t { 1 => "Discover", 2 => "Offer", 3 => "Request", 4 => "Decline", 5 => "ACK", 6 => "NAK", 7 => "Release", 8 => "Inform", _ => "Unknown" };
                    kind = Some(name);
                    ("Message type", Some(name.to_string()))
                }
                (12, _) => {
                    host = Some(clean(value, 63));
                    ("Host name", host.clone())
                }
                (1, &[a, b, c, d]) => ("Subnet mask", Some(Ipv4Addr::new(a, b, c, d).to_string())),
                (3, _) => ("Router", Some(addresses(value))),
                (6, _) => ("DNS servers", Some(addresses(value))),
                (15, _) => ("Domain name", Some(text(value))),
                (28, &[a, b, c, d]) => ("Broadcast address", Some(Ipv4Addr::new(a, b, c, d).to_string())),
                (42, _) => ("NTP servers", Some(addresses(value))),
                (50, &[a, b, c, d]) => ("Requested address", Some(Ipv4Addr::new(a, b, c, d).to_string())),
                (51, _) => ("Lease time", seconds(value)),
                (54, &[a, b, c, d]) => ("Server", Some(Ipv4Addr::new(a, b, c, d).to_string())),
                (55, _) => ("Parameter request list", Some(join(value.iter().map(u8::to_string)))),
                (56, _) => ("Server message", Some(text(value))),
                (58, _) => ("Renewal time", seconds(value)),
                (59, _) => ("Rebinding time", seconds(value)),
                (60, _) => ("Vendor class", Some(text(value))),
                (61, _) => ("Client identifier", Some(hex(value))),
                (66, _) => ("TFTP server name", Some(text(value))),
                (67, _) => ("Boot file name", Some(text(value))),
                // flags and two result codes come before the name
                (81, [_, _, _, name @ ..]) => ("Client FQDN", Some(text(name))),
                _ => ("", None),
            };
            if let Some(shown) = shown {
                self.field(name, shown, pos, end);
            }
            pos = end;
        }
        let kind = kind.unwrap_or("message");
        self.d.problem = matches!(kind, "NAK" | "Decline");
        self.d.info = format!("DHCP {kind} for {client}");
        if let Some(h) = host {
            self.d.info = format!("{} ({h})", self.d.info);
        }
        if !yours.is_unspecified() {
            self.d.info = format!("{}: {yours}", self.d.info);
        }
        Some(())
    }
}
