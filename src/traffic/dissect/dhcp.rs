//! DHCP and BOOTP.
use super::{clean, mac, Parser};
use crate::traffic::Proto;
use std::net::Ipv4Addr;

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
}
