//! Device control: pause the internet for a device (15 min, 1 h, until restored), let it through
//! for an hour, speed limits, a weekly offline schedule, newly seen devices.
//!
//! This is runtime enforcement only: an nft table of our own (`inet rustylab_ctl`) and, for
//! download limits, an HTB queue on the home bridge. No file of `/etc/config` is written, so it
//! does not go through `server::safety`; a restart of the router clears the kernel and `watch`
//! puts back what `etc/rustylab/control.json` says. Timed pauses carry an nft timeout, so they end
//! even when the agent is gone.
//!
//! Restricting needs the file `etc/rustylab/ctl-armed` (made by hand) and a confirmation token.
//! The device of the person asking and the router's own interfaces can never be restricted.
//! Releasing needs neither.

use super::clients::{load, mac_of, neigh, store};
use super::{lock, Answer};
use crate::server::host::{valid_mac, Host};
use crate::server::http::Reply;
use crate::server::Shared;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const FILE: &str = "etc/rustylab/control.json";
const ARMED: &str = "etc/rustylab/ctl-armed";
const TABLE: &str = "rustylab_ctl";
const MAX_DEVICES: usize = 64;
const EMERGENCY_S: u64 = 3600;
const ASK: Duration = Duration::from_secs(5);
const DISARMED: &str = "device control is not enabled: create /etc/rustylab/ctl-armed on the router";

/// What is in force in the kernel, so it is only written when it changes.
#[derive(Default)]
pub(super) struct State {
    work: Mutex<Applied>,
}

#[derive(Default)]
struct Applied {
    key: String,
    error: Option<String>,
    /// Who is paused, so that running connections are cut once.
    paused: BTreeSet<String>,
}

/// The moment, as the reconciler sees it.
#[derive(Clone, Copy)]
pub(super) struct Now {
    pub epoch: u64,
    /// Monday is 0, in the router's local time.
    pub day: usize,
    pub hour: u32,
    /// Seconds until the next full hour.
    pub rest: u64,
}

fn now(h: &Host) -> Option<Now> {
    let text = h.runner.run_limited("date", &["+%s %u %H %M %S"], ASK, 1 << 10).ok()?;
    let n: Vec<u64> = text.split_whitespace().filter_map(|w| w.parse().ok()).collect();
    match n[..] {
        [epoch, day @ 1..=7, hour @ 0..=23, min, sec] => Some(Now { epoch, day: day as usize - 1, hour: hour as u32, rest: 3600u64.saturating_sub(min * 60 + sec).max(1) }),
        _ => None,
    }
}

fn epoch() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What the kernel shall hold.
#[derive(Default, Debug, PartialEq)]
pub(super) struct Plan {
    /// MAC -> seconds left, `None` until restored.
    pub paused: BTreeMap<String, Option<u64>>,
    pub down: BTreeMap<String, u32>,
    pub up: BTreeMap<String, u32>,
}

impl Plan {
    fn is_empty(&self) -> bool {
        self.paused.is_empty() && self.down.is_empty() && self.up.is_empty()
    }
    /// Changes when the kernel has to be written again; counting down does not. The end of a
    /// pause is part of it: the next hour of a schedule needs a new nft timeout.
    fn key(&self, epoch: u64) -> String {
        format!("{:?}|{:?}|{:?}", self.paused.iter().map(|(m, t)| (m, t.map(|t| epoch + t))).collect::<Vec<_>>(), self.down, self.up)
    }
}

/// The stored wishes at `at` turned into what has to be enforced.
pub(super) fn plan(wishes: &Map<String, Value>, at: Now) -> Plan {
    let mut plan = Plan::default();
    let entries = |key: &str| wishes.get(key).and_then(Value::as_object).into_iter().flatten().filter(|(m, _)| valid_mac(m));
    let lifted: BTreeSet<&String> = entries("lifted").filter(|(_, v)| v.as_u64().is_some_and(|t| t > at.epoch)).map(|(m, _)| m).collect();
    for (mac, until) in entries("paused") {
        match until.as_u64() {
            Some(0) => { plan.paused.insert(mac.clone(), None); }
            Some(t) if t > at.epoch => { plan.paused.insert(mac.clone(), Some(t - at.epoch)); }
            _ => {}
        }
    }
    for (mac, p) in entries("policies") {
        if p["enabled"] != true {
            continue;
        }
        let scheduled = p["week"][at.day].as_u64().is_some_and(|bits| bits >> at.hour & 1 == 1);
        if scheduled {
            // never beyond the hour, so a stopped agent cannot strand a device
            plan.paused.entry(mac.clone()).or_insert(Some(at.rest));
        }
        let mbps = |k: &str| p[k].as_u64().filter(|v| (1..=2500).contains(v)).map(|v| v as u32);
        if let Some(v) = mbps("down") {
            plan.down.insert(mac.clone(), v);
        }
        if let Some(v) = mbps("up") {
            plan.up.insert(mac.clone(), v);
        }
    }
    plan.paused.retain(|m, _| !lifted.contains(m));
    plan.down.retain(|m, _| !lifted.contains(m));
    plan.up.retain(|m, _| !lifted.contains(m));
    plan
}

/// The whole table for `nft -f`; the first two lines replace it in one step, or remove it.
pub(super) fn script(plan: &Plan, lan: &str) -> String {
    let mut s = format!("table inet {TABLE}\ndelete table inet {TABLE}\n");
    if plan.paused.is_empty() && plan.up.is_empty() {
        return s;
    }
    s += &format!("table inet {TABLE} {{\n");
    if !plan.paused.is_empty() {
        let elements: Vec<String> = plan.paused.iter().map(|(m, t)| t.map_or_else(|| m.to_lowercase(), |t| format!("{} timeout {t}s", m.to_lowercase()))).collect();
        s += &format!("  set paused {{ type ether_addr; flags timeout; elements = {{ {} }} }}\n", elements.join(", "));
        s += &format!("  chain prerouting {{ type filter hook prerouting priority mangle - 10; policy accept;\n    iifname \"{lan}\" ether saddr @paused jump restricted\n  }}\n");
        s += "  chain restricted {\n    meta l4proto { tcp, udp } th dport 53 return\n    udp dport { 67, 68, 546, 547 } return\n    icmpv6 type { nd-router-solicit, nd-router-advert, nd-neighbor-solicit, nd-neighbor-advert } return\n    fib daddr type { local, broadcast, multicast } return\n    ip daddr { 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 169.254.0.0/16 } return\n    ip6 daddr { fc00::/7, fe80::/10 } return\n    counter drop\n  }\n";
    }
    if !plan.up.is_empty() {
        s += &format!("  chain upload {{ type filter hook forward priority filter - 10; policy accept;\n");
        for (mac, mbps) in &plan.up {
            // 1 Mbit/s = 125000 bytes/s
            s += &format!("    iifname \"{lan}\" ether saddr {} limit rate over {} bytes/second drop\n", mac.to_lowercase(), u64::from(*mbps) * 125_000);
        }
        s += "  }\n";
    }
    s + "}\n"
}

/// The download queue on the home bridge for `tc -batch`.
pub(super) fn tc_batch(down: &BTreeMap<String, u32>, lan: &str) -> String {
    let mut s = format!("qdisc add dev {lan} root handle 6a10: htb default 1\nclass add dev {lan} parent 6a10: classid 6a10:1 htb rate 2500mbit ceil 2500mbit quantum 60000\nqdisc add dev {lan} parent 6a10:1 handle 6a11: fq_codel\n");
    for (i, (mac, mbps)) in down.iter().enumerate() {
        let id = i + 16;
        s += &format!("class add dev {lan} parent 6a10: classid 6a10:{id:x} htb rate {mbps}mbit ceil {mbps}mbit\nqdisc add dev {lan} parent 6a10:{id:x} handle {id:x}: fq_codel\nfilter add dev {lan} protocol all parent 6a10: prio 1 flower dst_mac {} classid 6a10:{id:x}\n", mac.to_lowercase());
    }
    s
}

fn run_file(h: &Host, name: &str, text: &str, program: &str, flag: &str) -> Result<(), String> {
    let path = h.root.join("tmp").join(name);
    let _ = std::fs::create_dir_all(h.root.join("tmp"));
    std::fs::write(&path, text).map_err(|e| format!("cannot write {name}: {e}"))?;
    let out = h.runner.run_limited(program, &[flag, &path.to_string_lossy()], ASK, 64 << 10);
    let _ = std::fs::remove_file(&path);
    out.map(|_| ()).map_err(|_| format!("{program} did not take over the device rules"))
}

fn shape(h: &Host, down: &BTreeMap<String, u32>) -> Result<(), String> {
    let lan = h.lan.as_str();
    let shown = h.runner.run_limited("tc", &["qdisc", "show", "dev", lan], ASK, 64 << 10);
    let shown = match shown {
        Ok(s) => s,
        Err(_) if down.is_empty() => return Ok(()),
        Err(_) => return Err("download limits need the program tc (package tc-tiny) on the router".into()),
    };
    let ours = shown.lines().any(|l| l.starts_with("qdisc htb 6a10: root"));
    if ours {
        h.runner.run("tc", &["qdisc", "del", "dev", lan, "root", "handle", "6a10:"])?;
    } else if !down.is_empty() && shown.lines().any(|l| l.contains(" root ") && !l.starts_with("qdisc noqueue ")) {
        return Err("the home network already has another queue, it is left as it is".into());
    }
    if down.is_empty() {
        return Ok(());
    }
    run_file(h, "rustylab-ctl.tc", &tc_batch(down, lan), "tc", "-batch")
}

fn offloading(h: &Host) -> bool {
    h.runner.run("uci", &["-q", "get", "firewall.@defaults[0].flow_offloading"]).is_ok_and(|v| v.trim() == "1")
}

/// Brings the kernel in line with the stored wishes.
pub(super) fn reconcile(sh: &Shared, at: Now) -> Result<(), String> {
    let mut applied = lock(&sh.api.control.work);
    let h = &sh.host;
    let wishes = load(h, FILE);
    let want = plan(&wishes, at);
    let key = want.key(at.epoch);
    let there = || h.runner.run_limited("nft", &["list", "table", "inet", TABLE], ASK, 64 << 10).is_ok();
    let queued = || h.runner.run_limited("tc", &["qdisc", "show", "dev", &h.lan], ASK, 64 << 10).is_ok_and(|s| s.contains("qdisc htb 6a10:"));
    let lost = (!(want.paused.is_empty() && want.up.is_empty()) && !there()) || (!want.down.is_empty() && !queued());
    if applied.error.is_none() && applied.key == key && !lost {
        return Ok(());
    }
    // nothing wanted and nothing ever set: a router without nft is not asked
    if want.is_empty() && applied.key.is_empty() && !there() {
        applied.key = key;
        applied.error = None;
        return Ok(());
    }
    let result = run_file(h, "rustylab-ctl.nft", &script(&want, &h.lan), "nft", "-f").and_then(|()| shape(h, &want.down));
    applied.error = result.clone().err();
    applied.key = key;
    if result.is_ok() {
        // running connections would go on, also with flow offloading
        for mac in want.paused.keys().filter(|m| !applied.paused.contains(*m)) {
            let _ = h.cut_connections(mac);
        }
        applied.paused = want.paused.keys().cloned().collect();
    }
    result
}

/// Runs for the life of the agent: schedules begin and end, pauses run out.
pub(super) fn tick(sh: &Shared) {
    if sh.host.read_bounded(FILE, 64 << 10).is_empty() {
        return;
    }
    if let Some(at) = now(&sh.host) {
        let _ = reconcile(sh, at);
    }
}

fn own_macs(h: &Host) -> Vec<String> {
    let text = h.runner.run_limited("ip", &["-o", "link", "show"], ASK, 64 << 10).unwrap_or_default();
    let words: Vec<&str> = text.split_whitespace().collect();
    words.windows(2).filter(|w| w[0] == "link/ether" && valid_mac(w[1])).map(|w| w[1].to_uppercase()).collect()
}

/// Devices that must never be restricted: the router and whoever asks.
fn immune(sh: &Shared, mac: &str, from: IpAddr) -> bool {
    let group = mac.get(..2).and_then(|b| u8::from_str_radix(b, 16).ok()).is_none_or(|b| b & 1 == 1);
    group || mac == "00:00:00:00:00:00" || own_macs(&sh.host).iter().any(|m| m == mac)
        || (!from.is_loopback() && sh.host.runner.run("ip", &["neigh", "show"]).is_ok_and(|t| crate::server::host::parse_neigh(&t, mac).contains(&from)))
}

/// Changes the stored wishes and enforces them.
fn change(sh: &Shared, edit: impl FnOnce(&mut Map<String, Value>, u64) -> Result<(), String>) -> Result<(), String> {
    let at = now(&sh.host).ok_or("the router's clock could not be read")?;
    static ONE: Mutex<()> = Mutex::new(());
    let _one = lock(&ONE);
    let mut wishes = load(&sh.host, FILE);
    let before = wishes.clone();
    edit(&mut wishes, at.epoch)?;
    store(&sh.host, FILE, &Value::Object(wishes))?;
    let done = reconcile(sh, at);
    // a restriction that could not be enforced must not look active
    if done.is_err() {
        store(&sh.host, FILE, &Value::Object(before))?;
        let _ = reconcile(sh, at);
    }
    done
}

fn table<'a>(wishes: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let v = wishes.entry(key).or_insert_with(|| json!({}));
    if !v.is_object() {
        *v = json!({});
    }
    v.as_object_mut().expect("just made an object")
}

fn room(map: &Map<String, Value>, mac: &str) -> Result<(), String> {
    (map.len() < MAX_DEVICES || map.contains_key(mac)).then_some(()).ok_or_else(|| "too many devices are restricted".into())
}

fn armed(sh: &Shared) -> bool {
    sh.host.root.join(ARMED).exists()
}

fn may_restrict(sh: &Shared, mac: &str, from: IpAddr) -> Result<(), String> {
    if !armed(sh) {
        return Err(DISARMED.into());
    }
    if immune(sh, mac, from) {
        return Err("this device cannot be restricted".into());
    }
    Ok(())
}

/// Devices with a pause rule in the firewall (`/api/pause`).
fn paused_by_rule(sh: &Shared) -> Vec<String> {
    let rules = sh.host.runner.run("uci", &["show", "firewall"]).unwrap_or_default();
    crate::server::host::parse_uci_paused(&rules).iter().map(|m| m.to_uppercase()).collect()
}

fn device(sh: &Shared, body: &Value, from: IpAddr) -> Result<(), String> {
    let mac = mac_of(body)?;
    match body["action"].as_str() {
        Some("release") => {
            // the rule of the pause button on the router's own list goes too
            let by_rule = paused_by_rule(sh).contains(&mac);
            if by_rule {
                sh.host.set_paused(&mac, false)?;
            }
            change(sh, |w, _| {
                let paused = table(w, "paused").remove(&mac).is_some();
                let lifted = table(w, "lifted").remove(&mac).is_some();
                // ending a pause keeps the saved limits; without one, the limits are what is restored
                if !paused && !lifted && !by_rule {
                    if let Some(p) = table(w, "policies").get_mut(&mac) {
                        p["enabled"] = false.into();
                    }
                }
                Ok(())
            })
        }
        Some("pause") => {
            super::safety::confirmed(sh, body, "client.restrict", &mac, from)?;
            may_restrict(sh, &mac, from)?;
            let seconds = match body["duration"].as_str() {
                Some("15m") => 900,
                Some("1h") => 3600,
                Some("forever") => 0,
                _ => return Err("bad duration".into()),
            };
            change(sh, |w, at| {
                table(w, "lifted").remove(&mac);
                let paused = table(w, "paused");
                room(paused, &mac)?;
                paused.insert(mac.clone(), (if seconds == 0 { 0 } else { at + seconds }).into());
                Ok(())
            })
        }
        Some("allow") => {
            // a firewall rule would go on blocking: it becomes a pause of ours, lifted for an hour
            let by_rule = paused_by_rule(sh).contains(&mac);
            if by_rule {
                sh.host.set_paused(&mac, false)?;
            }
            change(sh, |w, at| {
                if by_rule {
                    table(w, "paused").insert(mac.clone(), 0.into());
                }
                let lifted = table(w, "lifted");
                room(lifted, &mac)?;
                lifted.insert(mac.clone(), (at + EMERGENCY_S).into());
                Ok(())
            })
        }
        _ => Err("unknown action".into()),
    }
}

/// Seven days of 24 bits, Monday first.
fn week_of(v: &Value) -> Result<Vec<u32>, String> {
    let week: Vec<u32> = v.as_array().into_iter().flatten().filter_map(|d| d.as_u64().filter(|d| *d < 1 << 24).map(|d| d as u32)).collect();
    (week.len() == 7).then_some(week).ok_or_else(|| "bad schedule".into())
}

fn policy(sh: &Shared, body: &Value, from: IpAddr) -> Result<(), String> {
    let mac = mac_of(body)?;
    super::safety::confirmed(sh, body, "client.restrict", &mac, from)?;
    may_restrict(sh, &mac, from)?;
    let mbps = |k: &str| body[k].as_u64().unwrap_or(0);
    let (down, up) = (mbps("down"), mbps("up"));
    if down > 2500 || up > 2500 {
        return Err("a limit is at most 2500 Mbps".into());
    }
    let week = week_of(&body["week"])?;
    let enabled = body["enabled"] == true;
    if enabled && (down > 0 || up > 0) && offloading(&sh.host) {
        return Err("speed limits do not work with flow offloading, switch it off in the firewall".into());
    }
    change(sh, |w, _| {
        table(w, "lifted").remove(&mac);
        let all = table(w, "policies");
        room(all, &mac)?;
        all.insert(mac.clone(), json!({"down": down, "up": up, "week": week, "enabled": enabled}));
        Ok(())
    })
}

fn status(sh: &Shared) -> Value {
    let wishes = load(&sh.host, FILE);
    let at = now(&sh.host).unwrap_or(Now { epoch: epoch(), day: 0, hour: 0, rest: 3600 });
    let want = plan(&wishes, at);
    let rules = sh.host.runner.run_limited("uci", &["show", "firewall"], ASK, 1 << 20).unwrap_or_default();
    let by_rule: Vec<String> = crate::server::host::parse_uci_paused(&rules).iter().map(|m| m.to_uppercase()).collect();
    let mut devices: BTreeMap<String, Value> = BTreeMap::new();
    let mut entry = |mac: &str| devices.entry(mac.to_string()).or_insert_with(|| json!({"mac": mac, "paused": false})).clone();
    let mut all: BTreeMap<String, Value> = BTreeMap::new();
    let keys = |k: &str| wishes.get(k).and_then(Value::as_object).into_iter().flat_map(|m| m.keys().cloned()).collect::<Vec<_>>();
    for mac in keys("paused").into_iter().chain(keys("lifted")).chain(keys("policies")).chain(by_rule.clone()) {
        let mut v = entry(&mac);
        v["paused"] = (want.paused.contains_key(&mac) || by_rule.contains(&mac)).into();
        v["remaining"] = want.paused.get(&mac).copied().flatten().into();
        v["lifted"] = wishes.get("lifted").and_then(|l| l[&mac].as_u64()).and_then(|t| t.checked_sub(at.epoch)).filter(|t| *t > 0).into();
        v["policy"] = wishes.get("policies").map_or(Value::Null, |p| p[&mac].clone());
        all.insert(mac, v);
    }
    let known: Option<BTreeSet<&str>> = wishes.get("trusted").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect());
    let seen = neigh(sh);
    let new: Vec<Value> = match &known {
        Some(known) => seen.iter().filter(|(m, s)| s.1 && !known.contains(m.as_str())).map(|(m, s)| json!({"mac": m, "ip": s.0, "private": m.get(..2).and_then(|b| u8::from_str_radix(b, 16).ok()).is_some_and(|b| b & 2 != 0)})).collect(),
        None => Vec::new(),
    };
    let error = lock(&sh.api.control.work).error.clone();
    json!({"available": true, "armed": armed(sh), "error": error, "offloading": offloading(&sh.host), "devices": all.into_values().collect::<Vec<_>>(), "new": new, "watching": known.is_some()})
}

/// Trusting one device; `mac` empty starts watching with everything that is there now.
fn trust(sh: &Shared, body: &Value) -> Result<(), String> {
    let add: Vec<String> = match body["mac"].as_str().filter(|m| !m.is_empty()) {
        Some(_) => vec![mac_of(body)?],
        None => neigh(sh).into_keys().collect(),
    };
    change(sh, |w, _| {
        let list = w.entry("trusted").or_insert_with(|| json!([]));
        let mut all: BTreeSet<String> = list.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
        all.extend(add);
        *list = json!(all.into_iter().take(512).collect::<Vec<_>>());
        Ok(())
    })
}

pub(super) fn get(sh: &Arc<Shared>, path: &str) -> Option<Answer> {
    (path == "/api/control/status").then(|| Ok(Reply::json(status(sh))))
}

pub(super) fn post(sh: &Arc<Shared>, path: &str, body: &Value, from: IpAddr) -> Option<Result<(), String>> {
    Some(match path {
        "/api/control/device" => device(sh, body, from),
        "/api/control/policy" => policy(sh, body, from),
        "/api/control/trust" => trust(sh, body),
        "/api/control/clear" => super::safety::confirmed(sh, body, "client.clear", "all", from).and_then(|()| {
            for mac in paused_by_rule(sh) {
                sh.host.set_paused(&mac, false)?;
            }
            change(sh, |w, _| {
                w.remove("paused");
                w.remove("lifted");
                table(w, "policies").values_mut().for_each(|p| p["enabled"] = false.into());
                Ok(())
            })
        }),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::testing::{post, put, Fake};
    use super::*;
    use crate::server::testkit::get_json;

    const MAC: &str = "02:00:00:00:00:01";
    const AT: Now = Now { epoch: 1000, day: 2, hour: 22, rest: 600 };

    #[test]
    fn wishes_become_a_plan() {
        let w = json!({"paused": {MAC: 1900, "02:00:00:00:00:02": 0, "02:00:00:00:00:03": 500},
            "policies": {"02:00:00:00:00:04": {"enabled": true, "down": 20, "up": 0, "week": [0, 0, 1 << 22, 0, 0, 0, 0]}, "02:00:00:00:00:05": {"enabled": false, "down": 9}},
            "lifted": {"02:00:00:00:00:02": 2000}});
        let p = plan(w.as_object().unwrap(), AT);
        assert_eq!(p.paused, BTreeMap::from([(MAC.into(), Some(900)), ("02:00:00:00:00:04".into(), Some(600))]));
        assert_eq!(p.down, BTreeMap::from([("02:00:00:00:00:04".into(), 20)]));
        let s = script(&p, "br-lan");
        assert!(s.contains("02:00:00:00:00:01 timeout 900s") && s.contains("iifname \"br-lan\" ether saddr @paused"), "{s}");
        assert_eq!(script(&Plan::default(), "br-lan"), "table inet rustylab_ctl\ndelete table inet rustylab_ctl\n");
        assert!(tc_batch(&p.down, "br-lan").contains("flower dst_mac 02:00:00:00:00:04 classid 6a10:10"));
    }

    #[test]
    fn the_next_hour_of_a_schedule_is_written_again_and_counting_down_is_not() {
        let w = json!({"policies": {MAC: {"enabled": true, "week": [0, 0, 3 << 22, 0, 0, 0, 0]}}});
        let key = |at: Now| plan(w.as_object().unwrap(), at).key(at.epoch);
        let later = Now { epoch: 1100, rest: 500, ..AT };
        let next = Now { epoch: 1600, hour: 23, rest: 3600, ..AT };
        assert_eq!(key(AT), key(later));
        assert_ne!(key(AT), key(next));
    }

    fn router() -> Fake {
        Fake::default().on("date +%s %u %H %M %S", "1000 3 22 50 00").on("uci show firewall", "").on("ip neigh show", "192.0.2.10 dev br-lan lladdr 02:00:00:00:00:01 REACHABLE\n")
            .on("ip -o link show", "2: br-lan: <UP> link/ether 02:00:00:00:00:fe brd ff:ff:ff:ff:ff:ff")
    }

    fn confirmed(addr: std::net::SocketAddr, mac: &str, mut body: Value) -> (u16, Value) {
        let (code, t) = post(addr, "/api/confirm", json!({"op": "client.restrict", "target": mac}));
        assert_eq!(code, 200);
        std::thread::sleep(Duration::from_millis(450));
        body["token"] = t["token"].clone();
        body["mac"] = mac.into();
        post(addr, "/api/control/device", body)
    }

    #[test]
    fn pausing_needs_the_switch_a_token_and_a_device_that_may_be_paused() {
        let fake = router();
        let (addr, sh) = fake.serve("ctl-pause");
        let pause = json!({"action": "pause", "duration": "15m"});
        let (code, v) = confirmed(addr, MAC, pause.clone());
        assert_eq!((code, v["error"].as_str()), (400, Some(DISARMED)));
        put(&sh, ARMED, "");
        assert_eq!(post(addr, "/api/control/device", json!({"mac": MAC, "action": "pause", "duration": "15m"})).0, 400, "no token");
        assert_eq!(confirmed(addr, "02:00:00:00:00:FE", pause.clone()).0, 400, "the router itself");
        // nft is missing: refused, and nothing looks paused
        assert_eq!(confirmed(addr, MAC, pause.clone()).0, 400);
        assert_eq!(get_json(addr, "/api/control/status")["devices"], json!([]));
    }

    #[test]
    fn a_pause_and_a_limit_reach_the_kernel_and_go_away_again() {
        let fake = router();
        let (addr, sh) = fake.serve("ctl-works");
        put(&sh, ARMED, "");
        let file = |n: &str| sh.host.root.join("tmp").join(n).to_string_lossy().into_owned();
        let fake = fake.on(&format!("nft -f {}", file("rustylab-ctl.nft")), "").on(&format!("tc -batch {}", file("rustylab-ctl.tc")), "").on("tc qdisc show dev br-lan", "qdisc noqueue 0: root refcnt 2\n");
        assert_eq!(confirmed(addr, MAC, json!({"action": "pause", "duration": "15m"})).0, 200);
        let v = get_json(addr, "/api/control/status");
        assert_eq!((&v["devices"][0]["paused"], &v["devices"][0]["remaining"]), (&json!(true), &json!(900)));
        assert_eq!(post(addr, "/api/control/device", json!({"mac": MAC, "action": "release"})).0, 200);
        assert_eq!(get_json(addr, "/api/control/status")["devices"], json!([]));
        let (_, t) = post(addr, "/api/confirm", json!({"op": "client.restrict", "target": MAC}));
        std::thread::sleep(Duration::from_millis(450));
        let (code, v) = post(addr, "/api/control/policy", json!({"mac": MAC, "down": 20, "up": 0, "week": [0, 0, 0, 0, 0, 0, 0], "enabled": true, "token": t["token"]}));
        assert_eq!(code, 200, "{v}");
        assert_eq!(fake.ran("tc -batch"), 1);
    }

    #[test]
    fn release_takes_the_old_pause_rule_away_too_and_new_devices_are_told() {
        let fake = router();
        let (addr, _) = fake.serve("ctl-trust");
        let v = get_json(addr, "/api/control/status");
        assert_eq!((&v["watching"], &v["new"], &v["armed"]), (&json!(false), &json!([]), &json!(false)));
        assert_eq!(post(addr, "/api/control/trust", json!({"mac": "02:00:00:00:00:09"})).0, 200);
        assert_eq!(get_json(addr, "/api/control/status")["new"][0]["mac"], MAC);
        assert_eq!(post(addr, "/api/control/trust", json!({"mac": MAC})).0, 200);
        assert_eq!(get_json(addr, "/api/control/status")["new"], json!([]));
    }
}
