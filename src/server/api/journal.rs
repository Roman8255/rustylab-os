//! The audit log and the device and line events: JSON lines with one rotation, below
//! `/etc/rustylab`. `GET /api/audit` gives the operations, `GET /api/timeline` everything,
//! newest first: `?days=N` (1 to 90, default 1), `&mac=`. Never a request's body.

use super::{lock, Answer};
use crate::server::http::{number, parse_query, Reply};
use crate::server::{history, Host, Shared};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(super) const AUDIT: &str = "etc/rustylab/audit.jsonl";
const EVENTS: &str = "etc/rustylab/events.jsonl";
/// One file grows to this; the one before it is kept too. Flash is small.
const FILE_BYTES: u64 = 128 << 10;
const KEEP_S: u64 = 90 * 86400;
const PAGE: usize = 200;
/// A board without a battery clock does not know the date after a start: nothing is dated then.
pub(super) const CLOCK_SET: u64 = 1_700_000_000;

static WRITING: Mutex<()> = Mutex::new(());

pub(super) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub(super) fn append(host: &Host, file: &str, entry: &Value) {
    if now() < CLOCK_SET {
        return;
    }
    let _one = lock(&WRITING);
    let path = host.root.join(file);
    let Some(folder) = path.parent() else { return };
    if std::fs::create_dir_all(folder).is_err() {
        return;
    }
    if std::fs::metadata(&path).is_ok_and(|m| m.len() >= FILE_BYTES) {
        let _ = std::fs::rename(&path, host.root.join(format!("{file}.1")));
    }
    let mut open = std::fs::OpenOptions::new();
    open.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    if let Ok(mut f) = open.open(&path) {
        let _ = f.write_all(format!("{entry}\n").as_bytes());
    }
}

fn read(host: &Host, file: &str) -> Vec<Value> {
    let mut all = Vec::new();
    for name in [format!("{file}.1"), file.to_string()] {
        let mut text = String::new();
        let Ok(f) = std::fs::File::open(host.root.join(name)) else { continue };
        if f.take(2 * FILE_BYTES).read_to_string(&mut text).is_ok() {
            all.extend(text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()));
        }
    }
    all
}

fn entry(category: &str, level: &str, text: &str, detail: &str, mac: &str) -> Value {
    json!({"ts": now(), "category": category, "level": level, "text": text, "detail": detail, "mac": mac})
}

/// What a POST means in the log. Only named, validated fields are kept.
fn told(path: &str, body: &Value) -> Option<(&'static str, &'static str)> {
    let word = |k: &str| body[k].as_str().unwrap_or("");
    Some(match path {
        "/api/action" => match word("name") {
            "reboot" => ("warn", "Router restart"),
            "wan" => ("warn", "Internet reconnect"),
            "dns" => ("info", "DNS service restart"),
            "dhcp" => ("info", "DHCP service restart"),
            "snapshot" => ("info", "Backup archive written"),
            _ => return None,
        },
        "/api/pause" if body["pause"] == false => ("notice", "Device resumed"),
        "/api/pause" => ("notice", "Device paused"),
        "/api/docker" | "/api/docker/action" => ("notice", "Container action"),
        "/api/service" => ("notice", "Service restart"),
        "/api/cron" => ("notice", "Scheduled tasks changed"),
        "/api/snapshots" => ("info", "Restore point taken"),
        "/api/snapshots/restore" => ("warn", "Restore point restored"),
        "/api/tokens" if word("action") == "revoke" => ("warn", "API token revoked"),
        "/api/tokens" if word("action") == "create" => ("notice", "API token created"),
        "/api/tokens" => ("notice", "MCP access switched"),
        "/api/setup" => ("warn", "Router setup changed"),
        "/api/safety/keep" => ("notice", "Network change kept"),
        "/api/safety/revert" => ("warn", "Network change reverted"),
        "/api/traffic" | "/api/speedtest" | "/api/safety/dismiss" | "/api/updates" => return None,
        _ => ("notice", "Settings changed"),
    })
}

/// Called for every POST of the console once it was answered.
pub(in crate::server) fn audit(sh: &Shared, path: &str, body: &Value, from: IpAddr, done: bool) {
    let Some((level, text)) = told(path, body) else { return };
    let plain = |k: &str| {
        let v = body[k].as_str().unwrap_or("");
        let fine = v.len() <= 64 && v.chars().all(|c| c.is_ascii_alphanumeric() || " _.:-".contains(c));
        if fine { v.to_string() } else { String::new() }
    };
    let mut detail: Vec<String> = ["action", "name", "file"].iter().map(|k| plain(k)).filter(|v| !v.is_empty()).collect();
    detail.push(from.to_canonical().to_string());
    if !done {
        detail.push("not done".into());
    }
    let level = if done { level } else { "info" };
    append(&sh.host, AUDIT, &entry("operation", level, text, &detail.join(" · "), &plain("mac")));
}

/// What was seen at the last look.
#[derive(Default)]
struct Seen {
    started: bool,
    leases: BTreeMap<String, (String, String)>,
    link: Option<bool>,
}

fn look(seen: &mut Seen, leases: &[(String, String, String)], link: Option<bool>) -> Vec<Value> {
    let mut out = Vec::new();
    let new: BTreeMap<String, (String, String)> = leases.iter().map(|(mac, ip, name)| (mac.to_uppercase(), (ip.clone(), name.clone()))).collect();
    if seen.started {
        for (mac, (ip, name)) in &new {
            let who = if name.is_empty() || name == "*" { mac } else { name };
            match seen.leases.get(mac) {
                None => out.push(entry("device", "info", "Device got an address", &format!("{who} · {ip}"), mac)),
                Some((old, _)) if old != ip => out.push(entry("address", "info", "Device changed its address", &format!("{who} · {old} → {ip}"), mac)),
                _ => {}
            }
        }
        for (mac, (ip, name)) in seen.leases.iter().filter(|(m, _)| !new.contains_key(*m)) {
            let who = if name.is_empty() || name == "*" { mac } else { name };
            out.push(entry("device", "info", "Address lease ended", &format!("{who} · {ip}"), mac));
        }
        match (seen.link, link) {
            (Some(true), Some(false)) => out.push(entry("wan", "warn", "Internet link down", "", "")),
            (Some(false), Some(true)) => out.push(entry("wan", "notice", "Internet link back", "", "")),
            _ => {}
        }
    }
    (seen.started, seen.leases, seen.link) = (true, new, link.or(seen.link));
    out
}

/// Notes leases that come and go and the line going down.
pub(in crate::server) fn watch(sh: &Arc<Shared>) {
    let mut seen = Seen::default();
    append(&sh.host, EVENTS, &entry("system", "info", "Agent started", "", ""));
    loop {
        std::thread::sleep(Duration::from_secs(10));
        let leases = sh.host.read("/tmp/dhcp.leases").map(|t| crate::openwrt::parse_leases(&t));
        // without the list nothing is concluded
        let Some(leases) = leases else { continue };
        let leases: Vec<_> = leases.into_iter().map(|l| (l.mac, l.ip, l.hostname)).collect();
        for e in look(&mut seen, &leases, history::link(&sh.host)) {
            append(&sh.host, EVENTS, &e);
        }
    }
}

fn page(host: &Host, files: &[&str], query: &str) -> Result<Value, (u16, String)> {
    let q = parse_query(query).ok_or((400, "bad query".to_string()))?;
    let days: u64 = number(&q, "days")?.unwrap_or(1);
    let since = now().saturating_sub((days.clamp(1, 90) * 86400).min(KEEP_S));
    let mac = q.get("mac").map(|m| m.to_uppercase()).unwrap_or_default();
    let mut all: Vec<Value> = files.iter().flat_map(|f| read(host, f)).filter(|e| e["ts"].as_u64().unwrap_or(0) >= since && (mac.is_empty() || e["mac"] == mac.as_str())).collect();
    all.sort_by_key(|e| std::cmp::Reverse(e["ts"].as_u64()));
    let cut = all.len() > PAGE;
    all.truncate(PAGE);
    Ok(json!({"available": true, "now": now(), "entries": all, "cut": cut}))
}

pub(super) fn get(sh: &Shared, path: &str, query: &str) -> Option<Answer> {
    let files: &[&str] = match path {
        "/api/audit" => &[AUDIT],
        "/api/timeline" => &[AUDIT, EVENTS],
        _ => return None,
    };
    Some(page(&sh.host, files, query).map(Reply::json))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::server::testkit::{host, Rec};

    #[test]
    fn leases_and_the_line_become_events() {
        let mut seen = Seen::default();
        let lease = |ip: &str| vec![("02:00:00:00:00:01".to_string(), ip.to_string(), "tablet".to_string())];
        assert!(look(&mut seen, &lease("192.0.2.5"), Some(true)).is_empty());
        let moved = look(&mut seen, &lease("192.0.2.6"), Some(false));
        assert_eq!(moved.len(), 2);
        assert_eq!(moved[0]["category"], "address");
        assert_eq!(moved[1]["category"], "wan");
        assert_eq!(look(&mut seen, &[], None)[0]["text"], "Address lease ended");
    }

    #[test]
    fn the_log_rotates_and_never_holds_a_body() {
        let h = host("journal", Box::new(Rec(Default::default())), Default::default());
        for i in 0..1500 {
            append(&h, AUDIT, &entry("operation", "info", "Settings changed", &"x".repeat(100), &i.to_string()));
        }
        assert!(h.root.join(format!("{AUDIT}.1")).exists());
        assert!(std::fs::metadata(h.root.join(AUDIT)).unwrap().len() < FILE_BYTES + 512);
        let v = page(&h, &[AUDIT], "days=1").unwrap();
        assert_eq!(v["entries"].as_array().unwrap().len(), PAGE);
        assert_eq!(v["cut"], true);
        assert_eq!(page(&h, &[AUDIT], "mac=1499").unwrap()["entries"].as_array().unwrap().len(), 1);
        assert!(told("/api/tokens", &json!({"action": "create"})).is_some());
        assert!(told("/api/traffic", &json!({})).is_none());
    }
}
