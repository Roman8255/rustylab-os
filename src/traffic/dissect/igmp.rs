//! IGMP: which multicast groups a device joins and leaves.
use super::Parser;
use crate::traffic::Proto;

impl Parser<'_> {
    pub(super) fn igmp(&mut self, at: usize) -> Option<()> {
        self.d.proto = Proto::Igmp;
        self.d.info = "Truncated IGMP".into();
        self.layer("IGMP", at, self.f.len());
        let kind = self.u8(at)?;
        let what = match kind {
            0x11 => "Membership query",
            0x12 => "Membership report (version 1)",
            0x16 => "Membership report (version 2)",
            0x17 => "Leave group",
            0x22 => "Membership report (version 3)",
            _ => "IGMP message",
        };
        self.field("Type", format!("{what} (0x{kind:02x})"), at, at + 1);
        self.field("Checksum", format!("0x{:04x}", self.u16(at + 2)?), at + 2, at + 4);
        self.d.info = what.into();
        if kind != 0x22 {
            let group = self.ip4(at + 4)?;
            self.field("Group address", group, at + 4, at + 8);
            if !group.is_unspecified() {
                self.d.info = format!("{what} {group}");
            }
            return Some(());
        }
        let records = self.u16(at + 6)?;
        self.field("Group records", records, at + 6, at + 8);
        let mut pos = at + 8;
        for _ in 0..records.min(16) {
            let mode = self.u8(pos)?;
            let aux = usize::from(self.u8(pos + 1)?);
            let sources = usize::from(self.u16(pos + 2)?);
            let group = self.ip4(pos + 4)?;
            // "Exclude nothing" is how a join looks, "include nothing" how a leave looks.
            let action = match (mode, sources) {
                (2 | 4, 0) => "join",
                (1 | 3, 0) => "leave",
                _ => "update",
            };
            let size = 8 + 4 * sources + 4 * aux;
            self.field("Group address", group, pos + 4, pos + 8);
            self.field("Action", action, pos, pos + 1);
            self.d.info = format!("{}, {action} {group}", self.d.info);
            if self.d.info.len() > 200 {
                break;
            }
            pos += size;
        }
        Some(())
    }
}
