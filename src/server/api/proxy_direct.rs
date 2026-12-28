//! What leaves the home past the proxy core, counted from the kernel's connection table.
//!
//! A connection counts when it starts at a device of the home and leaves it, and the core does
//! not list it. Over IPv4 the router must have translated its address (the router's own
//! connections are not translated). What the core carries is never counted twice: it is told
//! apart by the device's address and port, also after the core has forgotten it.

use crate::traffic::flows::is_home;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// A device's address and port.
pub type End = (IpAddr, u16);

struct Entry {
    id: String,
    client: End,
    up: u64,
    down: u64,
}

/// Fake addresses the core answers names with.
fn fake(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(a) if a.octets()[0] == 198 && (a.octets()[1] & 0xfe) == 18)
}

fn leaves(ip: IpAddr, lan6: &[Ipv6Addr]) -> bool {
    let special = match ip {
        IpAddr::V4(a) => a.is_multicast() || a == Ipv4Addr::BROADCAST,
        IpAddr::V6(a) => a.is_multicast(),
    };
    !special && !fake(ip) && !is_home(ip, lan6)
}

/// One line of `/proc/net/nf_conntrack`. `Err`: a connection that counts, without byte counters.
fn entry(line: &str, lan6: &[Ipv6Addr]) -> Result<Option<Entry>, ()> {
    let mut words = line.split_whitespace();
    let family = words.next().unwrap_or("");
    let proto = words.nth(1).unwrap_or("");
    if !matches!(family, "ipv4" | "ipv6") || !matches!(proto, "tcp" | "udp") {
        return Ok(None);
    }
    // the original direction first, then the reply
    let (mut src, mut dst, mut sport, mut dport, mut bytes) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (key, value) in words.filter_map(|w| w.split_once('=')) {
        match key {
            "src" => src.extend(value.parse::<IpAddr>().ok()),
            "dst" => dst.extend(value.parse::<IpAddr>().ok()),
            "sport" => sport.extend(value.parse::<u16>().ok()),
            "dport" => dport.extend(value.parse::<u16>().ok()),
            "bytes" => bytes.extend(value.parse::<u64>().ok()),
            _ => {}
        }
    }
    let (Some(&from), Some(&to), Some(&back), Some(&port), Some(&other)) = (src.first(), dst.first(), dst.get(1), sport.first(), dport.first()) else { return Ok(None) };
    let translated = from.is_ipv6() || back != from;
    if !is_home(from, lan6) || !leaves(to, lan6) || !translated {
        return Ok(None);
    }
    let (Some(&up), Some(&down)) = (bytes.first(), bytes.get(1)) else { return Err(()) };
    Ok(Some(Entry { id: format!("{proto} {from} {port} {to} {other}"), client: (from, port), up, down }))
}

/// One connection's bytes since the last look.
#[derive(Debug, PartialEq)]
pub struct Delta {
    pub client: IpAddr,
    pub up: u64,
    pub down: u64,
    pub new: bool,
}

#[derive(Default)]
pub struct Direct {
    looked: bool,
    seen: HashMap<String, (u64, u64)>,
    /// Entries the core has listed at least once.
    core: HashSet<String>,
}

impl Direct {
    /// `None`: not measured (no table, or it has no byte counters). The first look only
    /// remembers the counters.
    pub fn take(&mut self, table: Option<&str>, carried: &HashSet<End>, lan6: &[Ipv6Addr]) -> Option<Vec<Delta>> {
        let entries: Option<Vec<Entry>> = table.and_then(|t| t.lines().map(|l| entry(l, lan6)).filter_map(Result::transpose).collect::<Result<_, _>>().ok());
        let Some(entries) = entries else {
            *self = Direct::default();
            return None;
        };
        let baseline = !std::mem::replace(&mut self.looked, true);
        let (mut out, mut open) = (Vec::new(), HashSet::new());
        for e in entries {
            open.insert(e.id.clone());
            if carried.contains(&e.client) {
                self.core.insert(e.id.clone());
            }
            let before = self.seen.insert(e.id.clone(), (e.up, e.down));
            if self.core.contains(&e.id) {
                continue;
            }
            let (up, down) = match before {
                Some((u, d)) if e.up >= u && e.down >= d => (e.up - u, e.down - d),
                Some(_) => (0, 0),
                None if baseline => (0, 0),
                None => (e.up, e.down),
            };
            let new = before.is_none() && !baseline;
            if up + down > 0 || new {
                out.push(Delta { client: e.client.0, up, down, new });
            }
        }
        self.seen.retain(|id, _| open.contains(id));
        self.core.retain(|id| open.contains(id));
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(src: &str, sport: u16, dst: &str, back: &str, up: u64) -> String {
        format!("ipv4     2 tcp      6 100 ESTABLISHED src={src} dst={dst} sport={sport} dport=443 packets=1 bytes={up} src={dst} dst={back} sport=443 dport={sport} packets=1 bytes={up}0\n")
    }

    #[test]
    fn only_what_the_core_does_not_carry_counts_and_only_once() {
        let table = |up: u64| [
            line("192.168.8.2", 1000, "203.0.113.9", "198.51.100.1", up),
            line("192.168.8.2", 1001, "203.0.113.9", "198.51.100.1", up),
            // the router's own, the home itself, a fake address
            line("198.51.100.1", 1002, "203.0.113.9", "198.51.100.1", up),
            line("192.168.8.2", 1003, "192.168.8.1", "192.168.8.2", up),
            line("192.168.8.2", 1004, "198.18.0.7", "198.51.100.1", up),
        ].concat();
        let core = HashSet::from([("192.168.8.2".parse().unwrap(), 1001)]);
        let mut d = Direct::default();
        assert_eq!(d.take(Some(&table(100)), &core, &[]), Some(vec![]));
        // the core has forgotten 1001 by now
        let got = d.take(Some(&table(300)), &HashSet::new(), &[]).unwrap();
        assert_eq!(got, [Delta { client: "192.168.8.2".parse().unwrap(), up: 200, down: 2000, new: false }]);
        // without counters nothing is measured
        assert_eq!(d.take(Some("ipv4 2 tcp 6 1 src=192.168.8.2 dst=203.0.113.9 sport=1 dport=2 src=203.0.113.9 dst=198.51.100.1 sport=2 dport=1\n"), &core, &[]), None);
        assert_eq!(d.take(None, &core, &[]), None);
    }
}
