//! The floor plan: the layout file, the places of the access points, signal measurements and
//! `agent/internal/store/floorplan.go`, `agent/internal/insights/ha_presence.go`).
//!
//! Everything is kept below `/etc/rustylab`. The router measures the signal of a device on its
//! own Wi-Fi; the layout arrives in parts, as a request takes at most 8 KiB.

use super::{lock, ubus, Answer, Cache};
use crate::floorplan::{parse, pin, MAX_BYTES};
use crate::openwrt::parse_leases;
use crate::server::http::Reply;
use crate::openwrt::valid_mac;
use crate::server::{Host, Shared};
use serde_json::{json, Map, Value};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const LAYOUT: &str = "etc/rustylab/floorplan.json";
const PINS: &str = "etc/rustylab/floorplan-pins.json";
const SURVEYS: &str = "etc/rustylab/floorplan-surveys.jsonl";
/// `{"url":"http://ha:8123","token":"…","rooms":{"<room id>":"binary_sensor.…"}}`
const PRESENCE: &str = "/etc/rustylab/presence.json";
const MAX_SURVEYS: usize = 200;
const MAX_PARTS: u64 = 64;
/// Between two measurements.
const PAUSE: Duration = Duration::from_millis(1800);
const BETWEEN_SAMPLES: Duration = Duration::from_millis(if cfg!(test) { 5 } else { 420 });
const ASK: Duration = Duration::from_secs(5);

const PATH: &str = "/api/floorplan";
pub(super) const NOT_SAVED: &str = "The router could not save the floor plan.";
const BAD_LAYOUT: &str = "Invalid floor plan JSON. It needs version, widthMm, heightMm, outline, rooms and walls.";
const BAD_UPLOAD: &str = "The upload was interrupted. Import the file again.";
const TOO_OFTEN: &str = "Measuring too often. Wait 2 seconds and tap again.";
/// The page offers a list of devices when it gets this one.
pub(super) const SELECT: &str = "Your device was not found on this router's Wi-Fi. Choose the device to measure.";
const AWAY: &str = "The device left this router's Wi-Fi during the measurement. Try again at the same spot.";

#[derive(Default)]
pub(super) struct State {
    /// Held while a file of ours is changed.
    files: Mutex<()>,
    upload: Mutex<Option<Upload>>,
    /// Held during a measurement, with the time of the last one.
    measured: Mutex<Option<Instant>>,
    clients: Cache<Arc<Vec<Heard>>>,
    presence: Cache<Value>,
}

impl State {
    pub(super) fn changed(&self) {
        self.clients.clear();
        self.presence.clear();
    }
}

struct Upload {
    id: String,
    next: u64,
    count: u64,
    text: String,
}

pub(super) fn get(sh: &Arc<Shared>, path: &str) -> Option<Answer> {
    Some(match path {
        PATH => Ok(Reply::json(read(sh))),
        "/api/floorplan/presence" => Ok(Reply::json(sh.api.floorplan.presence.get(|| presence(&sh.host)))),
        _ => return None,
    })
}

pub(super) fn post(sh: &Arc<Shared>, path: &str, body: &Value, from: IpAddr) -> Option<Result<(), String>> {
    if path != PATH {
        return None;
    }
    let word = |k: &str| body[k].as_str().unwrap_or("");
    let kept = &sh.api.floorplan;
    Some(match word("action") {
        "layout-part" => part(sh, body),
        "layout-remove" => {
            let _held = lock(&kept.files);
            match std::fs::remove_file(sh.host.root.join(LAYOUT)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(NOT_SAVED.into()),
                _ => Ok(()),
            }
        }
        "pins" => save_pins(sh, &body["pins"]),
        "capture" => capture(sh, body, from),
        "delete" => change(sh, |all| all.retain(|s| s["id"] != body["id"])),
        "clear" => change(sh, Vec::clear),
        "mark-moved" => change(sh, |all| all.iter_mut().for_each(|s| s["stale"] = true.into())),
        _ => Err("unknown action".into()),
    })
}

// ---- files

fn save(host: &Host, file: &str, text: &str) -> Result<(), String> {
    let path = host.root.join(file);
    let temp = path.with_extension("new");
    let done = path.parent().is_some_and(|p| std::fs::create_dir_all(p).is_ok()) && std::fs::write(&temp, text).is_ok() && std::fs::rename(&temp, &path).is_ok();
    if done { Ok(()) } else { Err(NOT_SAVED.into()) }
}

fn file_json(host: &Host, file: &str) -> Option<Value> {
    let text = std::fs::read_to_string(host.root.join(file)).ok()?;
    serde_json::from_str(&text).ok()
}

fn surveys(host: &Host) -> Vec<Value> {
    let text = std::fs::read_to_string(host.root.join(SURVEYS)).unwrap_or_default();
    text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

fn change(sh: &Shared, f: impl FnOnce(&mut Vec<Value>)) -> Result<(), String> {
    let _held = lock(&sh.api.floorplan.files);
    let mut all = surveys(&sh.host);
    f(&mut all);
    let skip = all.len().saturating_sub(MAX_SURVEYS);
    let text: String = all.iter().skip(skip).map(|s| format!("{s}\n")).collect();
    save(&sh.host, SURVEYS, &text)
}

fn read(sh: &Arc<Shared>) -> Value {
    let layout = file_json(&sh.host, LAYOUT).filter(|v| parse(v).is_some());
    let pins = file_json(&sh.host, PINS).unwrap_or_else(|| json!({}));
    let clients: Vec<Value> = heard(sh).iter().map(|c| json!({"mac": c.mac, "name": c.name, "band": c.band, "signal": c.signal})).collect();
    json!({"available": true, "layout": layout, "pins": pins, "surveys": surveys(&sh.host), "clients": clients})
}

fn part(sh: &Shared, body: &Value) -> Result<(), String> {
    let mut upload = lock(&sh.api.floorplan.upload);
    let (id, text) = (body["id"].as_str().unwrap_or(""), body["text"].as_str().unwrap_or(""));
    let (index, count) = (body["index"].as_u64().unwrap_or(u64::MAX), body["count"].as_u64().unwrap_or(0));
    if id.is_empty() || id.len() > 64 || count == 0 || count > MAX_PARTS {
        return Err(BAD_UPLOAD.into());
    }
    if index == 0 {
        *upload = Some(Upload { id: id.into(), next: 0, count, text: String::new() });
    }
    let Some(u) = upload.as_mut().filter(|u| u.id == id && u.next == index && u.count == count) else {
        return Err(BAD_UPLOAD.into());
    };
    if u.text.len() + text.len() > MAX_BYTES {
        *upload = None;
        return Err(BAD_LAYOUT.into());
    }
    u.text.push_str(text);
    u.next += 1;
    if u.next < u.count {
        return Ok(());
    }
    let whole = upload.take().map(|u| u.text).unwrap_or_default();
    if serde_json::from_str::<Value>(&whole).ok().and_then(|v| parse(&v)).is_none() {
        return Err(BAD_LAYOUT.into());
    }
    let _held = lock(&sh.api.floorplan.files);
    save(&sh.host, LAYOUT, &whole)
}

fn save_pins(sh: &Shared, pins: &Value) -> Result<(), String> {
    let all = pins.as_object().filter(|m| m.len() <= 16).ok_or("invalid positions")?;
    let clean: Option<Map<String, Value>> = all.iter().map(|(k, v)| {
        let (x, y) = pin(v).filter(|_| k.len() <= 32)?;
        Some((k.clone(), json!({"x": x.round(), "y": y.round()})))
    }).collect();
    let _held = lock(&sh.api.floorplan.files);
    save(&sh.host, PINS, &Value::Object(clean.ok_or("invalid positions")?).to_string())
}

// ---- Wi-Fi

/// A device on one of this router's access points.
struct Heard {
    mac: String,
    name: String,
    band: &'static str,
    signal: Option<i64>,
}

fn valid_ifname(s: &str) -> bool {
    !s.is_empty() && s.len() <= 15 && !s.starts_with(['-', '.']) && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// The interfaces that are access points. Only their names are taken from an answer that also
/// holds the Wi-Fi passwords.
fn access_points(h: &Host) -> Vec<String> {
    let Ok(status) = ubus(h, "network.wireless", "status", None, ASK, "") else { return Vec::new() };
    let radios = status.as_object().into_iter().flatten();
    let all = radios.flat_map(|(_, r)| r["interfaces"].as_array().into_iter().flatten());
    all.filter(|i| i["config"]["mode"].as_str().is_none_or(|m| m == "ap"))
        .filter_map(|i| i["ifname"].as_str().filter(|n| valid_ifname(n)).map(String::from))
        .take(8)
        .collect()
}

fn iwinfo(h: &Host, method: &str, ifname: &str) -> Option<Value> {
    ubus(h, "iwinfo", method, Some(&json!({"device": ifname})), ASK, "").ok()
}

/// iwinfo writes negative numbers as unsigned ones on some builds.
fn dbm(v: &Value) -> Option<i64> {
    let n = v.as_i64()?;
    let n = if n > i32::MAX as i64 { n - (1 << 32) } else { n };
    (-120..0).contains(&n).then_some(n)
}

fn band(info: &Value) -> &'static str {
    match info["frequency"].as_u64() {
        Some(2400..=2500) => "2.4g",
        Some(4900..=5924) => "5g",
        Some(5925..=7125) => "6g",
        _ => "",
    }
}

fn station(list: &Value, mac: &str) -> Option<Value> {
    list["results"].as_array()?.iter().find(|s| s["mac"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(mac))).cloned()
}

fn names(h: &Host) -> Vec<(String, String, String)> {
    let leases = h.read("/tmp/dhcp.leases").map(|t| parse_leases(&t)).unwrap_or_default();
    leases.into_iter().map(|l| (l.mac.to_uppercase(), l.ip, l.hostname)).collect()
}

fn heard(sh: &Arc<Shared>) -> Arc<Vec<Heard>> {
    sh.api.floorplan.clients.get(|| {
        let h = &sh.host;
        let names = names(h);
        let mut out = Vec::new();
        for ifname in access_points(h) {
            let Some(list) = iwinfo(h, "assoclist", &ifname) else { continue };
            let band = iwinfo(h, "info", &ifname).map_or("", |i| band(&i));
            for s in list["results"].as_array().into_iter().flatten() {
                let Some(mac) = s["mac"].as_str().filter(|m| valid_mac(m)).map(str::to_uppercase) else { continue };
                let name = names.iter().find(|n| n.0 == mac).map(|n| n.2.clone()).unwrap_or_default();
                out.push(Heard { mac, name, band, signal: dbm(&s["signal"]) });
            }
        }
        out.truncate(128);
        Arc::new(out)
    })
}

/// The hardware address of who asks, from the leases or the neighbour table.
fn caller(h: &Host, from: IpAddr) -> Option<String> {
    let ip = from.to_canonical();
    if let Some(found) = names(h).into_iter().find(|n| n.1.parse() == Ok(ip)) {
        return Some(found.0);
    }
    let table = h.runner.run("ip", &["neigh", "show"]).ok()?;
    let line = table.lines().find(|l| l.split_whitespace().next().and_then(|w| w.parse::<IpAddr>().ok()) == Some(ip))?;
    let mut words = line.split_whitespace();
    words.find(|w| *w == "lladdr")?;
    words.next().filter(|m| valid_mac(m)).map(str::to_uppercase)
}

fn median(mut all: Vec<i64>) -> Option<i64> {
    all.sort_unstable();
    all.get(all.len() / 2).copied()
}

fn capture(sh: &Arc<Shared>, body: &Value, from: IpAddr) -> Result<(), String> {
    let h = &sh.host;
    let (x, y) = pin(body).ok_or("invalid positions")?;
    let layout = file_json(h, LAYOUT).and_then(|v| parse(&v)).ok_or("There is no floor plan yet.")?;
    let mut last = lock(&sh.api.floorplan.measured);
    if last.is_some_and(|at| at.elapsed() < PAUSE) {
        return Err(TOO_OFTEN.into());
    }
    let mac = match body["mac"].as_str().filter(|m| !m.is_empty()) {
        Some(m) => Some(m.to_uppercase()).filter(|m| valid_mac(m)),
        None => caller(h, from),
    }
    .ok_or(SELECT)?;
    // fresh readings: the cache would give the same one three times
    let found = access_points(h).into_iter().find_map(|i| {
        let first = station(&iwinfo(h, "assoclist", &i)?, &mac)?;
        Some((i, first))
    });
    let (ifname, first) = found.ok_or(SELECT)?;
    let mut samples = vec![first];
    for _ in 0..2 {
        std::thread::sleep(BETWEEN_SAMPLES);
        samples.extend(iwinfo(h, "assoclist", &ifname).and_then(|l| station(&l, &mac)));
    }
    *last = Some(Instant::now());
    let signals: Vec<i64> = samples.iter().filter_map(|s| dbm(&s["signal"])).collect();
    if signals.len() < 2 {
        return Err(AWAY.into());
    }
    let info = iwinfo(h, "info", &ifname).unwrap_or(Value::Null);
    let band = band(&info);
    if band.is_empty() {
        return Err("The router does not say which band the device is on.".into());
    }
    let rssi = median(signals);
    let noise = median(samples.iter().filter_map(|s| dbm(&s["noise"])).collect()).or_else(|| dbm(&info["noise"]));
    let pins = file_json(h, PINS).unwrap_or(Value::Null);
    // where this router stood when it was measured
    let ap = pin(&pins["router"]).or_else(|| layout.default_pins.iter().find(|p| p.0 == "router" || p.0 == "living").map(|p| p.1));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let name = names(h).into_iter().find(|n| n.0 == mac).map(|n| n.2).unwrap_or_default();
    let row = json!({
        "id": format!("sv_{}", now.as_nanos()), "xMm": x.clamp(0.0, layout.width).round(), "yMm": y.clamp(0.0, layout.height).round(),
        "band": band, "uplinkNode": "router", "ifname": ifname, "ssid": info["ssid"].as_str(),
        "rssiDbm": rssi, "noiseDbm": noise, "snrDb": rssi.zip(noise).map(|(r, n)| r - n),
        "txPowerDbm": info["txpower"].as_i64().filter(|p| (1..=40).contains(p)),
        "clientMac": mac, "clientName": name, "apXMm": ap.map(|p| p.0), "apYMm": ap.map(|p| p.1),
        "stale": false, "measuredAt": now.as_secs(),
    });
    change(sh, |all| all.push(row))
}

// ---- presence

/// Seconds since 1970 of `2026-01-02T06:00:00.5+00:00`; only UTC is read.
fn epoch(t: &str) -> Option<u64> {
    if !(t.ends_with("+00:00") || t.ends_with('Z')) {
        return None;
    }
    let n = |a: usize, b: usize| t.get(a..b)?.parse::<i64>().ok();
    let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let y = if m <= 2 { y - 1 } else { y };
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = y.div_euclid(400) * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    u64::try_from(days * 86_400 + n(11, 13)? * 3600 + n(14, 16)? * 60 + n(17, 19)?).ok()
}

/// Asks Home Assistant about the sensors named in our file. Neither the address nor the token is
/// ever part of an answer.
fn presence(h: &Host) -> Value {
    let Some(config) = h.read(PRESENCE).and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
        return super::unavailable("No presence sensors are set up.");
    };
    let (url, token) = (config["url"].as_str().unwrap_or("").trim_end_matches('/'), config["token"].as_str().unwrap_or(""));
    let rooms = config["rooms"].as_object().filter(|r| !url.is_empty() && !token.is_empty() && !r.is_empty());
    let Some(rooms) = rooms else {
        return super::unavailable("No presence sensors are set up.");
    };
    let client = crate::http::AgentBuilder::new().timeout_connect(Duration::from_secs(2)).timeout(Duration::from_secs(3)).redirects(0).build();
    let mut sensors = Vec::new();
    for (room, entity) in rooms.iter().take(32) {
        let Some(entity) = entity.as_str().filter(|e| e.len() <= 128 && e.chars().all(|c| c.is_ascii_alphanumeric() || "_.".contains(c))) else { continue };
        let answer = client.get(&format!("{url}/api/states/{entity}")).set("Authorization", &format!("Bearer {token}")).call();
        let Some(v): Option<Value> = answer.ok().and_then(|r| r.into_json().ok()) else {
            return super::unavailable("Home Assistant does not answer.");
        };
        let occupied = match v["state"].as_str() {
            Some("on") => Some(true),
            Some("off") => Some(false),
            _ => None,
        };
        let name: String = v["attributes"]["friendly_name"].as_str().unwrap_or(entity).chars().take(64).collect();
        sensors.push(json!({"roomId": room, "name": name, "occupied": occupied, "changedAt": v["last_changed"].as_str().and_then(epoch)}));
    }
    json!({"available": true, "sensors": sensors})
}

#[cfg(test)]
#[path = "floorplan_tests.rs"]
mod tests;
