//! DNS, mDNS and LLMNR.
use super::{clean, join, Parser, MAX_NAME, MAX_TEXT};
use crate::traffic::Proto;
use std::net::IpAddr;

impl Parser<'_> {
    /// `proto` is `Dns`, `Mdns` or `Llmnr`: the same message format.
    pub(super) fn dns(&mut self, at: usize, proto: Proto) -> Option<()> {
        self.d.proto = proto;
        let label = proto.label();
        self.d.info = format!("Truncated {label}");
        self.layer(label, at, self.f.len());
        let msg = self.rest(at);
        let id = self.u16(at)?;
        self.field("Transaction ID", format!("0x{id:04x}"), at, at + 2);
        let flags = self.u16(at + 2)?;
        let response = flags & 0x8000 != 0;
        self.field("Flags", format!("0x{flags:04x} ({})", if response { "response" } else { "query" }), at + 2, at + 4);
        let bits = [(0x8000, "QR"), (0x0400, "AA"), (0x0200, "TC"), (0x0100, "RD"), (0x0080, "RA"), (0x0020, "AD")];
        self.field("Flag bits", join(bits.iter().filter(|b| flags & b.0 != 0).map(|b| b.1.to_string())), at + 2, at + 4);
        let rcode = flags & 0x000f;
        if response {
            self.field("Reply code", format!("{} ({rcode})", rcode_name(rcode)), at + 3, at + 4);
        }
        let questions = self.u16(at + 4)?;
        self.field("Questions", questions, at + 4, at + 6);
        let answers = self.u16(at + 6)?;
        self.field("Answers", answers, at + 6, at + 8);
        let authority = self.u16(at + 8)?;
        self.field("Authority records", authority, at + 8, at + 10);
        let additional = self.u16(at + 10)?;
        self.field("Additional records", additional, at + 10, at + 12);
        let kind_of = if response { "Response" } else { "Query" };
        self.d.info = kind_of.into();
        if response && rcode != 0 {
            self.d.problem = true;
            self.d.info = match rcode {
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
                if proto == Proto::Dns && !name.is_empty() {
                    self.d.server_name = Some(name);
                }
            }
        }
        // (alias, name originally asked for) along CNAME chains.
        let mut aliases: Vec<(String, String)> = Vec::new();
        let mut shown = 0;
        for (section, count) in [("Answer", answers.min(64)), ("Authority", authority.min(16)), ("Additional", additional.min(16))] {
            let answer = section == "Answer";
            for _ in 0..count {
                let (owner, next) = dns_name(msg, pos)?;
                let kind = self.u16(at + next)?;
                let size = usize::from(self.u16(at + next + 8)?);
                let data = next + 10;
                self.bytes(at + data, size)?;
                let (start, end) = (at + pos, at + data + size);
                pos = data + size;
                if kind == 41 {
                    // EDNS: the class is the payload size the sender can take.
                    let udp = self.u16(at + next + 2)?;
                    self.field(section, format!("OPT: UDP payload size {udp}"), start, end);
                    continue;
                }
                let (value, address, target) = self.record(msg, at, kind, data, size)?;
                let owner_shown = if owner.is_empty() { "." } else { owner.as_str() };
                self.field(section, format!("{owner_shown}: {value}"), start, end);
                // Only answers name hosts: the other sections are hints about something else.
                if !answer {
                    continue;
                }
                let asked = aliases.iter().find(|(a, _)| *a == owner).map(|(_, n)| n.clone()).unwrap_or_else(|| owner.clone());
                if let Some(ip) = address {
                    self.field("Address", ip, at + data, end);
                    if response && proto != Proto::Llmnr && !asked.is_empty() {
                        self.d.names.push((ip, asked.clone()));
                    }
                }
                if let Some(target) = target {
                    self.field("Target", &target, at + data, end);
                    if kind == 5 {
                        aliases.push((target, asked));
                    }
                }
                if response && shown < 3 {
                    self.d.info = format!("{}{} {value}", self.d.info, if shown == 0 { ":" } else { "," });
                    shown += 1;
                }
            }
        }
        Some(())
    }

    /// The data of one record: what to show, the address of A/AAAA, the name pointed at.
    fn record(&self, msg: &[u8], at: usize, kind: u16, data: usize, size: usize) -> Option<(String, Option<IpAddr>, Option<String>)> {
        let name = |pos: usize| dns_name(msg, pos);
        Some(match (kind, size) {
            (1, 4) => {
                let ip = IpAddr::from(self.ip4(at + data)?);
                (ip.to_string(), Some(ip), None)
            }
            (28, 16) => {
                let ip = IpAddr::from(self.ip6(at + data)?);
                (ip.to_string(), Some(ip), None)
            }
            (2 | 5 | 12, _) => {
                let target = name(data)?.0;
                (format!("{} {target}", dns_type(kind)), None, Some(target))
            }
            (15, 3..) => {
                let target = name(data + 2)?.0;
                (format!("MX {} {target}", self.u16(at + data)?), None, Some(target))
            }
            (16, _) => {
                // a list of length-prefixed strings
                let mut texts = Vec::new();
                let mut rest = self.bytes(at + data, size)?;
                while let Some((&n, tail)) = rest.split_first() {
                    let Some((text, tail)) = tail.split_at_checked(usize::from(n)) else { break };
                    texts.push(clean(text, MAX_TEXT));
                    rest = tail;
                    if texts.len() == 16 {
                        break;
                    }
                }
                (format!("TXT {}", join(texts)), None, None)
            }
            (33, 7..) => {
                let target = name(data + 6)?.0;
                let (priority, weight, port) = (self.u16(at + data)?, self.u16(at + data + 2)?, self.u16(at + data + 4)?);
                (format!("SRV {priority} {weight} {port} {target}"), None, Some(target))
            }
            (6, _) => {
                let (primary, next) = name(data)?;
                let (mailbox, next) = name(next)?;
                (format!("SOA {primary} {mailbox} serial {}", self.u32(at + next)?), None, None)
            }
            (64 | 65, 3..) => (self.service(msg, at, kind, data, size)?, None, None),
            _ => (format!("{} record", dns_type(kind)), None, None),
        })
    }

    /// SVCB and HTTPS: priority, target and parameters.
    fn service(&self, msg: &[u8], at: usize, kind: u16, data: usize, size: usize) -> Option<String> {
        let priority = self.u16(at + data)?;
        let (target, mut pos) = dns_name(msg, data + 2)?;
        let target = if target.is_empty() { ".".to_string() } else { target };
        let mut out = format!("{} {priority} {target}", dns_type(kind));
        for _ in 0..8 {
            if pos + 4 > data + size {
                break;
            }
            let (key, n) = (self.u16(at + pos)?, usize::from(self.u16(at + pos + 2)?));
            let value = self.bytes(at + pos + 4, n)?;
            let param = match key {
                1 => {
                    let mut protocols = Vec::new();
                    let mut rest = value;
                    while let Some((&n, tail)) = rest.split_first() {
                        let Some((p, tail)) = tail.split_at_checked(usize::from(n)) else { break };
                        protocols.push(clean(p, 16));
                        rest = tail;
                        if protocols.len() == 8 {
                            break;
                        }
                    }
                    format!("alpn={}", protocols.join("|"))
                }
                3 => format!("port={}", self.u16(at + pos + 4)?),
                4 => format!("ipv4hint={}", self.ip4(at + pos + 4)?),
                5 => "ech".to_string(),
                6 => format!("ipv6hint={}", self.ip6(at + pos + 4)?),
                k => format!("key{k}"),
            };
            if out.len() + param.len() < 400 {
                out.push(' ');
                out.push_str(&param);
            }
            pos += 4 + n;
        }
        Some(out)
    }
}

fn rcode_name(code: u16) -> &'static str {
    match code {
        0 => "No error",
        1 => "Format error",
        2 => "Server failure",
        3 => "NXDOMAIN",
        4 => "Not implemented",
        5 => "Refused",
        _ => "Error",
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
        41 => "OPT".into(),
        43 => "DS".into(),
        46 => "RRSIG".into(),
        47 => "NSEC".into(),
        48 => "DNSKEY".into(),
        64 => "SVCB".into(),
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
