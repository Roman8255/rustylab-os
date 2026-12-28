//! The devices of the home network: list, the user's own names, fixed addresses, Wake-on-LAN and
//!
//! * `GET /api/clients`: devices from the DHCP leases, the neighbour table, the static leases
//!   and the Wi-Fi associations. What the router does not know is `null`.
//! * `POST /api/clients/alias {mac, name}`, `/static {mac, ip, name}` (empty `ip` removes it; a
//!   safe change), `/wol {mac}`, `/ping {mac}`; `GET /api/clients/ping` gives the last test.

use super::{lock, Answer};
use crate::openwrt;
use crate::server::host::{valid_mac, Host};
use crate::server::http::Reply;
use crate::server::{safety, Shared};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const ALIASES: &str = "etc/rustylab/aliases.json";
const MAX_ALIASES: usize = 256;

#[derive(Default)]
pub(super) struct State {
    ping: Mutex<Value>,
    aliases: Mutex<()>,
}

/// A small JSON file of ours; `{}` when missing or broken.
pub(super) fn load(h: &Host, path: &str) -> Map<String, Value> {
    serde_json::from_str::<Value>(&h.read_bounded(path, 64 << 10)).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

/// Writes it in one step, so a crash leaves the old or the new one.
pub(super) fn store(h: &Host, path: &str, v: &Value) -> Result<(), String> {
    let full = h.root.join(path);
    let tmp = full.with_extension("tmp");
    let write = || {
        if let Some(dir) = full.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&tmp, v.to_string())?;
        std::fs::rename(&tmp, &full)
    };
    write().map_err(|e| format!("cannot store the settings: {e}"))
}

pub(super) fn get(sh: &Arc<Shared>, path: &str) -> Option<Answer> {
    let v = match path {
        "/api/clients" => json!({"available": true, "clients": list(sh)}),
        "/api/clients/ping" => lock(&sh.api.clients.ping).clone(),
        _ => return None,
    };
    Some(Ok(Reply::json(v)))
}

/// `uci show dhcp`: the static leases as MAC -> (section, address).
pub(super) fn static_leases(text: &str) -> BTreeMap<String, (String, String)> {
    let mut sections: BTreeMap<&str, (bool, Vec<String>, String)> = BTreeMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.strip_prefix("dhcp.").and_then(|l| l.split_once('=')) else { continue };
        let value = value.trim_matches('\'');
        match key.split_once('.') {
            None => sections.entry(key).or_default().0 = value == "host",
            Some((s, "mac")) => sections.entry(s).or_default().1 = value.split([' ', '\'']).filter(|m| valid_mac(m)).map(str::to_uppercase).collect(),
            Some((s, "ip")) => sections.entry(s).or_default().2 = value.into(),
            _ => {}
        }
    }
    sections.into_iter().filter(|(_, s)| s.0 && !s.2.is_empty()).flat_map(|(name, (_, macs, ip))| macs.into_iter().map(move |m| (m, (name.to_string(), ip.clone())))).collect()
}

/// `ip neigh show` for the home side: MAC -> (address, seen lately). IPv4 is preferred.
pub(super) fn neighbours(text: &str, lan: &str) -> BTreeMap<String, (String, bool)> {
    let mut found: BTreeMap<String, (String, bool)> = BTreeMap::new();
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let after = |key: &str| words.iter().position(|w| *w == key).and_then(|i| words.get(i + 1)).copied();
        let (Some(ip), Some(mac), Some(dev)) = (words.first(), after("lladdr"), after("dev")) else { continue };
        if dev != lan || !valid_mac(mac) {
            continue;
        }
        let online = matches!(words.last(), Some(&("REACHABLE" | "STALE" | "DELAY" | "PROBE" | "PERMANENT")));
        let e = found.entry(mac.to_uppercase()).or_insert_with(|| (ip.to_string(), false));
        e.1 |= online;
        if !ip.contains(':') {
            e.0 = ip.to_string();
        }
    }
    found
}

pub(super) fn neigh(sh: &Shared) -> BTreeMap<String, (String, bool)> {
    let text = sh.host.runner.run_limited("ip", &["neigh", "show"], Duration::from_secs(5), 256 << 10).unwrap_or_default();
    neighbours(&text, &sh.host.lan)
}

fn list(sh: &Arc<Shared>) -> Vec<Value> {
    let h = &sh.host;
    let leases = openwrt::parse_leases(&h.read_bounded("/tmp/dhcp.leases", 1 << 20));
    let fixed = static_leases(&h.runner.run_limited("uci", &["show", "dhcp"], Duration::from_secs(5), 256 << 10).unwrap_or_default());
    let seen = neigh(sh);
    let aliases = load(h, ALIASES);
    let mut wifi: BTreeMap<String, Value> = BTreeMap::new();
    let radios = super::network::wireless_value(sh);
    for r in radios["radios"].as_array().into_iter().flatten() {
        for n in r["networks"].as_array().into_iter().flatten() {
            for c in n["clients"].as_array().into_iter().flatten() {
                if let Some(mac) = c["mac"].as_str() {
                    wifi.insert(mac.into(), json!({"ssid": n["ssid"], "band": r["band"], "signal_dbm": c["signal_dbm"], "rx_mbps": c["rx_mbps"], "tx_mbps": c["tx_mbps"], "connected_s": c["connected_s"]}));
                }
            }
        }
    }
    let mut all: BTreeMap<String, (String, String)> = BTreeMap::new();
    for l in &leases {
        all.insert(l.mac.to_uppercase(), (if l.hostname == l.ip { String::new() } else { l.hostname.clone() }, l.ip.clone()));
    }
    for (mac, (ip, _)) in &seen {
        all.entry(mac.clone()).or_insert_with(|| (String::new(), ip.clone()));
    }
    for (mac, (_, ip)) in &fixed {
        all.entry(mac.clone()).or_insert_with(|| (String::new(), ip.clone()));
    }
    for mac in wifi.keys() {
        all.entry(mac.clone()).or_default();
    }
    all.into_iter()
        .take(512)
        .map(|(mac, (hostname, ip))| {
            let alias = aliases.get(&mac).and_then(Value::as_str);
            let name = alias.map(String::from).filter(|a| !a.is_empty()).or_else(|| Some(hostname.clone()).filter(|n| !n.is_empty())).unwrap_or_else(|| mac.clone());
            let online = wifi.contains_key(&mac) || seen.get(&mac).is_some_and(|s| s.1);
            json!({"mac": mac, "name": name, "hostname": hostname, "alias": alias, "ip": ip, "online": online,
                "static_ip": fixed.get(&mac).map(|f| &f.1), "wifi": wifi.get(&mac)})
        })
        .collect()
}

/// A MAC address in capitals out of the request.
pub(super) fn mac_of(body: &Value) -> Result<String, String> {
    body["mac"].as_str().filter(|m| valid_mac(m)).map(str::to_uppercase).ok_or_else(|| "bad MAC address".into())
}

fn plain_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 63 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !s.starts_with('-')
}

/// The `uci` changes of a fixed address; `ip` empty removes it.
pub(super) fn lease_commands(mac: &str, ip: &str, name: &str, have: Option<&str>) -> Result<Vec<(&'static str, String)>, String> {
    let own = format!("rustylab_host_{}", mac.replace(':', ""));
    let section = have.unwrap_or(&own).to_string();
    if ip.is_empty() {
        return have.map(|s| vec![("delete", format!("dhcp.{s}"))]).ok_or_else(|| "there is no fixed address for this device".into());
    }
    let ip: Ipv4Addr = ip.parse().map_err(|_| "bad IP address")?;
    if ip.is_unspecified() || ip.is_broadcast() || ip.is_loopback() || ip.is_multicast() {
        return Err("bad IP address".into());
    }
    let mut all = Vec::new();
    if have.is_none() {
        all.push(("set", format!("dhcp.{section}=host")));
        all.push(("set", format!("dhcp.{section}.mac={mac}")));
        if plain_name(name) {
            all.push(("set", format!("dhcp.{section}.name={name}")));
        }
    }
    all.push(("set", format!("dhcp.{section}.ip={ip}")));
    Ok(all)
}

/// Is `ip` an address of the network in `ip -4 -o addr show`?
pub(super) fn in_network(text: &str, ip: Ipv4Addr) -> Option<bool> {
    let cidr = text.split(" inet ").nth(1)?.split_whitespace().next()?;
    let (own, bits) = cidr.split_once('/')?;
    let bits: u32 = bits.parse().ok().filter(|b| (1..=30).contains(b))?;
    let (own, mask) = (u32::from(own.parse::<Ipv4Addr>().ok()?), !(u32::MAX >> bits));
    let ip = u32::from(ip);
    Some(ip & mask == own & mask && ip != own && ip & !mask != 0 && ip & !mask != !mask)
}

fn set_static(sh: &Shared, body: &Value, from: IpAddr) -> Result<(), String> {
    let mac = mac_of(body)?;
    super::safety::confirmed(sh, body, "config.apply", &mac, from)?;
    let (ip, name) = (body["ip"].as_str().unwrap_or("").trim(), body["name"].as_str().unwrap_or(""));
    let h = &sh.host;
    let fixed = static_leases(&h.runner.run_limited("uci", &["show", "dhcp"], Duration::from_secs(5), 256 << 10)?);
    if fixed.iter().any(|(m, (_, other))| *m != mac && other == ip) {
        return Err("this address belongs to another device".into());
    }
    let have = fixed.get(&mac).map(|f| f.0.as_str());
    if let Ok(ip) = ip.parse::<Ipv4Addr>() {
        let lan = h.runner.run("ip", &["-4", "-o", "addr", "show", "dev", &h.lan])?;
        if in_network(&lan, ip) != Some(true) {
            return Err("the address is not in the home network".into());
        }
    }
    let commands = lease_commands(&mac, ip, name, have)?;
    let commands: Vec<(&str, &str)> = commands.iter().map(|(op, a)| (*op, a.as_str())).collect();
    let edit = safety::stage_uci(h, "dhcp", &commands)?;
    safety::apply(h, &[edit], &["dnsmasq"])?;
    Ok(())
}

/// The broadcast address of `ip -4 -o addr show dev br-lan`.
pub(super) fn broadcast_of(text: &str) -> Option<Ipv4Addr> {
    let cidr = text.split(" inet ").nth(1)?.split_whitespace().next()?;
    let (ip, bits) = cidr.split_once('/')?;
    let bits: u32 = bits.parse().ok().filter(|b| (1..=30).contains(b))?;
    Some(Ipv4Addr::from(u32::from(ip.parse::<Ipv4Addr>().ok()?) | (u32::MAX >> bits)))
}

fn magic(mac: &str) -> Vec<u8> {
    let bytes: Vec<u8> = mac.split(':').filter_map(|p| u8::from_str_radix(p, 16).ok()).collect();
    let mut packet = vec![0xff; 6];
    for _ in 0..16 {
        packet.extend(&bytes);
    }
    packet
}

fn wake(sh: &Shared, mac: &str) -> Result<(), String> {
    let text = sh.host.runner.run("ip", &["-4", "-o", "addr", "show", "dev", &sh.host.lan])?;
    let to = broadcast_of(&text).ok_or("the home network has no IPv4 address")?;
    let send = || {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.set_broadcast(true)?;
        socket.send_to(&magic(mac), (to, 9))
    };
    send().map(|_| ()).map_err(|e| format!("the wake packet was not sent: {e}"))
}

/// Sent, received and min/avg/max out of `ping`.
pub(super) fn parse_ping(text: &str) -> Option<Value> {
    let line = text.lines().find(|l| l.contains("packets transmitted"))?;
    let number = |part: &str| part.split_whitespace().next()?.parse::<u32>().ok();
    let mut parts = line.split(',');
    let (sent, received) = (number(parts.next()?)?, number(parts.next()?)?);
    let times: Vec<f64> = text.lines().find(|l| l.contains("min/avg/max"))
        .and_then(|l| l.split('=').nth(1))
        .map(|t| t.split_whitespace().next().unwrap_or("").split('/').filter_map(|n| n.parse().ok()).collect())
        .unwrap_or_default();
    Some(json!({"sent": sent, "received": received, "min": times.first(), "avg": times.get(1), "max": times.get(2)}))
}

fn ping(sh: &Shared, mac: &str) -> Result<(), String> {
    // only the address the router itself knows the device by, never one from the request
    let ip = neigh(sh).remove(mac).map(|n| n.0).ok_or("the address of the device is not known")?;
    let ip: std::net::IpAddr = ip.parse().map_err(|_| "the address of the device is not known")?;
    let out = sh.host.runner.run_both("ping", &["-c", "5", "-W", "1", &ip.to_string()], Duration::from_secs(15), 16 << 10);
    // `ping` fails when nothing answered: that is a result too
    let result = match out {
        Ok((text, _)) => parse_ping(&text),
        Err(_) => None,
    };
    let mut v = result.unwrap_or_else(|| json!({"sent": 5, "received": 0, "min": null, "avg": null, "max": null}));
    v["mac"] = mac.into();
    *lock(&sh.api.clients.ping) = v;
    Ok(())
}

fn set_alias(sh: &Shared, body: &Value) -> Result<(), String> {
    let mac = mac_of(body)?;
    let name = body["name"].as_str().unwrap_or("").trim();
    if name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err("the name is too long or has characters that cannot be used".into());
    }
    let _one = lock(&sh.api.clients.aliases);
    let mut all = load(&sh.host, ALIASES);
    if name.is_empty() {
        all.remove(&mac);
    } else if all.len() < MAX_ALIASES || all.contains_key(&mac) {
        all.insert(mac, name.into());
    } else {
        return Err("too many names".into());
    }
    store(&sh.host, ALIASES, &Value::Object(all))
}

pub(super) fn post(sh: &Arc<Shared>, path: &str, body: &Value, from: IpAddr) -> Option<Result<(), String>> {
    Some(match path {
        "/api/clients/alias" => set_alias(sh, body),
        "/api/clients/static" => set_static(sh, body, from),
        "/api/clients/wol" => mac_of(body).and_then(|m| wake(sh, &m)),
        "/api/clients/ping" => mac_of(body).and_then(|m| ping(sh, &m)),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::testing::{post, put, Fake};
    use super::*;
    use crate::server::testkit::get_json;

    #[test]
    fn devices_from_leases_neighbours_and_fixed_addresses() {
        let fake = Fake::default()
            .on("ip neigh show", "192.0.2.20 dev br-lan lladdr 02:00:00:00:00:02 REACHABLE\n192.0.2.9 dev eth0 lladdr 02:00:00:00:00:99 REACHABLE\n192.0.2.30 dev br-lan lladdr 02:00:00:00:00:03 FAILED\n")
            .on("uci show dhcp", "dhcp.nas=host\ndhcp.nas.mac='02:00:00:00:00:02'\ndhcp.nas.ip='192.0.2.20'\n");
        let (addr, sh) = fake.serve("cl-list");
        put(&sh, "tmp/dhcp.leases", "0 02:00:00:00:00:01 192.0.2.10 laptop *\n");
        assert_eq!(post(addr, "/api/clients/alias", json!({"mac": "02:00:00:00:00:02", "name": "Storage"})).0, 200);
        let v = get_json(addr, "/api/clients");
        let all = v["clients"].as_array().unwrap();
        assert_eq!(all.len(), 3, "the WAN side is left out: {v}");
        assert_eq!((&all[0]["name"], &all[0]["online"], &all[0]["static_ip"]), (&json!("laptop"), &json!(false), &Value::Null));
        assert_eq!((&all[1]["name"], &all[1]["online"], &all[1]["static_ip"]), (&json!("Storage"), &json!(true), &json!("192.0.2.20")));
        assert_eq!(all[2]["online"], false);
        assert_eq!(post(addr, "/api/clients/alias", json!({"mac": "nonsense", "name": "x"})).0, 400);
        assert_eq!(post(addr, "/api/clients/ping", json!({"mac": "02:00:00:00:00:77"})).0, 400);
        assert_eq!(post(addr, "/api/clients/static", json!({"mac": "02:00:00:00:00:01", "ip": "192.0.2.21"})).0, 400, "no token");
        let lan = "3: br-lan    inet 192.0.2.1/24 brd 192.0.2.255";
        let at = |ip: [u8; 4]| in_network(lan, Ipv4Addr::from(ip));
        assert_eq!((at([192, 0, 2, 50]), at([198, 51, 100, 5]), at([192, 0, 2, 1]), at([192, 0, 2, 255])), (Some(true), Some(false), Some(false), Some(false)));
    }

    #[test]
    fn latency_wake_and_fixed_address_commands() {
        let out = "5 packets transmitted, 4 packets received, 20% packet loss\nround-trip min/avg/max = 1.100/2.200/3.300 ms\n";
        assert_eq!(parse_ping(out).unwrap(), json!({"sent": 5, "received": 4, "min": 1.1, "avg": 2.2, "max": 3.3}));
        assert_eq!(broadcast_of("3: br-lan    inet 192.0.2.1/24 brd 192.0.2.255 scope global"), Some(Ipv4Addr::new(192, 0, 2, 255)));
        assert_eq!(magic("02:00:00:00:00:01").len(), 102);
        let c = lease_commands("02:00:00:00:00:01", "192.0.2.50", "my-pc", None).unwrap();
        assert_eq!(c.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), ["dhcp.rustylab_host_020000000001=host", "dhcp.rustylab_host_020000000001.mac=02:00:00:00:00:01", "dhcp.rustylab_host_020000000001.name=my-pc", "dhcp.rustylab_host_020000000001.ip=192.0.2.50"]);
        assert_eq!(lease_commands("02:00:00:00:00:01", "", "", Some("nas")).unwrap(), [("delete", "dhcp.nas".to_string())]);
        assert!(lease_commands("02:00:00:00:00:01", "255.255.255.255", "", None).is_err());
    }
}
