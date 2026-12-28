//! Ports with their history, sensors, fan and CPU frequency, Wi-Fi scan and the services the
//! report on any machine; nothing about one particular box is assumed.
//!
//! * `GET /api/hardware`: ports, temperatures, fan, CPU frequency, connection count
//! * `GET /api/hardware/history?port=lan1`
//! * `GET /api/hardware/radio`, `POST /api/hardware/scan` `{}`
//! * `POST /api/hardware/fan` `{"mode": "auto"|"full"|"manual", "duty"?, "token"}`
//! * `POST /api/hardware/governor` `{"governor", "token"}`
//! * `GET /api/hardware/services`, `POST /api/hardware/services` (a service),
//!   `/services/delete` `{"id", "token"}`
//!
//! A value that cannot be read is `null`. A fan set by hand goes back to automatic when the
//! machine gets hot or no temperature can be read.

use super::safety::confirmed;
use super::{lock, network, ubus, Answer, Cache};
use crate::server::host::valid_mac;
use crate::server::http::{parse_query, Reply};
use crate::server::{Host, Shared};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const STEP: Duration = Duration::from_secs(30);
/// Six hours of samples.
const KEPT: usize = 720;
const MAX_PORTS: usize = 32;
/// From this temperature on the fan is not left to a fixed setting.
const HOT_C: f64 = 75.0;
/// A fan set by hand never turns slower than this.
const MIN_DUTY: u64 = 35;
/// What the fan was set to before it was set by hand; in memory on OpenWrt.
const FAN_FILE: &str = "tmp/rustylab-fan";
const SERVICES_FILE: &str = "etc/rustylab-services.json";
const PROTOCOLS: [&str; 6] = ["http", "https", "tcp", "udp", "ssh", "smb"];
const MAX_SERVICES: usize = 256;

type Sample = Option<(Option<f32>, Option<f32>)>;

#[derive(Default)]
struct History {
    at: Option<Instant>,
    counted: HashMap<String, (Option<u64>, Option<u64>)>,
    ports: HashMap<String, VecDeque<Sample>>,
}

#[derive(Default)]
pub(super) struct State {
    status: Cache<Value>,
    history: Mutex<History>,
    scan: Mutex<Option<(Instant, Value)>>,
    scanning: AtomicBool,
    /// Held while the list of services is changed.
    services: Mutex<()>,
}

fn number(h: &Host, path: &str) -> Option<u64> {
    h.read(path)?.trim().parse().ok()
}

fn text(h: &Host, path: &str) -> Option<String> {
    Some(h.read(path)?.trim().to_string()).filter(|s| !s.is_empty())
}

/// Folders of `dir` below the root, in order.
fn entries(h: &Host, dir: &str) -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(h.root.join(dir)).into_iter().flatten().filter_map(|e| e.ok()?.file_name().into_string().ok()).collect();
    all.sort();
    all
}

fn valid_port(s: &str) -> bool {
    !s.is_empty() && s.len() <= 15 && !s.starts_with('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

// ---- sensors, fan, CPU

fn temperatures(h: &Host) -> Vec<Value> {
    let mut all = Vec::new();
    for chip in entries(h, "sys/class/hwmon") {
        let dir = format!("sys/class/hwmon/{chip}");
        let name = text(h, &format!("{dir}/name")).unwrap_or(chip);
        for i in 1..=16 {
            let Some(milli) = text(h, &format!("{dir}/temp{i}_input")).and_then(|t| t.parse::<i64>().ok()) else { continue };
            let c = milli as f64 / 1000.0;
            // sensors that are not wired up report nonsense
            if (-30.0..150.0).contains(&c) {
                all.push(json!({"chip": name, "label": text(h, &format!("{dir}/temp{i}_label")), "celsius": c}));
            }
        }
    }
    if all.is_empty() {
        for zone in entries(h, "sys/class/thermal").into_iter().filter(|z| z.starts_with("thermal_zone")) {
            let dir = format!("sys/class/thermal/{zone}");
            if let Some(c) = number(h, &format!("{dir}/temp")).map(|m| m as f64 / 1000.0).filter(|c| *c > 0.0 && *c < 150.0) {
                all.push(json!({"chip": text(h, &format!("{dir}/type")).unwrap_or(zone), "label": null, "celsius": c}));
            }
        }
    }
    all
}

fn hottest(h: &Host) -> Option<f64> {
    temperatures(h).iter().filter_map(|t| t["celsius"].as_f64()).reduce(f64::max)
}

/// The first chip with a fan that turns or can be set.
fn fan_dir(h: &Host) -> Option<String> {
    entries(h, "sys/class/hwmon").into_iter().map(|c| format!("sys/class/hwmon/{c}")).find(|d| h.read(&format!("{d}/fan1_input")).is_some() || h.read(&format!("{d}/pwm1")).is_some())
}

fn fan(h: &Host) -> Value {
    let Some(dir) = fan_dir(h) else { return json!({"available": false}) };
    let pwm = number(h, &format!("{dir}/pwm1"));
    let enable = number(h, &format!("{dir}/pwm1_enable"));
    let mode = enable.map(|e| match e {
        0 => "full",
        1 => "manual",
        _ => "auto",
    });
    // `full` here is manual at the top, which every driver knows
    let mode = if mode == Some("manual") && pwm == Some(255) { Some("full") } else { mode };
    json!({
        "available": true, "chip": text(h, &format!("{dir}/name")), "rpm": number(h, &format!("{dir}/fan1_input")),
        "duty_pct": pwm.map(|p| (p * 100 + 127) / 255), "mode": mode,
        "adjustable": pwm.is_some() && enable.is_some(), "min_duty_pct": MIN_DUTY, "hot_c": HOT_C,
    })
}

fn write(h: &Host, path: &str, value: &str) -> Result<(), String> {
    std::fs::write(h.root.join(path), value).map_err(|_| "The setting could not be written.".to_string())
}

/// Back to what the machine did on its own.
fn automatic(h: &Host) -> Result<(), String> {
    let dir = fan_dir(h).ok_or("This machine has no fan that can be set.")?;
    let before = number(h, FAN_FILE).filter(|b| *b >= 2).unwrap_or(2);
    write(h, &format!("{dir}/pwm1_enable"), &before.to_string())?;
    let _ = std::fs::remove_file(h.root.join(FAN_FILE));
    Ok(())
}

fn set_fan(h: &Host, mode: &str, duty: Option<u64>) -> Result<(), String> {
    let dir = fan_dir(h).ok_or("This machine has no fan that can be set.")?;
    let (pwm, enable) = (format!("{dir}/pwm1"), format!("{dir}/pwm1_enable"));
    let now = number(h, &enable).filter(|_| h.read(&pwm).is_some()).ok_or("This machine has no fan that can be set.")?;
    let duty = match mode {
        "auto" => return automatic(h),
        "full" => 100,
        "manual" => duty.filter(|d| (MIN_DUTY..=100).contains(d)).ok_or("bad fan speed")?,
        _ => return Err("bad fan mode".into()),
    };
    if duty < 100 && hottest(h).is_none_or(|c| c >= HOT_C) {
        return Err("The machine is too hot, or its temperature cannot be read.".into());
    }
    if now >= 2 {
        write(h, FAN_FILE, &now.to_string())?;
    }
    write(h, &enable, "1")?;
    write(h, &pwm, &((duty * 255 + 50) / 100).to_string()).inspect_err(|_| {
        let _ = automatic(h);
    })
}

/// A fan set by hand is given back when it gets hot.
fn guard(h: &Host) {
    let Some(dir) = fan_dir(h) else { return };
    if h.read(FAN_FILE).is_none() {
        return;
    }
    if number(h, &format!("{dir}/pwm1")).is_some_and(|p| p < 255) && hottest(h).is_none_or(|c| c >= HOT_C) {
        let _ = automatic(h);
    }
}

const CPUS: &str = "sys/devices/system/cpu";

fn cpus(h: &Host) -> Vec<String> {
    entries(h, CPUS).into_iter().filter(|n| n.strip_prefix("cpu").is_some_and(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit()))).collect()
}

fn cpu(h: &Host) -> Value {
    let cpus = cpus(h);
    let first = format!("{CPUS}/cpu0/cpufreq");
    let available: Vec<String> = text(h, &format!("{first}/scaling_available_governors")).map_or_else(Vec::new, |t| t.split_whitespace().map(String::from).collect());
    json!({
        "cores": (!cpus.is_empty()).then_some(cpus.len()),
        "governor": text(h, &format!("{first}/scaling_governor")), "governors": available,
        "mhz": number(h, &format!("{first}/scaling_cur_freq")).map(|k| k / 1000),
    })
}

fn set_governor(h: &Host, governor: &str) -> Result<(), String> {
    if !cpu(h)["governors"].as_array().is_some_and(|a| a.iter().any(|g| g == governor)) {
        return Err("This machine does not offer that setting.".into());
    }
    for c in cpus(h) {
        let path = format!("{CPUS}/{c}/cpufreq/scaling_governor");
        if h.read(&path).is_some() {
            write(h, &path, governor)?;
        }
    }
    Ok(())
}

// ---- ports

fn status(sh: &Shared) -> Value {
    let h = &sh.host;
    let mut ports = network::physical_ports(sh);
    for p in ports.as_array_mut().into_iter().flatten() {
        let Some(name) = p["name"].as_str().filter(|n| valid_port(n)).map(String::from) else { continue };
        for key in ["rx_errors", "tx_errors", "rx_crc_errors"] {
            p[key] = number(h, &format!("sys/class/net/{name}/statistics/{key}")).into();
        }
    }
    json!({
        "ports": ports, "temperatures": temperatures(h), "fan": fan(h), "cpu": cpu(h),
        "conntrack": {"count": number(h, "proc/sys/net/netfilter/nf_conntrack_count"), "max": number(h, "proc/sys/net/netfilter/nf_conntrack_max")},
    })
}

/// One sample of every port's counters; a gap where they cannot be read.
fn sample(sh: &Shared, names: &[String], now: Instant) {
    let mut history = lock(&sh.api.hardware.history);
    let secs = history.at.map(|at| now.duration_since(at).as_secs_f64()).filter(|s| (1.0..120.0).contains(s));
    history.at = Some(now);
    for name in names {
        let count = |k: &str| number(&sh.host, &format!("sys/class/net/{name}/statistics/{k}"));
        let read = (count("rx_bytes"), count("tx_bytes"));
        let old = history.counted.insert(name.clone(), read);
        let speed = |new: Option<u64>, old: Option<u64>| Some((new?.checked_sub(old?)? as f64 * 8.0 / 1e6 / secs?) as f32);
        let point = old.and_then(|o| secs.map(|_| (speed(read.0, o.0), speed(read.1, o.1))));
        let line = history.ports.entry(name.clone()).or_default();
        line.push_back(point);
        if line.len() > KEPT {
            line.pop_front();
        }
    }
}

/// Keeps the history of the ports and watches a fan set by hand.
pub(in crate::server) fn watch(sh: &Shared) {
    let mut names = Vec::new();
    for round in 0u32.. {
        // the list of ports rarely changes
        if round % 20 == 0 || names.is_empty() {
            let ports = network::physical_ports(sh);
            names = ports.as_array().into_iter().flatten().filter_map(|p| p["name"].as_str().filter(|n| valid_port(n)).map(String::from)).take(MAX_PORTS).collect();
        }
        sample(sh, &names, Instant::now());
        guard(&sh.host);
        std::thread::sleep(STEP);
    }
}

fn history(sh: &Shared, port: &str) -> Value {
    let history = lock(&sh.api.hardware.history);
    let samples: Vec<Value> = history.ports.get(port).into_iter().flatten().map(|s| s.map_or(Value::Null, |(rx, tx)| json!([rx, tx]))).collect();
    json!({"port": port, "step_s": STEP.as_secs(), "samples": samples})
}

// ---- Wi-Fi scan. The wireless status holds passwords: only named fields are read.

/// (radio, interface, band) of every radio with an interface.
fn radios(h: &Host) -> Result<Vec<(String, String, Option<&'static str>)>, &'static str> {
    let status = ubus(h, "network.wireless", "status", None, Duration::from_secs(10), "This router has no Wi-Fi, or its Wi-Fi support is not installed.")?;
    Ok(status
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, r)| {
            let ifname = r["interfaces"].as_array()?.iter().find_map(|i| i["ifname"].as_str().filter(|n| valid_port(n)))?;
            let band = match r["config"]["band"].as_str() {
                Some("2g") => Some("2.4 GHz"),
                Some("5g") => Some("5 GHz"),
                Some("6g") => Some("6 GHz"),
                _ => None,
            };
            Some((name.clone(), ifname.to_string(), band))
        })
        .take(8)
        .collect())
}

fn neighbour(n: &Value) -> Option<Value> {
    let channel = n["channel"].as_u64()?;
    let bssid = n["bssid"].as_str().filter(|m| valid_mac(m))?;
    let ssid: String = n["ssid"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(32).collect();
    let signal = crate::openwrt::dbm(&n["signal"]);
    Some(json!({"ssid": ssid, "bssid": bssid.to_uppercase(), "channel": channel, "signal_dbm": signal}))
}

fn call(h: &Host, method: &str, device: &str, secs: u64) -> Option<Value> {
    ubus(h, "iwinfo", method, Some(&json!({"device": device})), Duration::from_secs(secs), "").ok()
}

fn radio(sh: &Shared) -> Value {
    let h = &sh.host;
    let list = match radios(h) {
        Ok(l) => l,
        Err(e) => return super::unavailable(e),
    };
    let kept = lock(&sh.api.hardware.scan).clone();
    let all: Vec<Value> = list
        .into_iter()
        .map(|(name, ifname, band)| {
            let info = call(h, "info", &ifname, 5).unwrap_or(Value::Null);
            let found = kept.as_ref().and_then(|(_, v)| v[&name].as_array());
            json!({
                "name": name, "band": band, "channel": info["channel"].as_u64(), "width": info["htmode"].as_str().filter(|m| m.len() <= 8),
                "txpower_dbm": info["txpower"].as_i64(), "noise_dbm": crate::openwrt::dbm(&info["noise"]),
                "bitrate_mbps": info["bitrate"].as_f64().filter(|r| *r > 0.0).map(|r| r / 1000.0), "neighbours": found,
            })
        })
        .collect();
    json!({
        "available": true, "radios": all, "scanning": sh.api.hardware.scanning.load(Ordering::SeqCst),
        "scanned_s": kept.map(|(at, _)| at.elapsed().as_secs()),
    })
}

fn scan(sh: &Shared) -> Result<(), String> {
    let kept = &sh.api.hardware;
    if kept.scanning.swap(true, Ordering::SeqCst) {
        return Err("A scan is already running.".into());
    }
    let result = radios(&sh.host).map_err(String::from).and_then(|list| {
        let mut all = Map::new();
        for (name, ifname, _) in list {
            if let Some(found) = call(&sh.host, "scan", &ifname, 20).and_then(|v| v["results"].as_array().map(|a| a.iter().take(128).filter_map(neighbour).collect::<Vec<_>>())) {
                all.insert(name, found.into());
            }
        }
        if all.is_empty() {
            return Err("No radio answered the scan.".into());
        }
        *lock(&kept.scan) = Some((Instant::now(), all.into()));
        Ok(())
    });
    kept.scanning.store(false, Ordering::SeqCst);
    result
}

// ---- services of hosts

fn saved(h: &Host) -> Result<Vec<Value>, String> {
    match h.read(SERVICES_FILE) {
        None if !h.root.join(SERVICES_FILE).exists() => Ok(Vec::new()),
        // never write over a list that cannot be read
        other => other.and_then(|t| serde_json::from_str(&t).ok()).ok_or_else(|| "The list of services is damaged and is not changed.".into()),
    }
}

fn save(h: &Host, all: &[Value]) -> Result<(), String> {
    let path = h.root.join(SERVICES_FILE);
    let next = path.with_extension("new");
    std::fs::write(&next, Value::from(all.to_vec()).to_string()).and_then(|()| std::fs::rename(&next, &path)).map_err(|_| "The setting could not be written.".into())
}

/// The list with the address of each host, as the leases know it now.
fn services(h: &Host) -> Value {
    let all = match saved(h) {
        Ok(a) => a,
        Err(e) => return super::unavailable(&e),
    };
    let leases = crate::openwrt::parse_leases(&h.read_bounded("/tmp/dhcp.leases", 1 << 20));
    let lan = h.runner.run("ip", &["-4", "-o", "addr", "show", "dev", &h.lan]).ok().and_then(|t| crate::server::host::parse_ip_addr(&t));
    let all: Vec<Value> = all
        .into_iter()
        .map(|mut s| {
            let mac = s["mac"].as_str().unwrap_or("").to_string();
            let lease = leases.iter().find(|l| l.mac.eq_ignore_ascii_case(&mac));
            s["ip"] = if mac.is_empty() { lan.clone().into() } else { lease.map(|l| l.ip.clone()).into() };
            s["host"] = lease.map(|l| l.hostname.clone()).into();
            s
        })
        .collect();
    json!({"available": true, "services": all})
}

fn put_service(sh: &Shared, body: &Value) -> Result<(), String> {
    let field = |k: &str| body[k].as_str().unwrap_or("").trim().to_string();
    let plain = |s: &str, max: usize| s.chars().count() <= max && !s.chars().any(char::is_control);
    let (name, protocol, path, note, mac) = (field("name"), field("protocol"), field("path"), field("note"), field("mac").to_uppercase());
    if name.is_empty() || !plain(&name, 64) {
        return Err("The name has to be 1 to 64 characters.".into());
    }
    let port = body["port"].as_u64().filter(|p| (1..=65535).contains(p)).ok_or("The port has to be between 1 and 65535.")?;
    if !PROTOCOLS.contains(&protocol.as_str()) {
        return Err("Unknown protocol.".into());
    }
    if !path.is_empty() && (!path.starts_with('/') || !plain(&path, 128) || path.contains(' ')) {
        return Err("The path has to start with / and contain no spaces.".into());
    }
    if !plain(&note, 160) {
        return Err("The note is too long.".into());
    }
    if !mac.is_empty() && !valid_mac(&mac) {
        return Err("bad MAC address".into());
    }
    let _guard = lock(&sh.api.hardware.services);
    let mut all = saved(&sh.host)?;
    let id = body["id"].as_u64();
    if all.iter().any(|s| s["id"].as_u64() != id && s["mac"] == mac.as_str() && s["port"] == port && s["path"] == path.as_str()) {
        return Err("This host already has a service on that port and path.".into());
    }
    let mut entry = json!({"name": name, "protocol": protocol, "port": port, "path": path, "note": note, "mac": mac});
    match id {
        Some(id) => {
            let place = all.iter().position(|s| s["id"] == id).ok_or("There is no such service.")?;
            entry["id"] = id.into();
            all[place] = entry;
        }
        None => {
            if all.len() >= MAX_SERVICES {
                return Err("The list of services is full.".into());
            }
            entry["id"] = (all.iter().filter_map(|s| s["id"].as_u64()).max().unwrap_or(0) + 1).into();
            all.push(entry);
        }
    }
    save(&sh.host, &all)
}

fn delete_service(sh: &Shared, id: u64) -> Result<(), String> {
    let _guard = lock(&sh.api.hardware.services);
    let mut all = saved(&sh.host)?;
    let before = all.len();
    all.retain(|s| s["id"] != id);
    if all.len() == before {
        return Err("There is no such service.".into());
    }
    save(&sh.host, &all)
}

pub(super) fn get(sh: &Arc<Shared>, path: &str, query: &str) -> Option<Answer> {
    let v = match path {
        "/api/hardware" => sh.api.hardware.status.get(|| status(sh)),
        "/api/hardware/history" => {
            let query = parse_query(query);
            let port = query.and_then(|mut q| q.remove("port")).unwrap_or_default();
            history(sh, &port)
        }
        "/api/hardware/radio" => radio(sh),
        "/api/hardware/services" => services(&sh.host),
        _ => return None,
    };
    Some(Ok(Reply::json(v)))
}

pub(super) fn post(sh: &Shared, path: &str, body: &Value, from: IpAddr) -> Option<Result<(), String>> {
    let word = |k: &str| body[k].as_str().unwrap_or("");
    let done = match path {
        "/api/hardware/scan" => scan(sh),
        "/api/hardware/fan" => confirmed(sh, body, "hardware.fan", word("mode"), from).and_then(|()| set_fan(&sh.host, word("mode"), body["duty"].as_u64())),
        "/api/hardware/governor" => confirmed(sh, body, "hardware.governor", word("governor"), from).and_then(|()| set_governor(&sh.host, word("governor"))),
        "/api/hardware/services" => put_service(sh, body),
        "/api/hardware/services/delete" => {
            let id = body["id"].as_u64().unwrap_or(0);
            confirmed(sh, body, "hardware.service.delete", &id.to_string(), from).and_then(|()| delete_service(sh, id))
        }
        _ => return None,
    };
    sh.api.hardware.status.clear();
    Some(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::api::testing::{post, put, Fake};
    use crate::server::testkit::get_json;

    const DEVICES: &str = r#"{"lan1":{"devtype":"dsa","type":"Network device","carrier":true,"speed":"1000F","up":true,"statistics":{"rx_bytes":10,"tx_bytes":20}},"br-lan":{"devtype":"bridge","type":"Bridge"}}"#;
    const WIFI: &str = r#"{"radio0":{"config":{"band":"5g","key":"secret-key"},"interfaces":[{"ifname":"phy0-ap0","config":{"key":"secret-key"}}]}}"#;
    const SCAN: &str = r#"ubus call iwinfo scan {"device":"phy0-ap0"}"#;

    #[test]
    fn ports_sensors_and_the_fan() {
        let fake = Fake::default().on("ubus call network.device status", DEVICES);
        let (addr, sh) = fake.serve("hardware-ports");
        let dir = "sys/class/hwmon/hwmon0";
        for (file, text) in [("name", "test-chip\n"), ("temp1_input", "41000\n"), ("fan1_input", "900\n"), ("pwm1", "128\n"), ("pwm1_enable", "2\n")] {
            put(&sh, &format!("{dir}/{file}"), text);
        }
        put(&sh, "sys/class/net/lan1/statistics/rx_crc_errors", "3\n");
        let v = get_json(addr, "/api/hardware");
        assert_eq!(v["ports"].as_array().unwrap().len(), 1);
        assert_eq!((&v["ports"][0]["rx_crc_errors"], &v["ports"][0]["rx_errors"]), (&json!(3), &Value::Null));
        assert_eq!((&v["fan"]["rpm"], &v["fan"]["mode"], &v["temperatures"][0]["celsius"]), (&json!(900), &json!("auto"), &json!(41.0)));
        // no token, nothing written
        assert_ne!(post(addr, "/api/hardware/fan", json!({"mode": "full"})).0, 200);
        assert_eq!(number(&sh.host, &format!("{dir}/pwm1")), Some(128));
        assert!(set_fan(&sh.host, "manual", Some(10)).is_err());
        set_fan(&sh.host, "manual", Some(50)).unwrap();
        assert_eq!((number(&sh.host, &format!("{dir}/pwm1")), number(&sh.host, &format!("{dir}/pwm1_enable"))), (Some(128), Some(1)));
        // it gets hot: the machine takes its fan back
        put(&sh, &format!("{dir}/temp1_input"), "80000\n");
        guard(&sh.host);
        assert_eq!(number(&sh.host, &format!("{dir}/pwm1_enable")), Some(2));
        assert!(set_fan(&sh.host, "manual", Some(50)).is_err());

        let names = vec!["lan1".to_string()];
        put(&sh, "sys/class/net/lan1/statistics/rx_bytes", "0\n");
        let start = Instant::now();
        sample(&sh, &names, start);
        put(&sh, "sys/class/net/lan1/statistics/rx_bytes", "3750000\n");
        sample(&sh, &names, start + STEP);
        let h = get_json(addr, "/api/hardware/history?port=lan1");
        // the agent may have taken its own first sample before
        assert_eq!(h["samples"].as_array().unwrap().last(), Some(&json!([1.0, null])));
    }

    #[test]
    fn a_scan_passes_on_no_passwords() {
        let fake = Fake::default()
            .on("ubus call network.wireless status", WIFI)
            .on(SCAN, r#"{"results":[{"ssid":"next door","bssid":"02:00:00:00:00:09","channel":36,"signal":-70}]}"#);
        let (addr, _) = fake.serve("hardware-scan");
        assert_eq!(get_json(addr, "/api/hardware/radio")["radios"][0]["neighbours"], Value::Null);
        assert_eq!(post(addr, "/api/hardware/scan", json!({})).0, 200);
        let v = get_json(addr, "/api/hardware/radio");
        assert_eq!(v["radios"][0]["neighbours"][0]["channel"], 36);
        assert!(!v.to_string().contains("secret-key"));
    }

    #[test]
    fn services_are_checked_and_kept() {
        let (addr, sh) = Fake::default().serve("hardware-services");
        put(&sh, "etc/keep", "");
        let service = json!({"name": "Media", "protocol": "http", "port": 8096, "path": "/web", "mac": "02:4c:ab:00:00:0a"});
        assert_eq!(post(addr, "/api/hardware/services", service.clone()).0, 200);
        assert_ne!(post(addr, "/api/hardware/services", service).0, 200);
        assert_ne!(post(addr, "/api/hardware/services", json!({"name": "x", "protocol": "file", "port": 1})).0, 200);
        let v = get_json(addr, "/api/hardware/services");
        assert_eq!((&v["services"][0]["ip"], &v["services"][0]["host"]), (&json!("192.168.1.10"), &json!("studio-mac")));
        assert_ne!(post(addr, "/api/hardware/services/delete", json!({"id": 1})).0, 200);
        delete_service(&sh, 1).unwrap();
        assert_eq!(get_json(addr, "/api/hardware/services")["services"], json!([]));
    }
}
