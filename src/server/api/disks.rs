//! Disks: what is there, SMART, spin-down (`hd-idle`), who woke a hard disk, Samba shares and
//!
//! A hard disk that sleeps is never woken to be looked at: its state comes from `hdparm -C`
//! and the counters in `/sys`, and SMART is only read while it spins.
//!
//! * `GET /api/disks`, `/api/disks/smart?disk=sda`, `/api/disks/wake`, `/api/disks/sleep`
//! * `POST /api/disks/sleep` `{enabled, idleMinutes}`
//! * `GET /api/disks/usage?root&path`, `POST` `{root, path, token}` (op `storage.scan` for a
//!   hard disk, target `root:path`), `POST /api/disks/usage/stop`
//! * `GET /api/samba`, `POST /api/samba` `{action, id, name, path, users, readOnly, guest, token}`
//!   (op `samba.write`, target `action:name` to create, else `action:id`), kept or taken back
//!   like every change of settings (`server::safety`)

use super::dirfd::{Dir, Kind};
use super::drive::{self, mount_of, mounts, Mount};
use super::safety::confirmed;
use super::{lock, unavailable, Answer};
use crate::server::host::{config_lock, log_line};
use crate::server::http::{parse_query, Reply};
use crate::server::{safety, Host, Shared};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsStr;
use std::net::IpAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SHORT: Duration = Duration::from_secs(5);
const SMART_TIME: Duration = Duration::from_secs(15);
const SMART_FRESH: u64 = 300;
const EVENTS: usize = 50;

#[derive(Default)]
pub(super) struct State {
    smart: Mutex<BTreeMap<String, Value>>,
    wake: Mutex<BTreeMap<String, Wake>>,
    scan: Arc<Scan>,
}

#[derive(Default)]
struct Scan {
    /// `root:path` of the scan that runs.
    running: Mutex<Option<String>>,
    stop: AtomicBool,
    files: AtomicU64,
    done: Mutex<VecDeque<(String, Value)>>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[derive(Debug)]
struct Disk {
    name: String,
    model: String,
    bytes: u64,
    rotational: bool,
}

/// The real disks of `/sys/block`.
fn disks(h: &Host) -> Vec<Disk> {
    let Ok(list) = std::fs::read_dir(h.root.join("sys/block")) else { return Vec::new() };
    let mut out: Vec<Disk> = list
        .flatten()
        .filter_map(|f| f.file_name().into_string().ok())
        .filter(|n| !["loop", "ram", "zram", "dm-", "mtd", "sr", "nbd", "md", "fd"].iter().any(|p| n.starts_with(p)) && n.chars().all(|c| c.is_ascii_alphanumeric()))
        .filter_map(|name| {
            let read = |f: &str| h.read(&format!("/sys/block/{name}/{f}")).unwrap_or_default().trim().to_string();
            let bytes = read("size").parse::<u64>().ok()?.saturating_mul(512);
            let (model, rotational) = (read("device/model"), read("queue/rotational") == "1");
            (bytes > 0).then_some(Disk { model, rotational, bytes, name })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// `/dev/sda1` and `/dev/nvme0n1p2` are parts of `sda` and `nvme0n1`.
fn part_of(device: &str, disk: &str) -> bool {
    let Some(rest) = device.strip_prefix("/dev/").and_then(|d| d.strip_prefix(disk)) else { return false };
    let number = if disk.ends_with(|c: char| c.is_ascii_digit()) { rest.strip_prefix('p') } else { Some(rest) };
    rest.is_empty() || number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn parse_power(out: &str) -> &'static str {
    let low = out.to_lowercase();
    if low.contains("active/idle") {
        "active"
    } else if low.contains("standby") || low.contains("sleeping") {
        "standby"
    } else {
        "unknown"
    }
}

fn power(h: &Host, disk: &str) -> &'static str {
    h.runner.run_limited("hdparm", &["-C", &format!("/dev/{disk}")], SHORT, 4096).map_or("unknown", |o| parse_power(&o))
}

/// Read and written bytes since start, from `/sys/block/<disk>/stat`: (reads, read bytes,
/// writes, written bytes).
fn counters(h: &Host, disk: &str) -> Option<[u64; 4]> {
    let text = h.read(&format!("/sys/block/{disk}/stat"))?;
    let f: Vec<u64> = text.split_whitespace().map_while(|x| x.parse().ok()).collect();
    Some([*f.first()?, f.get(2)?.saturating_mul(512), *f.get(4)?, f.get(6)?.saturating_mul(512)])
}

fn disk_list(h: &Host) -> Value {
    let mounted = mounts(h);
    let list: Vec<Value> = disks(h)
        .iter()
        .map(|d| {
            let places: Vec<Value> = mounted
                .iter()
                .filter(|m| part_of(&m.device, &d.name))
                .map(|m| {
                    let size = super::dirfd::space(&h.root.join(m.point.trim_start_matches('/')));
                    json!({"point": m.point, "fstype": m.fstype, "total": size.map(|s| s.0), "free": size.map(|s| s.1)})
                })
                .collect();
            let io = counters(h, &d.name);
            json!({"name": d.name, "model": d.model, "size": d.bytes, "rotational": d.rotational, "state": d.rotational.then(|| power(h, &d.name)),
                "mounts": places, "read": io.map(|c| c[1]), "written": io.map(|c| c[3])})
        })
        .collect();
    if list.is_empty() {
        unavailable("No disk was found on the router.")
    } else {
        json!({"available": true, "disks": list})
    }
}

/// The attribute table of an ATA disk or the health lines of an NVMe one.
pub(super) fn parse_smart(out: &str) -> Vec<Value> {
    let mut attrs = Vec::new();
    let (mut table, mut health) = (false, false);
    for line in out.lines().map(str::trim) {
        if line.starts_with("ID#") {
            table = true;
        } else if line.starts_with("SMART/Health Information") {
            health = true;
        } else if line.is_empty() {
            table = false;
        } else if attrs.len() >= 96 {
            break;
        } else if table {
            let f: Vec<&str> = line.split_whitespace().collect();
            if let (Some(id), Some(raw)) = (f.first().and_then(|x| x.parse::<u32>().ok()), f.get(9..).filter(|r| !r.is_empty())) {
                attrs.push(json!({"id": id, "name": f.get(1), "value": f.get(3), "worst": f.get(4), "thresh": f.get(5), "raw": raw.join(" "), "failed": f.get(8).is_some_and(|w| *w != "-")}));
            }
        } else if health {
            if let Some((k, v)) = line.split_once(':').filter(|(_, v)| !v.trim().is_empty()) {
                attrs.push(json!({"name": k.chars().take(48).collect::<String>(), "raw": v.trim().chars().take(64).collect::<String>(), "failed": false}));
            }
        }
    }
    attrs
}

fn smart(sh: &Shared, name: &str) -> Result<Value, (u16, String)> {
    let h = &sh.host;
    let disk = disks(h).into_iter().find(|d| d.name == name).ok_or((400, "no such disk".to_string()))?;
    // held while the disk is asked, so that two pages start one reading
    let mut kept = lock(&sh.api.disks.smart);
    let last = kept.get(name).cloned();
    let fresh = last.as_ref().is_some_and(|v| now().saturating_sub(v["readAt"].as_u64().unwrap_or(0)) < SMART_FRESH);
    let state = if disk.rotational { power(h, name) } else { "active" };
    if state != "active" || fresh {
        let mut v = last.unwrap_or_else(|| json!({"disk": name, "attrs": [], "readAt": null}));
        v["state"] = state.into();
        return Ok(v);
    }
    let dev = format!("/dev/{name}");
    let args: &[&str] = if disk.rotational { &["-n", "standby", "-A", &dev] } else { &["-A", &dev] };
    let out = h.runner.run_any("smartctl", args, SMART_TIME, 64 << 10).map_err(|e| (500, super::reason(&e, "SMART needs the program smartctl (package smartmontools).").to_string()))?;
    let attrs = parse_smart(&out);
    if attrs.is_empty() {
        return Err((500, "The disk told no SMART attributes.".into()));
    }
    let v = json!({"disk": name, "state": state, "attrs": attrs, "readAt": now()});
    kept.insert(name.to_string(), v.clone());
    Ok(v)
}

// ---- wake-ups

/// Watches one hard disk through its counters.
#[derive(Default)]
pub(super) struct Wake {
    last: Option<[u64; 4]>,
    awake: bool,
    /// Only assumed asleep after a long silence, the disk never said so.
    guessed: bool,
    quiet_since: u64,
    last_io: Option<u64>,
    state: &'static str,
    events: VecDeque<Value>,
}

impl Wake {
    /// One look at the counters at `at` (seconds); an event when the disk woke.
    pub(super) fn sample(&mut self, cur: [u64; 4], at: u64, power: &'static str) -> Option<Value> {
        self.state = power;
        let Some(prev) = self.last.replace(cur).filter(|p| p.iter().zip(&cur).all(|(a, b)| b >= a)) else {
            (self.awake, self.guessed, self.quiet_since) = (power != "standby", false, at);
            return None;
        };
        let quiet = at.saturating_sub(self.quiet_since);
        if cur[0] == prev[0] && cur[2] == prev[2] {
            if power == "active" {
                (self.awake, self.guessed, self.quiet_since) = (true, false, at);
            } else if !self.awake {
                self.guessed &= power != "standby";
            } else if power == "standby" && quiet > 90 {
                (self.awake, self.guessed) = (false, false);
            } else if power != "standby" && quiet > 20 * 60 {
                (self.awake, self.guessed) = (false, true);
            }
            return None;
        }
        (self.last_io, self.quiet_since) = (Some(at), at);
        if std::mem::replace(&mut self.awake, true) {
            return None;
        }
        let guessed = std::mem::take(&mut self.guessed);
        Some(json!({"at": at, "reads": cur[0] - prev[0], "writes": cur[2] - prev[2], "readBytes": cur[1].saturating_sub(prev[1]), "writeBytes": cur[3].saturating_sub(prev[3]), "guessed": guessed}))
    }
}

/// Names of programs with something open below one of the folders.
fn holders(h: &Host, folders: &[String]) -> Vec<String> {
    let Ok(list) = std::fs::read_dir(h.root.join("proc")) else { return Vec::new() };
    let mut found = std::collections::BTreeSet::new();
    let under = |p: std::io::Result<std::path::PathBuf>| p.is_ok_and(|p| folders.iter().any(|f| p.starts_with(f)));
    for e in list.flatten().filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit())).take(4096) {
        let busy = under(std::fs::read_link(e.path().join("cwd"))) || std::fs::read_dir(e.path().join("fd")).is_ok_and(|fds| fds.flatten().take(512).any(|fd| under(std::fs::read_link(fd.path()))));
        if busy {
            if let Ok(name) = std::fs::read_to_string(e.path().join("comm")) {
                found.insert(name.trim().chars().take(32).collect());
            }
        }
        if found.len() >= 8 {
            break;
        }
    }
    found.into_iter().collect()
}

fn look(sh: &Shared, hard: &[String], states: &BTreeMap<String, &'static str>) {
    for name in hard {
        let Some(cur) = counters(&sh.host, name) else { continue };
        let power = states.get(name).copied().unwrap_or("unknown");
        let event = lock(&sh.api.disks.wake).entry(name.clone()).or_default().sample(cur, now(), power);
        let Some(mut event) = event else { continue };
        let folders: Vec<String> = mounts(&sh.host).into_iter().filter(|m| part_of(&m.device, name)).map(|m| m.point).collect();
        event["holders"] = holders(&sh.host, &folders).into();
        event["ours"] = lock(&sh.api.disks.scan.running).is_some().into();
        let mut all = lock(&sh.api.disks.wake);
        let events = &mut all.entry(name.clone()).or_default().events;
        events.push_front(event);
        events.truncate(EVENTS);
    }
}

/// Runs for as long as the agent: the counters every 5 s, the disk's own state every half minute.
pub(in crate::server) fn watch(sh: &Arc<Shared>) {
    let mut states = BTreeMap::new();
    for round in 0u64.. {
        let hard: Vec<String> = disks(&sh.host).into_iter().filter(|d| d.rotational).map(|d| d.name).collect();
        if round % 6 == 0 {
            states = hard.iter().map(|d| (d.clone(), power(&sh.host, d))).collect();
        }
        look(sh, &hard, &states);
        std::thread::sleep(Duration::from_secs(5));
    }
}

fn wake_report(sh: &Shared) -> Value {
    let all = lock(&sh.api.disks.wake);
    let list: Vec<Value> = all.iter().map(|(n, w)| json!({"disk": n, "state": w.state, "lastIo": w.last_io, "events": w.events})).collect();
    json!({"available": true, "disks": list, "now": now()})
}

// ---- settings read with uci

/// `uci show <file>`: (section, kind, options).
fn uci_sections(h: &Host, file: &str) -> Result<Vec<(String, String, BTreeMap<String, String>)>, String> {
    let text = h.runner.run_limited("uci", &["-X", "show", file], SHORT, 1 << 18)?;
    let mut out: Vec<(String, String, BTreeMap<String, String>)> = Vec::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let Some(key) = key.strip_prefix(file).and_then(|k| k.strip_prefix('.')) else { continue };
        let value = value.trim().trim_matches('\'').replace("' '", " ");
        match key.split_once('.') {
            None => out.push((key.into(), value, BTreeMap::new())),
            Some((id, option)) => {
                if let Some(s) = out.iter_mut().find(|s| s.0 == id) {
                    s.2.insert(option.into(), value);
                }
            }
        }
    }
    Ok(out)
}

fn yes(v: Option<&String>) -> bool {
    v.is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("yes"))
}

fn sleep_config(h: &Host) -> Value {
    let Ok(sections) = uci_sections(h, "hd-idle") else { return unavailable("Disk sleep needs the package hd-idle on the router.") };
    let empty = BTreeMap::new();
    let o = sections.iter().find(|s| s.1 == "hd-idle").map_or(&empty, |s| &s.2);
    let number = o.get("idle_time_interval").and_then(|v| v.parse::<u64>().ok()).filter(|n| *n > 0);
    let minutes = number.map(|n| match o.get("idle_time_unit").map(String::as_str) {
        Some("hours") => n.saturating_mul(60),
        Some("seconds") => n.div_ceil(60),
        _ => n,
    });
    let running = h.runner.run_limited("pidof", &["hd-idle"], SHORT, 4096).is_ok_and(|o| !o.trim().is_empty());
    json!({"available": true, "enabled": yes(o.get("enabled")), "idleMinutes": minutes, "disk": o.get("disk"), "running": running})
}

fn set_sleep(h: &Host, body: &Value) -> Result<(), String> {
    let enabled = body["enabled"].as_bool().ok_or("bad request")?;
    let minutes = body["idleMinutes"].as_u64().filter(|m| (1..=240).contains(m)).ok_or("the idle time is 1 to 240 minutes")?;
    let _config = config_lock();
    safety::check_free(h)?;
    let run = |args: &[&str]| h.runner.run_limited("uci", args, SHORT, 1 << 18).map_err(|_| "the setting was not saved".to_string());
    if !run(&["changes", "hd-idle"])?.trim().is_empty() {
        return Err("there are unsaved changes of hd-idle".into());
    }
    let id = uci_sections(h, "hd-idle")?.into_iter().find(|s| s.1 == "hd-idle").map(|s| s.0).ok_or("hd-idle has no settings section")?;
    let save = || -> Result<(), String> {
        for (k, v) in [("enabled", u64::from(enabled).to_string()), ("idle_time_unit", "minutes".into()), ("idle_time_interval", minutes.to_string())] {
            run(&["set", &format!("hd-idle.{id}.{k}={v}")])?;
        }
        run(&["commit", "hd-idle"]).map(drop)
    };
    save().inspect_err(|_| {
        let _ = run(&["revert", "hd-idle"]);
    })?;
    let steps: [&str; 2] = if enabled { ["enable", "restart"] } else { ["stop", "disable"] };
    for step in steps {
        h.runner.run_limited("/etc/init.d/hd-idle", &[step], Duration::from_secs(10), 1 << 16).map_err(|_| "saved, but the service did not take it over")?;
    }
    Ok(())
}

// ---- Samba

/// Who has a connection to the file server: address and number of connections.
fn sessions(table: &str) -> Vec<Value> {
    let mut by: BTreeMap<&str, u32> = BTreeMap::new();
    for line in table.lines().filter(|l| l.contains(" ESTABLISHED ")) {
        // the first pair of each is the direction the connection was opened in
        let word = |key: &str| line.split_whitespace().find_map(|w| w.strip_prefix(key));
        if let (Some(src), Some("445" | "139")) = (word("src="), word("dport=")) {
            if by.len() < 64 || by.contains_key(src) {
                *by.entry(src).or_default() += 1;
            }
        }
    }
    by.into_iter().map(|(ip, n)| json!({"ip": ip, "connections": n})).collect()
}

fn samba(h: &Host) -> Value {
    let Ok(sections) = uci_sections(h, "samba4") else { return unavailable("Shares need the package samba4-server on the router.") };
    let shares: Vec<Value> = sections
        .iter()
        .filter(|s| s.1 == "sambashare")
        .map(|(id, _, o)| json!({"id": id, "name": o.get("name"), "path": o.get("path"), "users": o.get("users"), "readOnly": yes(o.get("read_only")), "guest": yes(o.get("guest_ok"))}))
        .collect();
    let table = h.try_read_bounded(crate::server::traffic_api::TABLE, 1 << 20).ok();
    json!({"available": true, "shares": shares, "sessions": table.as_deref().map(sessions)})
}

/// A folder may be shared over the network only when it is one of the shared folders or in one.
fn share_path(h: &Host, path: &str) -> Result<String, String> {
    if path.contains(['\'', '"', '`']) || path.chars().any(char::is_control) {
        return Err("this path is not allowed".into());
    }
    let wanted = Path::new(path);
    let root = drive::roots(h).into_iter().find(|r| wanted.starts_with(&r.path)).ok_or("only folders inside the shared folders can be shared")?;
    let inside = wanted.strip_prefix(&root.path).ok().and_then(Path::to_str).ok_or("this path is not allowed")?;
    let place = drive::open(h, &root.name, inside).map_err(|e| e.1)?;
    if mount_of(&mounts(h), &root.path).is_none() {
        return Err("the disk of this folder is not there, nothing is written".into());
    }
    Ok(place.path().to_string_lossy().into_owned())
}

fn word_of(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

fn set_samba(sh: &Shared, body: &Value, from: IpAddr) -> Result<(), String> {
    let h = &sh.host;
    let word = |k: &str| body[k].as_str().unwrap_or("").trim();
    let (action, name, id) = (word("action"), word("name"), word("id"));
    if !["create", "update", "delete"].contains(&action) {
        return Err("bad request".into());
    }
    let key = if action == "create" { name } else { id };
    confirmed(sh, body, "samba.write", &format!("{action}:{key}"), from)?;
    let sections = uci_sections(h, "samba4").map_err(|_| "Shares need the package samba4-server on the router.")?;
    let shares: Vec<_> = sections.into_iter().filter(|s| s.1 == "sambashare").collect();
    let current = shares.iter().find(|s| s.0 == id);
    if action != "create" && current.is_none() {
        return Err("no such share".into());
    }
    let mut commands: Vec<(&str, String)> = Vec::new();
    if action == "delete" {
        commands.push(("delete", format!("samba4.{id}")));
    } else {
        if !word_of(name, 32) {
            return Err("a share name has 1 to 32 letters, digits, dots, - or _".into());
        }
        let users: Vec<&str> = word("users").split([',', ' ', '\t']).filter(|u| !u.is_empty()).collect();
        if users.len() > 8 || users.iter().any(|u| !word_of(u, 32)) {
            return Err("bad user name".into());
        }
        let guest = body["guest"] == true;
        if !guest && users.is_empty() {
            return Err("a share without guests needs the users who may open it".into());
        }
        let path = share_path(h, word("path"))?;
        let id = match current {
            Some(s) => s.0.clone(),
            None => format!("rustylab_{}", name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>()),
        };
        if shares.iter().any(|s| s.0 != id && s.2.get("name").is_some_and(|n| n.eq_ignore_ascii_case(name))) || (current.is_none() && shares.iter().any(|s| s.0 == id)) {
            return Err("a share with this name is already there".into());
        }
        if current.is_none() {
            commands.push(("set", format!("samba4.{id}=sambashare")));
        }
        let yn = |b: bool| if b { "yes" } else { "no" };
        for (k, v) in [("name", name), ("path", path.as_str()), ("read_only", yn(body["readOnly"] == true)), ("guest_ok", yn(guest))] {
            commands.push(("set", format!("samba4.{id}.{k}={v}")));
        }
        if current.is_none() {
            for (k, v) in [("browseable", "yes"), ("create_mask", "0666"), ("dir_mask", "0777")] {
                commands.push(("set", format!("samba4.{id}.{k}={v}")));
            }
        }
        if !users.is_empty() {
            commands.push(("set", format!("samba4.{id}.users={}", users.join(" "))));
        } else if current.is_some_and(|s| s.2.contains_key("users")) {
            commands.push(("delete", format!("samba4.{id}.users")));
        }
    }
    let commands: Vec<(&str, &str)> = commands.iter().map(|(op, a)| (*op, a.as_str())).collect();
    let edit = safety::stage_uci(h, "samba4", &commands)?;
    safety::apply(h, &[edit], &["samba4"])?;
    Ok(())
}

// ---- folder sizes

/// Bytes below a folder. Links are not followed, other disks not entered.
fn size_of(dir: &Dir, name: &OsStr, dev: u64, depth: usize, scan: &Scan) -> (u64, bool) {
    let Ok(s) = dir.stat(name) else { return (0, false) };
    scan.files.fetch_add(1, Ordering::Relaxed);
    if s.kind != Kind::Dir {
        return (s.size, true);
    }
    if s.dev != dev {
        return (0, true);
    }
    let Some((child, (names, more))) = dir.child(name).ok().and_then(|c| c.names(200_000).ok().map(|n| (c, n))).filter(|_| depth < 64) else { return (0, false) };
    let (mut sum, mut all) = (0u64, !more);
    for n in names {
        if scan.stop.load(Ordering::Relaxed) {
            return (sum, false);
        }
        let (bytes, whole) = size_of(&child, &n, dev, depth + 1, scan);
        (sum, all) = (sum.saturating_add(bytes), all && whole);
    }
    (sum, all)
}

fn run_scan(place: &drive::Place, scan: &Scan) -> Value {
    let (names, more) = place.dir.names(20_000).unwrap_or_default();
    let dev = place.dir.dev().unwrap_or(0);
    let (mut entries, mut partial) = (Vec::new(), more);
    for n in names {
        if scan.stop.load(Ordering::Relaxed) {
            partial = true;
            break;
        }
        let Some(name) = n.to_str().filter(|n| !drive::protected(n)) else { continue };
        let folder = place.dir.stat(&n).is_ok_and(|s| s.kind == Kind::Dir);
        let (bytes, whole) = size_of(&place.dir, &n, dev, 0, scan);
        partial |= !whole;
        entries.push((bytes, name.to_string(), folder));
    }
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let total: u64 = entries.iter().map(|e| e.0).sum();
    let other: u64 = entries.iter().skip(120).map(|e| e.0).sum();
    let entries: Vec<Value> = entries.into_iter().take(120).map(|(bytes, name, dir)| json!({"name": name, "bytes": bytes, "dir": dir})).collect();
    json!({"total": total, "other": other, "entries": entries, "partial": partial, "at": now()})
}

fn spinning(h: &Host, path: &Path) -> bool {
    let mounted: Vec<Mount> = mounts(h);
    let Some(mount) = mount_of(&mounted, path) else { return false };
    disks(h).iter().any(|d| d.rotational && part_of(&mount.device, &d.name))
}

fn start_scan(sh: &Shared, body: &Value, from: IpAddr) -> Result<(), String> {
    let word = |k: &str| body[k].as_str().unwrap_or("");
    let (root, path) = (word("root"), word("path"));
    let place = drive::open(&sh.host, root, path).map_err(|e| e.1)?;
    let key = format!("{root}:{}", place.parts.join("/"));
    let scan = sh.api.disks.scan.clone();
    if lock(&scan.running).is_some() {
        return Err("a scan is already running".into());
    }
    if spinning(&sh.host, &place.path()) {
        confirmed(sh, body, "storage.scan", &format!("{root}:{path}"), from)?;
    }
    {
        let mut running = lock(&scan.running);
        if running.is_some() {
            return Err("a scan is already running".into());
        }
        *running = Some(key.clone());
    }
    scan.stop.store(false, Ordering::Relaxed);
    scan.files.store(0, Ordering::Relaxed);
    let worker = scan.clone();
    let spawned = std::thread::Builder::new().spawn(move || {
        let result = run_scan(&place, &worker);
        let mut done = lock(&worker.done);
        done.retain(|d| d.0 != key);
        done.push_front((key, result));
        done.truncate(16);
        drop(done);
        *lock(&worker.running) = None;
    });
    spawned.map(drop).map_err(|e| {
        *lock(&scan.running) = None;
        log_line(&format!("cannot start a thread: {e}"));
        "the router has no room for this".into()
    })
}

fn scan_report(sh: &Shared, root: &str, path: &str) -> Result<Value, (u16, String)> {
    let parts = drive::parts(path)?.join("/");
    let key = format!("{root}:{parts}");
    let scan = &sh.api.disks.scan;
    let running = lock(&scan.running).clone();
    let result = lock(&scan.done).iter().find(|d| d.0 == key).map(|d| d.1.clone());
    let spins = drive::roots(&sh.host).iter().find(|r| r.name == root).is_some_and(|r| spinning(&sh.host, &r.path.join(&parts)));
    Ok(json!({"running": running.as_deref() == Some(key.as_str()), "busy": running.is_some(), "files": scan.files.load(Ordering::Relaxed), "result": result, "spinning": spins}))
}

pub(super) fn get(sh: &Shared, path: &str, query: &str) -> Option<Answer> {
    let q = parse_query(query).unwrap_or_default();
    let word = |k: &str| q.get(k).map_or("", String::as_str);
    Some(match path {
        "/api/disks" => Ok(Reply::json(disk_list(&sh.host))),
        "/api/disks/smart" => smart(sh, word("disk")).map(Reply::json),
        "/api/disks/wake" => Ok(Reply::json(wake_report(sh))),
        "/api/disks/sleep" => Ok(Reply::json(sleep_config(&sh.host))),
        "/api/disks/usage" => scan_report(sh, word("root"), word("path")).map(Reply::json),
        "/api/samba" => Ok(Reply::json(samba(&sh.host))),
        _ => return None,
    })
}

pub(super) fn post(sh: &Shared, path: &str, body: &Value, from: IpAddr) -> Option<Result<(), String>> {
    Some(match path {
        "/api/disks/sleep" => set_sleep(&sh.host, body),
        "/api/disks/usage" => start_scan(sh, body, from),
        "/api/disks/usage/stop" => {
            sh.api.disks.scan.stop.store(true, Ordering::Relaxed);
            Ok(())
        }
        "/api/samba" => set_samba(sh, body, from),
        _ => return None,
    })
}
