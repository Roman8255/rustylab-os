//! Ethernet, 802.1Q tags and ARP.
use super::{mac, Parser};
use crate::traffic::Proto;

impl Parser<'_> {
    pub(super) fn ethernet(&mut self) -> Option<()> {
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

    pub(super) fn arp(&mut self, at: usize) -> Option<()> {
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
}
