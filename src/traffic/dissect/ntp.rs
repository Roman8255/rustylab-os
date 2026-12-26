//! NTP.
use super::Parser;
use crate::traffic::Proto;

impl Parser<'_> {
    pub(super) fn ntp(&mut self, at: usize) -> Option<()> {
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
}
