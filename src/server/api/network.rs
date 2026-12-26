//! Interfaces, ports, Wi-Fi and the firewall rules made here.

use super::{reason, ubus, unavailable, Answer, Cache};
use crate::openwrt;
use crate::server::host::valid_mac;
use crate::server::http::Reply;
use crate::server::{Host, Shared};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

const ASK: Duration = Duration::from_secs(10);
/// Most Wi-Fi networks asked about, each needs two commands.
const MAX_NETWORKS: usize = 32;

#[derive(Default)]
pub(super) struct State {
    interfaces: Cache<Value>,
    ports: Cache<Value>,
    wireless: Cache<Value>,
    pub(super) firewall: Cache<Value>,
}

pub(super) fn get(sh: &Arc<Shared>, path: &str) -> Option<Answer> {
    let (kept, h) = (&sh.api.network, &sh.host);
    let v = match path {
        "/api/network" => kept.interfaces.get(|| interfaces(h)),
        "/api/ports" => kept.ports.get(|| ports(h)),
        "/api/wireless" => kept.wireless.get(|| wireless(h)),
        "/api/firewall" => kept.firewall.get(|| firewall(h)),
        _ => return None,
    };
    Some(Ok(Reply::json(v)))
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

fn ports(h: &Host) -> Value {
    match ubus(h, "network.device", "status", None, ASK, "This device does not run OpenWrt's network service.") {
        // loopback is no port
        Ok(v) => json!({"available": true, "ports": v.as_object().into_iter().flatten().filter(|(n, _)| *n != "lo").map(|(n, d)| port(n, d)).collect::<Vec<_>>()}),
        Err(e) => unavailable(e),
    }
}

fn port(name: &str, d: &Value) -> Value {
    let (speed, duplex) = d["speed"].as_str().map(link_speed).unwrap_or((None, None));
    json!({
        "name": name, "kind": d["devtype"].as_str().or(d["type"].as_str()), "up": d["up"].as_bool(), "carrier": d["carrier"].as_bool(),
        "speed_mbps": speed, "duplex": duplex,
        "rx_bytes": d["statistics"]["rx_bytes"].as_u64(), "tx_bytes": d["statistics"]["tx_bytes"].as_u64(),
    })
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

/// Signal in dBm. Some versions print the negative number as an unsigned one.
fn dbm(v: &Value) -> Option<i64> {
    let n = v.as_i64()?;
    let n = if n > i32::MAX as i64 { n - (1 << 32) } else { n };
    (-200..0).contains(&n).then_some(n)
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
        "channel": used.or_else(|| channel(&set["channel"])), "networks": networks})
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
        "signal_dbm": if mode == Some("sta") { dbm(&info["signal"]) } else { None }, "clients": clients,
    });
    (v, channel(&info["channel"]))
}

fn client(c: &Value, names: &HashMap<String, String>) -> Option<Value> {
    let mac = c["mac"].as_str().filter(|m| valid_mac(m))?.to_uppercase();
    // kbit/s; 0 is a rate that was not measured yet
    let rate = |side: &str| c[side]["rate"].as_f64().filter(|r| *r > 0.0).map(|r| r / 1000.0);
    Some(json!({"name": names.get(&mac), "signal_dbm": dbm(&c["signal"]), "rx_mbps": rate("rx"), "tx_mbps": rate("tx"), "connected_s": c["connected_time"].as_u64(), "mac": mac}))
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
        assert_eq!(*p["br-lan"], json!({"name": "br-lan", "kind": "bridge", "up": true, "carrier": true, "speed_mbps": 1000, "duplex": "full", "rx_bytes": 7000, "tx_bytes": 2808}));
        assert_eq!((&p["eth1"]["speed_mbps"], &p["eth1"]["duplex"], &p["eth1"]["tx_bytes"]), (&json!(100), &json!("half"), &json!(9000000000u64)));
        assert_eq!((&p["lan2"]["speed_mbps"], &p["lan2"]["duplex"], &p["lan2"]["carrier"]), (&Value::Null, &Value::Null, &json!(false)));
        assert_eq!(*p["usb0"], json!({"name": "usb0", "kind": "Network device", "up": null, "carrier": null, "speed_mbps": null, "duplex": null, "rx_bytes": null, "tx_bytes": null}));
        assert_eq!(link_speed("2500"), (Some(2500), None));
        assert_eq!(link_speed(""), (None, None));
    }

    #[test]
    fn wireless_with_clients() {
        let fake = router();
        let (addr, _) = fake.serve("api-wifi");
        let v = get_json(addr, "/api/wireless");
        let r = &v["radios"];
        assert_eq!((&r[0]["band"], &r[0]["channel"]), (&json!("2.4 GHz"), &json!(6)), "auto: the channel in use");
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
        let fake = fake.on("uci show firewall", "firewall.@defaults[0]=defaults\n").on("uci commit firewall", "").on("/etc/init.d/firewall reload", "");
        assert_eq!(post(addr, "/api/pause", json!({"mac": "02:4C:AB:00:00:0A", "pause": false})).0, 200);
        assert_eq!(get_json(addr, "/api/firewall")["rules"], json!([]));
        assert_eq!(fake.ran("uci -q delete firewall.rustylab_pause_024CAB00000A"), 1);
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
        assert_eq!(fake.ran("ubus call"), 3);
        let (odd, _) = Fake::default().on("ubus call network.interface dump", "[]").on("ubus call network.device status", "").serve("api-odd");
        assert_eq!(get_json(odd, "/api/network")["available"], false);
        assert_eq!(get_json(odd, "/api/ports")["available"], false);
    }
}
