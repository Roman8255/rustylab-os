//! How often the ad blocker answered for each device, from the query log of dnsmasq.
//!
//! Counting needs `logqueries` and `logfacility` of dnsmasq, so it is off until someone turns it
//! on. dnsmasq then writes (`--log-queries=extra`, client on every line)
//! `… dnsmasq[1]: 7 192.168.1.5/53211 /tmp/hosts/rustylab-adblock ads.example is 0.0.0.0`.
//! Only the IPv4 answer is counted: a device asks for both families, and one request must not
//! count twice. The log and the counts live in `/tmp`, so a restart of the router forgets them.

use super::dns::LOG;
use super::gateway::Section;
use crate::openwrt::parse_leases;
use crate::server::Host;
use serde_json::{json, Map, Value};
use std::io::{Read, Seek, SeekFrom};
use std::net::IpAddr;

const STATS: &str = "tmp/rustylab-adblock-stats.json";
/// Our own log is emptied above this: it lives in the memory of the router.
const CAP: u64 = 2 << 20;
/// The most read in one go.
const CHUNK: u64 = 4 << 20;
/// Devices remembered, and devices shown.
const KEPT: usize = 256;
const SHOWN: usize = 20;

/// Does dnsmasq write its queries where they are counted?
pub(super) fn logging(main: &Section) -> bool {
    main.get("logqueries") == "1" && main.get("logfacility").strip_prefix('/') == Some(LOG)
}

/// The settings to change (`uci` operation and argument) and whether the log is ours afterwards.
pub(super) fn switch(main: &Section, on: bool, own: bool) -> Result<(Vec<(&'static str, String)>, bool), String> {
    let at = format!("dhcp.{}", main.id);
    let unused = main.get("logqueries") != "1" && main.get("logfacility").is_empty();
    match (on, logging(main)) {
        (true, true) => Ok((Vec::new(), own)),
        (true, false) if unused => Ok((vec![("set", format!("{at}.logqueries=1")), ("set", format!("{at}.logfacility=/{LOG}"))], true)),
        // what someone else set up is not overwritten
        (true, false) => Err("dnsmasq already logs in another way. Turn that off first.".into()),
        // `own` stays: should this change be undone, the log must still be kept small
        (false, true) if own => Ok((vec![("delete", format!("{at}.logqueries")), ("delete", format!("{at}.logfacility"))], own)),
        (false, _) => Ok((Vec::new(), own)),
    }
}

fn load(h: &Host) -> Value {
    let text = h.try_read_bounded(&format!("/{STATS}"), 1 << 18).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn store(h: &Host, stats: &Value) {
    let file = h.root.join(STATS);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, stats.to_string());
}

/// Forgets the counts and begins behind what the log holds now.
pub(super) fn reset(h: &Host, now: u64) {
    let offset = std::fs::metadata(h.root.join(LOG)).map_or(0, |m| m.len());
    store(h, &json!({"since": now, "offset": offset, "devices": {}}));
}

/// The device that asked, for every blocked answer in these lines.
fn hits(text: &str) -> impl Iterator<Item = IpAddr> + '_ {
    text.lines().filter_map(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let at = words.iter().position(|w| w.ends_with("/rustylab-adblock"))?;
        if words.get(at + 3) != Some(&"0.0.0.0") {
            return None;
        }
        let (ip, _port) = words.get(at.checked_sub(1)?)?.rsplit_once('/')?;
        // the router's own questions are no device of the home
        ip.parse::<IpAddr>().ok().filter(|ip| !ip.is_loopback())
    })
}

/// (key, name, address) of a device: by its MAC address where the router knows it, so that
/// the IPv4 and IPv6 addresses of one device add up.
fn who(ip: &str, leases: &[crate::openwrt::Lease], neighbours: &str) -> (String, String, String) {
    let mac = leases.iter().find(|l| l.ip == ip).map(|l| l.mac.clone()).or_else(|| {
        let line = neighbours.lines().find(|l| l.split_whitespace().next() == Some(ip))?;
        line.split_whitespace().skip_while(|w| *w != "lladdr").nth(1).map(str::to_uppercase)
    });
    let lease = leases.iter().find(|l| Some(&l.mac) == mac.as_ref());
    let name = lease.map(|l| l.hostname.clone()).filter(|n| *n != ip).unwrap_or_default();
    let address = lease.map_or_else(|| ip.to_string(), |l| l.ip.clone());
    (mac.unwrap_or_else(|| ip.to_string()), name, address)
}

/// Empties the log in place: dnsmasq holds it open and only sees this one file.
pub(super) fn empty(h: &Host) -> bool {
    std::fs::OpenOptions::new().write(true).open(h.root.join(LOG)).and_then(|f| f.set_len(0)).is_ok()
}

/// Counts what is new in the log, and empties the log when it is ours and has grown large.
pub(super) fn count(h: &Host, counting: bool, own: bool, now: u64) {
    let Ok(mut log) = std::fs::File::open(h.root.join(LOG)) else { return };
    let Ok(len) = log.metadata().map(|m| m.len()) else { return };
    let mut stats = load(h);
    if counting && stats["since"].is_null() {
        stats = json!({"since": now, "offset": 0, "devices": {}});
    }
    let mut offset = stats["offset"].as_u64().unwrap_or(0);
    // emptied or started anew
    if len < offset {
        offset = 0;
    }
    if counting && len > offset {
        let mut bytes = Vec::new();
        if log.seek(SeekFrom::Start(offset)).is_err() || log.take(CHUNK).read_to_end(&mut bytes).is_err() {
            return;
        }
        // a line still being written waits for the next time
        let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        offset += whole as u64;
        let text = String::from_utf8_lossy(bytes.get(..whole).unwrap_or_default());
        let asked: Vec<IpAddr> = hits(&text).collect();
        if !asked.is_empty() {
            let leases = h.read("/tmp/dhcp.leases").map(|t| parse_leases(&t)).unwrap_or_default();
            let neighbours = h.runner.run("ip", &["neigh", "show"]).unwrap_or_default();
            let mut devices: Map<String, Value> = stats["devices"].as_object().cloned().unwrap_or_default();
            for ip in asked {
                let (key, name, address) = who(&ip.to_string(), &leases, &neighbours);
                if devices.len() >= KEPT && !devices.contains_key(&key) {
                    continue;
                }
                let d = devices.entry(key).or_insert_with(|| json!({"blocked": 0}));
                let n = d["blocked"].as_u64().unwrap_or(0) + 1;
                *d = json!({"name": name, "address": address, "blocked": n});
            }
            stats["devices"] = devices.into();
        }
    }
    if own && len > CAP && empty(h) {
        offset = 0;
    }
    if stats.is_object() && stats["offset"].as_u64() != Some(offset) {
        stats["offset"] = offset.into();
        store(h, &stats);
    }
}

/// (since, all blocked, the devices that asked most).
pub(super) fn summary(h: &Host) -> (Option<u64>, u64, Vec<Value>) {
    let stats = load(h);
    let mut devices: Vec<Value> = stats["devices"].as_object().into_iter().flat_map(|m| m.values().cloned()).collect();
    let total = devices.iter().filter_map(|d| d["blocked"].as_u64()).sum();
    devices.sort_by_key(|d| std::cmp::Reverse(d["blocked"].as_u64()));
    devices.truncate(SHOWN);
    (stats["since"].as_u64(), total, devices)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::server::testkit::host;
    use crate::server::Runner;
    use std::collections::HashMap;
    use std::io::Write;

    struct Router;

    impl Runner for Router {
        fn run(&self, cmd: &str, _: &[&str]) -> Result<String, String> {
            match cmd {
                "ip" => Ok("2001:db8::11 dev br-lan lladdr 02:4c:ab:00:00:0a STALE\n".into()),
                _ => Err("not found".into()),
            }
        }
    }

    fn line(client: &str, answer: &str) -> String {
        format!("Dec 29 09:00:18 dnsmasq[19]: 1 {client}/52078 /tmp/hosts/rustylab-adblock ads.example.com is {answer}\n")
    }

    fn write(h: &Host, text: &str) {
        std::fs::create_dir_all(h.root.join("tmp")).unwrap();
        std::fs::OpenOptions::new().create(true).append(true).open(h.root.join(LOG)).unwrap().write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn blocked_answers_are_counted_per_device() {
        let h = host("adblock-stats", Box::new(Router), Default::default());
        write(&h, "");
        reset(&h, 100);
        write(&h, &line("192.168.1.10", "0.0.0.0"));
        write(&h, &line("192.168.1.10", "::"));
        write(&h, &line("2001:db8::11", "0.0.0.0"));
        write(&h, &line("127.0.0.1", "0.0.0.0"));
        write(&h, &line("192.168.1.77", "0.0.0.0"));
        write(&h, "Dec 29 09:00:18 dnsmasq[19]: 2 192.168.1.77/1 query[A] ads.example.com from 192.168.1.77\n");
        // not finished yet
        let cut = line("192.168.1.77", "0.0.0.0");
        write(&h, &cut[..20]);
        count(&h, true, true, 200);
        count(&h, true, true, 205);
        let (since, total, devices) = summary(&h);
        assert_eq!((since, total), (Some(100), 3));
        // the IPv6 address belongs to the same device as the lease
        assert_eq!((devices[0]["name"].as_str(), devices[0]["address"].as_str(), devices[0]["blocked"].as_u64()), (Some("studio-mac"), Some("192.168.1.10"), Some(2)));
        assert_eq!((devices[1]["name"].as_str(), devices[1]["address"].as_str()), (Some(""), Some("192.168.1.77")));

        write(&h, &cut[20..]);
        count(&h, true, true, 210);
        assert_eq!(summary(&h).1, 4);

        // large and ours: emptied, and what comes afterwards is counted
        write(&h, &"x\n".repeat(CAP as usize / 2 + 1));
        count(&h, true, true, 220);
        assert_eq!(std::fs::metadata(h.root.join(LOG)).unwrap().len(), 0);
        write(&h, &line("192.168.1.10", "0.0.0.0"));
        count(&h, true, true, 230);
        assert_eq!(summary(&h).1, 5);
    }

    #[test]
    fn a_log_set_up_by_someone_else_is_left_alone() {
        let section = |options: &[(&str, &str)]| Section {
            id: "cfg1".into(),
            kind: "dnsmasq".into(),
            options: options.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
            lists: HashMap::new().into_iter().collect(),
        };
        let none = section(&[]);
        let (commands, own) = switch(&none, true, false).unwrap();
        assert_eq!((commands.len(), own, commands[1].1.as_str()), (2, true, "dhcp.cfg1.logfacility=/tmp/dnsmasq-queries.log"));
        let ours = section(&[("logqueries", "1"), ("logfacility", "/tmp/dnsmasq-queries.log")]);
        assert_eq!(switch(&ours, false, true).unwrap().0.len(), 2);
        assert!(switch(&ours, false, false).unwrap().0.is_empty(), "set up before us: stays");
        assert!(switch(&section(&[("logqueries", "1")]), true, false).is_err());
    }
}
