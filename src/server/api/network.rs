//! Interfaces, ports, Wi-Fi and the firewall rules made here, and the ports and Wi-Fi as the
//! window app knows them (`openwrt::Hardware`, a part of `/api/snapshot`).

use super::{lock, reason, ubus, unavailable, Answer, Cache};
use crate::openwrt::{self, dbm, Hardware, Missing, Port, Station, WifiNetwork, HARDWARE_EVERY};
use crate::server::host::valid_mac;
use crate::server::http::Reply;
use crate::server::{Host, Shared};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ASK: Duration = Duration::from_secs(10);
/// Most Wi-Fi networks asked about, each needs two commands.
const MAX_NETWORKS: usize = 32;

#[derive(Default)]
pub(super) struct State {
    pub(super) interfaces: Cache<Value>,
    ports: Cache<Value>,
    /// Byte counters of the reading before, for the speed of each port.
    counted: Mutex<Option<(Instant, HashMap<String, Counters>)>>,
    pub(super) wireless: Cache<Value>,
    pub(super) firewall: Cache<Value>,
    /// The window app's reading, when its counters were read, and whether one is under way.
    hardware: Mutex<Option<(Instant, Instant, Value)>>,
    reading: AtomicBool,
}

/// Received and sent bytes.
type Counters = (Option<u64>, Option<u64>);

pub(super) fn get(sh: &Arc<Shared>, path: &str) -> Option<Answer> {
    let (kept, h) = (&sh.api.network, &sh.host);
    let v = match path {
        "/api/network" => kept.interfaces.get(|| interfaces(h)),
        "/api/ports" => kept.ports.get(|| ports(h, &mut lock(&kept.counted))),
        "/api/wireless" => kept.wireless.get(|| wireless(h)),
        "/api/firewall" => kept.firewall.get(|| firewall(h)),
        _ => return None,
    };
    Some(Ok(Reply::json(v)))
}

/// The Wi-Fi as `/api/wireless` answers it, for the list of devices.
pub(super) fn wireless_value(sh: &Shared) -> Value {
    sh.api.network.wireless.get(|| wireless(&sh.host))
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// Device names from the DHCP leases, by MAC address in capitals.
fn names(h: &Host) -> HashMap<String, String> {
    let leases = openwrt::parse_leases(&h.read_bounded("/tmp/dhcp.leases", 1 << 20));
    // a lease without a name carries the address in its place
    leases.into_iter().filter(|l| l.hostname != l.ip).map(|l| (l.mac.to_uppercase(), l.hostname)).collect()
}

// ---- interfaces

fn interfaces(h: &Host) -> Value {
    match ubus(h, "network.interface", "dump", None, ASK, "This device does not run OpenWrt's network service.") {
        Ok(v) if v["interface"].is_array() => json!({"available": true, "interfaces": list(&v, "interface").iter().map(interface).collect::<Vec<_>>()}),
        Ok(_) => unavailable("The router's answer could not be read."),
        Err(e) => unavailable(e),
    }
}

fn interface(i: &Value) -> Value {
    let address = |a: &Value| Some(match a["mask"].as_u64() {
        Some(mask) => format!("{}/{mask}", a["address"].as_str()?),
        None => a["address"].as_str()?.to_string(),
    });
    let ipv4: Vec<String> = list(i, "ipv4-address").iter().filter_map(address).collect();
    // the address a home network got out of the provider's prefix is only listed with the prefix
    let ipv6: Vec<String> = list(i, "ipv6-address").iter().chain(list(i, "ipv6-prefix-assignment").iter().map(|p| &p["local-address"])).filter_map(address).collect();
    let gateway = |any: &str| {
        let default = list(i, "route").iter().find(|r| r["target"] == any && r["mask"] == 0)?;
        default["nexthop"].as_str().filter(|n| *n != any)
    };
    let dns: Vec<&str> = list(i, "dns-server").iter().filter_map(Value::as_str).collect();
    json!({
        "name": i["interface"].as_str(), "proto": i["proto"].as_str(), "up": i["up"].as_bool(), "uptime_s": i["uptime"].as_u64(),
        "device": i["l3_device"].as_str().or(i["device"].as_str()), "ipv4": ipv4, "ipv6": ipv6,
        "gateway": gateway("0.0.0.0").or_else(|| gateway("::")), "dns": dns,
    })
}

// ---- ports

/// The sockets among the devices of `/api/ports`; empty when they cannot be told.
pub(super) fn physical_ports(sh: &Shared) -> Value {
    let kept = &sh.api.network;
    let all = kept.ports.get(|| ports(&sh.host, &mut lock(&kept.counted)));
    list(&all, "ports").iter().filter(|p| p["physical"] == true).cloned().collect()
}

fn ports(h: &Host, before: &mut Option<(Instant, HashMap<String, Counters>)>) -> Value {
    let v = match ubus(h, "network.device", "status", None, ASK, "This device does not run OpenWrt's network service.") {
        Ok(v) => v,
        Err(e) => return unavailable(e),
    };
    let wan = ubus(h, "network.interface.wan", "status", None, ASK, "").unwrap_or(Value::Null);
    let wan = wan["device"].as_str().and_then(|d| d.split('.').next());
    let now = Instant::now();
    let last = before.take().map(|(at, c)| (now.duration_since(at).as_secs_f64(), c)).filter(|(s, _)| (1.0..60.0).contains(s));
    let mut counted = HashMap::new();
    let sockets = Sockets::of(&v, wan);
    // loopback is no port
    let mut list: Vec<(&String, &Value)> = v.as_object().into_iter().flatten().filter(|(n, _)| *n != "lo").collect();
    list.sort_by_cached_key(|(n, _)| in_order(n));
    let list: Vec<Value> = list
        .into_iter()
        .map(|(name, d)| {
            let count = |k: &str| d["statistics"][k].as_u64();
            let bytes = (count("rx_bytes"), count("tx_bytes"));
            counted.insert(name.clone(), bytes);
            let old = last.as_ref().and_then(|(s, c)| Some((*s, *c.get(name)?)));
            // a counter that went back started anew
            let speed = |now: Option<u64>, side: fn(Counters) -> Option<u64>| old.and_then(|(s, c)| Some(now?.checked_sub(side(c)?)? as f64 * 8.0 / 1e6 / s));
            let up = d["carrier"] == true;
            let (link, duplex) = d["speed"].as_str().filter(|_| up).map(link_speed).unwrap_or((None, None));
            json!({
                "name": name, "kind": d["devtype"].as_str().or(d["type"].as_str()), "physical": sockets.has(name, d), "wan": wan == Some(name),
                "up": d["up"].as_bool(), "carrier": d["carrier"].as_bool(), "speed_mbps": link, "duplex": duplex, "rx_bytes": bytes.0, "tx_bytes": bytes.1,
                "rx_mbps": speed(bytes.0, |c| c.0), "tx_mbps": speed(bytes.1, |c| c.1),
            })
        })
        .collect();
    *before = Some((now, counted));
    json!({"available": true, "ports": list})
}

/// `lan10` after `lan2`.
fn in_order(name: &str) -> (String, u32) {
    let word = name.trim_end_matches(|c: char| c.is_ascii_digit());
    (word.to_string(), name.strip_prefix(word).and_then(|n| n.parse().ok()).unwrap_or(0))
}

/// Which devices are sockets one can plug a cable into. The same rules as in the window app.
struct Sockets<'a> {
    /// On routers with a built-in switch these lead to the switch.
    inside: Vec<&'a str>,
    /// OpenWrt 22.03 does not name them: then only the WAN is sure to be a socket of its own.
    unnamed: bool,
    wan: Option<&'a str>,
}

impl<'a> Sockets<'a> {
    fn of(all: &'a Value, wan: Option<&'a str>) -> Self {
        let each = || all.as_object().into_iter().flatten().map(|(_, d)| d);
        let inside: Vec<&str> = each().filter_map(|d| d["conduit"].as_str()).collect();
        Sockets { unnamed: inside.is_empty() && each().any(|d| d["devtype"] == "dsa"), inside, wan }
    }

    fn has(&self, name: &str, d: &Value) -> bool {
        // virtual devices claim to be Ethernet too, but list no link modes; so do the network
        // cards of virtual machines, which are known by their names
        let modes = !list(d, "link-supported").is_empty();
        let named = ["eth", "en", "lan", "wan"].iter().any(|n| name.starts_with(n));
        let socket = match d["devtype"].as_str() {
            Some("dsa") => true,
            Some("ethernet") if self.unnamed => self.wan == Some(name),
            Some("ethernet") => modes || named,
            Some(_) => false,
            None => modes || (named && !name.contains('.')),
        };
        socket && d["type"].as_str().is_none_or(|t| t == "Network device") && !self.inside.contains(&name)
    }
}

/// `1000F` is 1000 Mbps in both directions at once, `-1F` a port that does not know.
fn link_speed(s: &str) -> (Option<u32>, Option<&'static str>) {
    let (number, duplex) = match (s.strip_suffix('F'), s.strip_suffix('H')) {
        (Some(n), _) => (n, Some("full")),
        (_, Some(n)) => (n, Some("half")),
        _ => (s, None),
    };
    match number.parse::<u32>() {
        Ok(n) if n > 0 => (Some(n), duplex),
        _ => (None, None),
    }
}

// ---- Wi-Fi. The status contains the passwords: only named fields go into the answer.

fn valid_ifname(s: &str) -> bool {
    !s.is_empty() && s.len() <= 15 && !s.starts_with(['-', '.']) && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// A number, also when it is written as text. `auto` is none.
fn channel(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok()).filter(|n| (1..1000).contains(n))
}

fn wireless(h: &Host) -> Value {
    let status = match ubus(h, "network.wireless", "status", None, ASK, "This router has no Wi-Fi, or its Wi-Fi support is not installed.") {
        Ok(v) => v,
        Err(e) => return unavailable(e),
    };
    let names = names(h);
    let mut left = MAX_NETWORKS;
    let radios: Vec<Value> = status.as_object().into_iter().flatten().map(|(name, r)| radio(h, name, r, &names, &mut left)).collect();
    json!({"available": true, "radios": radios})
}

fn radio(h: &Host, name: &str, r: &Value, names: &HashMap<String, String>, left: &mut usize) -> Value {
    let set = &r["config"];
    let mut used = None;
    let mut networks = Vec::new();
    for n in list(r, "interfaces") {
        let (net, seen) = network(h, n, names, left);
        used = used.or(seen);
        networks.push(net);
    }
    let band = match (set["band"].as_str(), set["hwmode"].as_str()) {
        (Some("2g"), _) | (None, Some("11b" | "11g")) => Some("2.4 GHz"),
        (Some("5g"), _) | (None, Some("11a")) => Some("5 GHz"),
        (Some("6g"), _) => Some("6 GHz"),
        (Some("60g"), _) | (None, Some("11ad")) => Some("60 GHz"),
        _ => None,
    };
    json!({"name": name, "up": r["up"].as_bool(), "disabled": r["disabled"].as_bool(), "band": band,
        "channel": used.or_else(|| channel(&set["channel"])), "width_mhz": set["htmode"].as_str().and_then(width), "networks": networks})
}

/// `HE80` is 80 MHz wide, `HT40+` 40.
fn width(mode: &str) -> Option<u32> {
    match mode.trim_start_matches(|c: char| c.is_ascii_alphabetic()).trim_end_matches(['+', '-']) {
        "80+80" => Some(160),
        "" if mode == "NOHT" => Some(20),
        n => n.parse().ok().filter(|n| [20, 40, 80, 160, 320].contains(n)),
    }
}

/// One network and the channel it is on right now.
fn network(h: &Host, n: &Value, names: &HashMap<String, String>, left: &mut usize) -> (Value, Option<u64>) {
    let set = &n["config"];
    let mode = set["mode"].as_str();
    let ifname = n["ifname"].as_str().filter(|i| valid_ifname(i));
    let mut ask = |method: &str| {
        // after a command that hung, the others are not tried
        let device = json!({"device": ifname?});
        if *left == 0 {
            return None;
        }
        let answer = ubus(h, "iwinfo", method, Some(&device), Duration::from_secs(5), "");
        if answer.as_ref().is_err_and(|e| !e.is_empty()) {
            *left = 0;
        }
        answer.ok()
    };
    let info = ask("info").unwrap_or(Value::Null);
    let clients: Option<Vec<Value>> = match mode {
        // connected to somebody else's network: the one station listed is that access point
        Some("sta") => Some(vec![]),
        _ => ask("assoclist").and_then(|a| Some(a["results"].as_array()?.iter().filter_map(|c| client(c, names)).collect())),
    };
    *left = left.saturating_sub(1);
    let word = |s: &&str| !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_alphanumeric() || "+_-".contains(c));
    let open = (info["encryption"]["enabled"] == false).then_some("none");
    let v = json!({
        "ifname": ifname, "ssid": set["ssid"].as_str().or(set["mesh_id"].as_str()), "mode": mode,
        "encryption": set["encryption"].as_str().filter(word).or(open),
        "signal_dbm": if mode == Some("sta") { dbm(&info["signal"]) } else { None }, "noise_dbm": dbm(&info["noise"]), "clients": clients,
    });
    (v, channel(&info["channel"]))
}

fn client(c: &Value, names: &HashMap<String, String>) -> Option<Value> {
    let mac = c["mac"].as_str().filter(|m| valid_mac(m))?.to_uppercase();
    // kbit/s; 0 is a rate that was not measured yet
    let rate = |side: &str| c[side]["rate"].as_f64().filter(|r| *r > 0.0).map(|r| r / 1000.0);
    Some(json!({"name": names.get(&mac), "signal_dbm": dbm(&c["signal"]), "rx_mbps": rate("rx"), "tx_mbps": rate("tx"), "connected_s": c["connected_time"].as_u64(), "mac": mac}))
}

// ---- the window app's reading

/// The latest reading, `null` while there is none. It is renewed apart from the request, as
/// often as the window app reads it and only while somebody asks: the once-a-second reading
/// must not wait for a slow or hanging command.
pub(super) fn hardware(sh: &Arc<Shared>) -> Value {
    let kept = &sh.api.network;
    let latest = lock(&kept.hardware).clone();
    let age = latest.as_ref().map(|(_, done, _)| done.elapsed());
    if age.is_none_or(|a| a >= HARDWARE_EVERY) && !kept.reading.swap(true, Ordering::SeqCst) {
        let own = sh.clone();
        let started = crate::server::background(move || {
            let hw = openwrt::read_hardware(|object, method, args| ask(&own.host, object, method, args));
            let v = hardware_json(&hw, hw.at.saturating_duration_since(own.began).as_millis() as u64);
            // its age counts from now: many silent interfaces make the reading itself take long
            *lock(&own.api.network.hardware) = Some((hw.at, Instant::now(), v));
            own.api.network.reading.store(false, Ordering::SeqCst);
        });
        if started.is_err() {
            kept.reading.store(false, Ordering::SeqCst);
        }
    }
    // after a long pause the old one would pass for current
    latest.filter(|(began, ..)| age.is_some_and(|a| a < HARDWARE_EVERY * 3) && began.elapsed() < HARDWARE_EVERY * 6).map_or(Value::Null, |(.., v)| v)
}

/// One ubus call on this machine, with the same reasons as over the network. What a command
/// printed is not passed on.
fn ask(h: &Host, object: &str, method: &str, args: Value) -> Result<Value, Missing> {
    // a name that is no interface is never used as an argument
    if args["device"].as_str().is_some_and(|d| !valid_ifname(d)) {
        return Err(Missing::Failed);
    }
    let run = |list: &[&str]| h.runner.run_limited("ubus", list, Duration::from_secs(5), 1 << 20);
    let text = args.to_string();
    let mut list = vec!["call", object, method];
    if args != json!({}) {
        list.push(&text);
    }
    match run(&list) {
        Ok(out) => serde_json::from_str::<Value>(&out).ok().filter(Value::is_object).ok_or(Missing::Failed),
        Err(e) if e.contains("Permission denied") || e.contains("Access denied") => Err(Missing::Denied),
        // no `ubus` at all: not OpenWrt
        Err(e) if e.starts_with("ubus: No such file") => Err(Missing::NotInstalled),
        // `ubus` says the same for a missing service and for a device it knows nothing about
        Err(e) if e.contains("Not found") && !run(&["list", object]).is_ok_and(|l| l.lines().any(|l| l == object)) => Err(Missing::NotInstalled),
        Err(_) => Err(Missing::Failed),
    }
}

/// Read back by `webapp::api::snapshot`.
fn hardware_json(hw: &Hardware, taken_ms: u64) -> Value {
    fn part<T>(all: &Result<Vec<T>, Missing>, one: impl Fn(&T) -> Value) -> Value {
        match all {
            Ok(all) => all.iter().map(one).collect(),
            Err(why) => json!({"missing": match why {
                Missing::NotInstalled => "not_installed",
                Missing::Denied => "denied",
                Missing::Failed => "failed",
            }}),
        }
    }
    let port = |p: &Port| json!({"name": p.name, "link": p.link, "speed_mbps": p.speed.map(|s| s.0), "full_duplex": p.speed.map(|s| s.1), "rx_bytes": p.rx_bytes, "tx_bytes": p.tx_bytes});
    let station = |s: &Station| json!({"mac": s.mac, "signal": s.signal, "rx_link": s.rx_link, "tx_link": s.tx_link, "rx_bytes": s.rx_bytes, "tx_bytes": s.tx_bytes});
    let network = |n: &WifiNetwork| json!({"device": n.device, "ssid": n.ssid, "mode": n.mode, "noise": n.noise, "stations": part(&n.stations, station)});
    json!({
        "taken_ms": taken_ms, "wan_port": hw.wan_port, "ports": part(&hw.ports, port),
        "radios": part(&hw.radios, |r| json!({"name": r.name, "up": r.up, "band": r.band, "channel": r.channel, "width_mhz": r.width_mhz, "networks": r.networks.iter().map(network).collect::<Vec<_>>()})),
    })
}

// ---- firewall

fn firewall(h: &Host) -> Value {
    match h.runner.run_limited("uci", &["show", "firewall"], ASK, 1 << 20) {
        Ok(text) => json!({"available": true, "rules": rules(&text, &names(h))}),
        Err(e) => unavailable(reason(&e, "The firewall settings could not be read.")),
    }
}

/// Values of a uci line: `'a' 'b'`, with a quote inside written as `'\''`.
fn uci_values(s: &str) -> Vec<String> {
    let (mut out, mut word, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => (quoted, any) = (!quoted, true),
            '\\' if !quoted => word.extend(chars.next()),
            c if c.is_whitespace() && !quoted => {
                if any || !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
                any = false;
            }
            c => word.push(c),
        }
    }
    if any || !word.is_empty() {
        out.push(word);
    }
    out
}

/// Only sections named by this program.
fn rules(text: &str, names: &HashMap<String, String>) -> Vec<Value> {
    let mut found: BTreeMap<&str, HashMap<&str, String>> = BTreeMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.strip_prefix("firewall.").and_then(|l| l.split_once('=')) else { continue };
        let (section, option) = key.split_once('.').unwrap_or((key, ""));
        if section.starts_with("rustylab_") {
            found.entry(section).or_default().insert(option, uci_values(value).join(" "));
        }
    }
    found
        .iter()
        .map(|(section, o)| {
            let mac = o.get("src_mac").map(|m| m.to_uppercase()).filter(|m| valid_mac(m));
            // what /api/pause can take away again
            let pause = mac.as_deref().is_some_and(|m| openwrt::pause_section(m) == *section);
            json!({"section": section, "kind": if pause { "pause" } else { "other" }, "name": o.get("name"), "src": o.get("src"), "dest": o.get("dest"),
                "target": o.get("target"), "device": mac.as_ref().and_then(|m| names.get(m)), "mac": mac})
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::testing::{post, Fake};
    use super::*;
    use crate::server::testkit::{get, get_json};

    const INFO: &str = include_str!("fixtures/iwinfo-info.json");
    const ASSOC: &str = include_str!("fixtures/iwinfo-assoclist.json");

    fn router() -> Fake {
        Fake::default()
            .on("ubus call network.interface dump", include_str!("fixtures/interfaces.json"))
            .on("ubus call network.device status", include_str!("fixtures/devices.json"))
            .on("ubus call network.interface.wan status", r#"{"up": true, "device": "eth1", "data": {"password": "sample-ppp-password"}}"#)
            .on("ubus call network.wireless status", include_str!("fixtures/wireless.json"))
            .on(r#"ubus call iwinfo info {"device":"phy0-ap0"}"#, INFO)
            .on(r#"ubus call iwinfo assoclist {"device":"phy0-ap0"}"#, ASSOC)
            .on(r#"ubus call iwinfo info {"device":"phy1-sta0"}"#, &INFO.replace("\"channel\": 6", "\"channel\": 44"))
            .on("uci show firewall", include_str!("fixtures/firewall.txt"))
    }

    #[test]
    fn interfaces_with_addresses_and_gateway() {
        let (addr, _) = router().serve("api-if");
        let v = get_json(addr, "/api/network");
        assert_eq!(v["available"], true);
        let i = &v["interfaces"];
        assert_eq!(i[0], json!({"name": "lan", "proto": "static", "up": true, "uptime_s": 5400, "device": "br-lan", "ipv4": ["192.0.2.1/24"],
            "ipv6": ["2001:db8:1::1/60"], "gateway": null, "dns": []}));
        assert_eq!(i[2], json!({"name": "wan", "proto": "pppoe", "up": true, "uptime_s": 5300, "device": "pppoe-wan", "ipv4": ["203.0.113.9/32"],
            "ipv6": ["2001:db8:ffff::9/64"], "gateway": "203.0.113.1", "dns": ["198.51.100.53", "2001:db8::53"]}));
        assert_eq!(i[3], json!({"name": "guest", "proto": "dhcp", "up": false, "uptime_s": null, "device": null, "ipv4": [], "ipv6": [], "gateway": null, "dns": []}));
        assert!(!v.to_string().contains("sample-ppp"));
    }

    #[test]
    fn ports_with_unknown_values_left_out() {
        let (addr, _) = router().serve("api-ports");
        let v = get_json(addr, "/api/ports");
        let p: HashMap<&str, &Value> = v["ports"].as_array().unwrap().iter().map(|p| (p["name"].as_str().unwrap(), p)).collect();
        assert_eq!(p.len(), 4, "loopback is no port");
        assert_eq!(*p["br-lan"], json!({"name": "br-lan", "kind": "bridge", "physical": false, "wan": false, "rx_mbps": null, "tx_mbps": null, "up": true, "carrier": true, "speed_mbps": 1000, "duplex": "full", "rx_bytes": 7000, "tx_bytes": 2808}));
        assert_eq!((&p["eth1"]["speed_mbps"], &p["eth1"]["duplex"], &p["eth1"]["tx_bytes"]), (&json!(100), &json!("half"), &json!(9000000000u64)));
        assert_eq!((&p["lan2"]["speed_mbps"], &p["lan2"]["duplex"], &p["lan2"]["carrier"]), (&Value::Null, &Value::Null, &json!(false)));
        assert_eq!(*p["usb0"], json!({"name": "usb0", "kind": "Network device", "physical": false, "wan": false, "rx_mbps": null, "tx_mbps": null, "up": null, "carrier": null, "speed_mbps": null, "duplex": null, "rx_bytes": null, "tx_bytes": null}));
        assert_eq!((&p["eth1"]["physical"], &p["eth1"]["wan"], &p["lan2"]["physical"]), (&json!(true), &json!(true), &json!(true)));
        assert_eq!(link_speed("2500"), (Some(2500), None));
        assert_eq!(link_speed(""), (None, None));
    }

    #[test]
    fn sockets_of_a_router_with_a_switch() {
        let dsa = |more: Value| { let mut d = json!({"type": "Network device", "devtype": "dsa"}); d["conduit"] = more; d };
        let eth = json!({"type": "Network device", "devtype": "ethernet", "link-supported": ["1000baseT-F"]});
        let v = json!({"eth0": eth, "eth1": eth, "lan2": dsa(json!("eth0")), "lan10": dsa(json!("eth0")), "veth1": {"type": "Network device", "devtype": "ethernet", "link-supported": []}, "lan2.5": {"type": "VLAN", "devtype": "vlan"}});
        let sockets = |v: &Value, wan| -> Vec<String> { let s = Sockets::of(v, wan); v.as_object().unwrap().iter().filter(|(n, d)| s.has(n, d)).map(|(n, _)| n.clone()).collect() };
        assert_eq!(sockets(&v, None), ["eth1", "lan10", "lan2"]);
        // 22.03 does not say which one leads to the switch
        let old = json!({"eth0": eth, "eth1": eth, "lan2": dsa(Value::Null)});
        assert_eq!(sockets(&old, Some("eth1")), ["eth1", "lan2"]);
        assert!(in_order("lan2") < in_order("lan10") && in_order("eth0") < in_order("lan1"));
    }

    #[test]
    fn port_speed_needs_two_readings() {
        let fake = router();
        let (_, sh) = fake.serve("api-speed");
        let mut before = None;
        let eth1 = |v: Value| v["ports"].as_array().unwrap().iter().find(|p| p["name"] == "eth1").unwrap().clone();
        assert_eq!(eth1(ports(&sh.host, &mut before))["rx_mbps"], Value::Null);
        let ago = |before: &mut Option<(Instant, HashMap<String, Counters>)>, s, rx| {
            *before = Some((Instant::now() - Duration::from_secs(s), HashMap::from([("eth1".to_string(), (Some(rx), None))])));
        };
        ago(&mut before, 10, 15452 - 12500);
        let p = eth1(ports(&sh.host, &mut before));
        assert!((p["rx_mbps"].as_f64().unwrap() - 0.01).abs() < 0.001, "{p}");
        assert_eq!(p["tx_mbps"], Value::Null);
        for (s, rx) in [(10, 99999), (300, 0)] {
            ago(&mut before, s, rx);
            assert_eq!(eth1(ports(&sh.host, &mut before))["rx_mbps"], Value::Null, "a counter that went back, or a reading too long ago");
        }
    }

    #[test]
    fn wireless_with_clients() {
        let fake = router();
        let (addr, _) = fake.serve("api-wifi");
        let v = get_json(addr, "/api/wireless");
        let r = &v["radios"];
        assert_eq!((&r[0]["band"], &r[0]["channel"]), (&json!("2.4 GHz"), &json!(6)), "auto: the channel in use");
        assert_eq!((&r[0]["width_mhz"], &r[1]["width_mhz"], &r[2]["width_mhz"], &r[0]["networks"][0]["noise_dbm"]), (&json!(20), &json!(80), &Value::Null, &json!(-95)));
        assert_eq!((width("HT40+"), width("VHT80+80"), width("EHT320"), width("NOHT"), width("auto")), (Some(40), Some(160), Some(320), Some(20), None));
        let ap = &r[0]["networks"][0];
        assert_eq!((&ap["ifname"], &ap["ssid"], &ap["mode"], &ap["encryption"]), (&json!("phy0-ap0"), &json!("Home <b>2.4</b>"), &json!("ap"), &json!("psk2+ccmp")));
        assert_eq!(ap["clients"][0], json!({"mac": "02:4C:AB:00:00:0A", "name": "studio-mac", "signal_dbm": -48, "rx_mbps": 24.0, "tx_mbps": 286.8, "connected_s": 3600}));
        assert_eq!(ap["clients"][1], json!({"mac": "02:4C:AB:00:00:0B", "name": null, "signal_dbm": -70, "rx_mbps": null, "tx_mbps": null, "connected_s": null}));
        assert_eq!(ap["clients"].as_array().unwrap().len(), 2, "an entry without a MAC address is dropped");
        // connected to another network
        assert_eq!((&r[1]["channel"], &r[1]["networks"][0]["signal_dbm"], &r[1]["networks"][0]["clients"]), (&json!(44), &json!(-50), &json!([])));
        // a name that is no interface is never used as an argument
        assert_eq!((&r[1]["networks"][1]["ifname"], &r[1]["networks"][1]["clients"], &r[1]["networks"][1]["encryption"]), (&Value::Null, &Value::Null, &Value::Null));
        assert_eq!((&r[2]["band"], &r[2]["channel"], &r[2]["disabled"], &r[2]["networks"][0]["ssid"]), (&json!("5 GHz"), &json!(100), &json!(true), &json!("Spare")));
        assert_eq!(fake.ran("ubus call iwinfo"), 3);
    }

    #[test]
    fn no_password_in_any_answer() {
        let paths = ["/api/network", "/api/ports", "/api/wireless", "/api/firewall", "/api/services", "/api/logs", "/api/updates", "/api/status"];
        let body = |addr, p: &str| get(addr, p).unwrap().into_string().unwrap();
        assert!(include_str!("fixtures/wireless.json").contains("sample-wifi-key"));
        let (addr, _) = router().serve("api-key");
        // the same when the answer is broken or the command fails while printing it
        let (broken, _) = router().on("ubus call network.wireless status", &include_str!("fixtures/wireless.json")[..900]).serve("api-key2");
        let (failed, _) = router().fail("ubus call network.wireless status", include_str!("fixtures/wireless.json")).serve("api-key3");
        for p in paths {
            for a in [addr, broken, failed] {
                assert!(!body(a, p).contains("sample-"), "{p}");
            }
        }
        assert_eq!(get_json(broken, "/api/wireless")["available"], false);
        assert_eq!(get_json(failed, "/api/wireless")["available"], false);
    }

    #[test]
    fn wireless_without_iwinfo_or_without_wifi() {
        let status = "ubus call network.wireless status";
        let (addr, _) = Fake::default().on(status, include_str!("fixtures/wireless.json")).serve("api-noiw");
        let v = get_json(addr, "/api/wireless");
        assert_eq!((&v["available"], &v["radios"][0]["channel"], &v["radios"][0]["networks"][0]["clients"]), (&json!(true), &Value::Null, &Value::Null));
        assert_eq!(v["radios"][1]["channel"], 36);
        let (none, _) = Fake::default().on(status, "{\n\t\n}\n").serve("api-noradio");
        assert_eq!(get_json(none, "/api/wireless"), json!({"available": true, "radios": []}));
        let (missing, _) = Fake::default().fail(status, "Command failed: Not found").serve("api-nowifi");
        let v = get_json(missing, "/api/wireless");
        assert!(v["available"] == false && v["reason"].as_str().unwrap().contains("Wi-Fi"));
    }

    #[test]
    fn a_hanging_command_is_tried_once() {
        let fake = router().fail(r#"ubus call iwinfo info {"device":"phy0-ap0"}"#, "ubus did not finish in time");
        let (addr, _) = fake.serve("api-hang");
        assert_eq!(get_json(addr, "/api/wireless")["radios"][0]["networks"][0]["clients"], Value::Null);
        assert_eq!(fake.ran("ubus call iwinfo"), 1);
    }

    #[test]
    fn only_rules_made_here_and_removing_one_shows_at_once() {
        let fake = router();
        let (addr, _) = fake.serve("api-fw");
        let v = get_json(addr, "/api/firewall");
        assert_eq!(v["rules"].as_array().unwrap().len(), 2);
        assert_eq!((&v["rules"][0]["section"], &v["rules"][0]["name"], &v["rules"][0]["kind"]), (&json!("rustylab_other"), &json!("Bob's rule"), &json!("other")));
        assert_eq!(v["rules"][1], json!({"section": "rustylab_pause_024CAB00000A", "kind": "pause", "name": "rustylab_pause_024CAB00000A", "src": "lan", "dest": "wan",
            "target": "REJECT", "mac": "02:4C:AB:00:00:0A", "device": "studio-mac"}));
        let fake = fake.on("uci delete firewall.rustylab_pause_024CAB00000A", "").on("uci commit firewall", "").on("/etc/init.d/firewall reload", "");
        assert_eq!(post(addr, "/api/pause", json!({"mac": "02:4C:AB:00:00:0A", "pause": false})).0, 200);
        assert_eq!(fake.ran("uci delete firewall.rustylab_pause_024CAB00000A"), 1);
        let _ = fake.on("uci show firewall", "firewall.@defaults[0]=defaults\n");
        assert_eq!(get_json(addr, "/api/firewall")["rules"], json!([]));
    }

    /// What the browser makes of `/api/snapshot` once ports and Wi-Fi have been read.
    fn browser_reading(addr: std::net::SocketAddr) -> (Hardware, Value) {
        for _ in 0..500 {
            let v = get_json(addr, "/api/snapshot");
            if let Some(hw) = crate::webapp::api::snapshot(&v).unwrap().hw {
                return (hw, v);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("ports and Wi-Fi never arrived");
    }

    #[test]
    fn the_browser_gets_ports_and_wifi_as_the_window_app_reads_them() {
        let fake = router();
        let (addr, sh) = fake.serve("api-hw");
        let (hw, v) = browser_reading(addr);
        let direct = openwrt::read_hardware(|o, m, a| ask(&sh.host, o, m, a));
        assert_eq!((&hw.ports, &hw.radios, &hw.wan_port), (&direct.ports, &direct.radios, &direct.wan_port));
        assert!(hw.ports.as_ref().unwrap().iter().any(|p| p.name == "eth1" && p.speed == Some((100, false)) && p.rx_bytes.is_some()));
        let radios = hw.radios.as_ref().unwrap();
        assert!(radios.iter().any(|r| r.band == Some("2.4 GHz") && r.networks.iter().any(|n| n.noise == Some(-95) && n.stations.as_ref().is_ok_and(|s| !s.is_empty()))));
        assert!(!v.to_string().contains("sample-"), "a password got out");
        let signals: Vec<_> = radios.iter().flat_map(|r| &r.networks).filter(|n| n.device == "phy0-ap0").flat_map(|n| n.stations.iter().flatten()).map(|s| s.signal).collect();
        // the second is written as an unsigned number
        assert_eq!(signals, [Some(-48), Some(-70)]);

        // the same reading again, not asked for anew: the same moment for the browser
        let asked = fake.ran("ubus call network.device status");
        let (again, _) = browser_reading(addr);
        assert_eq!((again.at, fake.ran("ubus call network.device status")), (hw.at, asked));
    }

    #[test]
    fn the_browser_is_told_why_a_part_is_missing() {
        // not OpenWrt
        let (addr, _) = Fake::default().serve("api-hw-none");
        let (hw, _) = browser_reading(addr);
        assert_eq!((hw.ports.err(), hw.radios.err()), (Some(Missing::NotInstalled), Some(Missing::NotInstalled)));
        // refused, broken, and a router without iwinfo
        let status = r#"ubus call iwinfo assoclist {"device":"phy0-ap0"}"#;
        let fake = router()
            .fail("ubus call network.device status", "Command failed: Permission denied")
            .fail(status, "Command failed: Not found")
            .fail("ubus list iwinfo", "Command failed: Not found");
        let (addr, _) = fake.serve("api-hw-why");
        let (hw, _) = browser_reading(addr);
        assert_eq!(hw.ports.err(), Some(Missing::Denied));
        assert!(hw.radios.unwrap().iter().flat_map(|r| &r.networks).filter(|n| !n.device.is_empty()).all(|n| n.stations == Err(Missing::NotInstalled)));
        // there is iwinfo, it only knows nothing about this device
        let fake = router().fail(status, "Command failed: Not found").on("ubus list iwinfo", "iwinfo\n");
        let (addr, _) = fake.serve("api-hw-device");
        let (hw, _) = browser_reading(addr);
        let stations: Vec<_> = hw.radios.unwrap().into_iter().flat_map(|r| r.networks).filter(|n| n.device == "phy0-ap0").map(|n| n.stations).collect();
        assert_eq!(stations, [Err(Missing::Failed)]);
    }

    #[test]
    fn quoting_of_uci() {
        assert_eq!(uci_values("'a b' 'c'"), ["a b", "c"]);
        assert_eq!(uci_values(r"'it'\''s'"), ["it's"]);
        assert_eq!(uci_values("rule"), ["rule"]);
        assert_eq!(uci_values("''"), [""]);
        assert!(uci_values("").is_empty());
    }

    #[test]
    fn nothing_is_invented_without_openwrt_and_answers_are_kept_a_moment() {
        let fake = Fake::default();
        let (addr, _) = fake.serve("api-none");
        for p in ["/api/network", "/api/ports", "/api/wireless", "/api/firewall"] {
            for _ in 0..2 {
                let v = get_json(addr, p);
                assert_eq!(v["available"], false, "{p}");
                assert!(!v["reason"].as_str().unwrap().is_empty(), "{p}");
                assert_eq!(v.as_object().unwrap().len(), 2, "{p}");
            }
        }
        assert_eq!(fake.ran("ubus call network"), 3); // the WAN is not asked for when the ports are unknown
        let (odd, _) = Fake::default().on("ubus call network.interface dump", "[]").on("ubus call network.device status", "").serve("api-odd");
        assert_eq!(get_json(odd, "/api/network")["available"], false);
        assert_eq!(get_json(odd, "/api/ports")["available"], false);
    }
}
