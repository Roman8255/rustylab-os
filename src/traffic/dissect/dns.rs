//! DNS and mDNS.
use super::{clean, Parser, MAX_NAME};
use crate::traffic::Proto;
use std::net::IpAddr;

impl Parser<'_> {
    pub(super) fn dns(&mut self, at: usize, multicast: bool) -> Option<()> {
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
mod tests {
    use super::*;

    #[test]
    fn pointer_loops_end() {
        assert_eq!(dns_name(&[0xc0, 0], 0), None);
        assert_eq!(dns_name(&[1, b'a', 0xc0, 0], 0), None);
        assert_eq!(dns_name(&[0xc0, 2, 0xc0, 0], 0), None);
    }
}
