//! QUIC.
use super::{hex, Parser};
use crate::traffic::Proto;

impl Parser<'_> {
    /// Only long headers are recognised; nothing is decrypted.
    pub(super) fn quic(&mut self, at: usize) -> Option<()> {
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
}
