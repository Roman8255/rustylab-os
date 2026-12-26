//! ICMPv6 neighbor discovery: router advertisements and the options of its messages.
use super::{join, mac, Parser};

impl Parser<'_> {
    pub(super) fn router_advertisement(&mut self, at: usize) -> Option<()> {
        self.field("Hop limit", self.u8(at + 4)?, at + 4, at + 5);
        let flags = self.u8(at + 5)?;
        let set = [(0x80, "managed"), (0x40, "other configuration")].iter().filter(|f| flags & f.0 != 0);
        self.field("Flags", join(set.map(|f| f.1.to_string())), at + 5, at + 6);
        let lifetime = self.u16(at + 6)?;
        self.field("Router lifetime", format!("{lifetime} s"), at + 6, at + 8);
        self.bytes(at + 8, 8)?;
        self.ndp_options(at + 16);
        Some(())
    }

    /// Options are counted in units of eight bytes; a length of zero ends the list.
    pub(super) fn ndp_options(&mut self, mut pos: usize) {
        for _ in 0..16 {
            let (Some(kind), Some(units)) = (self.u8(pos), self.u8(pos + 1)) else { return };
            let size = usize::from(units) * 8;
            if size == 0 || self.bytes(pos, size).is_none() {
                return;
            }
            let end = pos + size;
            match kind {
                1 | 2 => {
                    let Some(address) = self.arr(pos + 2) else { return };
                    let name = if kind == 1 { "Source link-layer address" } else { "Target link-layer address" };
                    self.field(name, mac(address), pos, end);
                }
                3 if size >= 32 => {
                    let (Some(length), Some(prefix)) = (self.u8(pos + 2), self.ip6(pos + 16)) else { return };
                    self.field("Prefix", format!("{prefix}/{length}"), pos, end);
                    self.d.info = format!("{}, prefix {prefix}/{length}", self.d.info);
                }
                5 => {
                    let Some(mtu) = self.u32(pos + 4) else { return };
                    self.field("MTU", mtu, pos, end);
                }
                25 => {
                    let count = (size.saturating_sub(8) / 16).min(8);
                    let servers: Vec<String> = (0..count).filter_map(|i| self.ip6(pos + 8 + i * 16)).map(|a| a.to_string()).collect();
                    self.field("DNS servers", join(servers), pos, end);
                }
                _ => {}
            }
            pos = end;
        }
    }
}
