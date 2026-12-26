//! NetBIOS name service (what old Windows and NAS boxes shout around).
use super::{Parser, clean};
use crate::traffic::Proto;

impl Parser<'_> {
    pub(super) fn nbns(&mut self, at: usize) -> Option<()> {
        self.d.proto = Proto::Nbns;
        self.d.info = "Truncated NBNS".into();
        self.layer("NBNS", at, self.f.len());
        let id = self.u16(at)?;
        self.field("Transaction ID", format!("0x{id:04x}"), at, at + 2);
        let flags = self.u16(at + 2)?;
        let response = flags & 0x8000 != 0;
        self.field("Flags", format!("0x{flags:04x} ({})", if response { "response" } else { "query" }), at + 2, at + 4);
        let questions = self.u16(at + 4)?;
        let answers = self.u16(at + 6)?;
        self.bytes(at, 12)?;
        self.d.problem = response && flags & 0x000f != 0;
        self.d.info = if response { "Response".into() } else { "Query".into() };
        if questions == 0 && answers == 0 {
            return Some(());
        }
        // Only the first name: a question, or the owner of the first answer.
        let mut pos = at + 12;
        let name = self.netbios_name(pos)?;
        self.field("Name", &name, pos, pos + 34);
        pos += 34;
        let kind = self.u16(pos)?;
        let what = match kind {
            0x20 => "NB",
            0x21 => "NBSTAT",
            _ => "record",
        };
        self.field("Type", format!("{what} ({kind})"), pos, pos + 2);
        self.d.info = format!("{} {what} {name}", self.d.info);
        // type, class, TTL, data length, flags, address
        if questions == 0 && kind == 0x20 && self.u16(pos + 8)? >= 6 {
            let address = self.ip4(pos + 12)?;
            self.field("Address", address, pos + 12, pos + 16);
            self.d.info = format!("{}: {address}", self.d.info);
        }
        Some(())
    }

    /// 32 letters `A`..`P`, two for each of 15 name bytes and the suffix.
    fn netbios_name(&self, at: usize) -> Option<String> {
        if self.u8(at)? != 32 || self.u8(at + 33)? != 0 {
            return None;
        }
        let coded = self.bytes(at + 1, 32)?;
        let mut name = [0u8; 16];
        for (out, pair) in name.iter_mut().zip(coded.chunks_exact(2)) {
            let half = |i: usize| pair.get(i).and_then(|c| c.checked_sub(b'A')).filter(|h| *h < 16);
            *out = half(0)? << 4 | half(1)?;
        }
        let (text, suffix) = name.split_at(15);
        Some(format!("{}<{:02x}>", clean(text.trim_ascii_end(), 15), suffix.first()?))
    }
}
