//! OpenWrt firewall rules instead of an own nft table.
//!
//! * `GET /api/policy/zones`: the zones, which forwards which, and the rules between two zones.
//! * `POST /api/policy/zones {action: add|toggle|delete, ...}` with a `zone.change` token. A safe
//!   change (`server::safety`); only rules made here (`rustylab_zone_*`) can be changed.

use super::{reason, unavailable, Answer};
use crate::server::http::Reply;
use crate::server::{safety, Shared};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

const PREFIX: &str = "rustylab_zone_";

/// Sections of `uci show firewall` as name -> (type, options).
fn sections(text: &str) -> Vec<(String, String, BTreeMap<String, String>)> {
    let mut all: Vec<(String, String, BTreeMap<String, String>)> = Vec::new();
    for line in text.lines() {
        let Some((key, value)) = line.strip_prefix("firewall.").and_then(|l| l.split_once('=')) else { continue };
        let value = value.replace("' '", " ").trim_matches('\'').to_string();
        match key.split_once('.') {
            None => all.push((key.into(), value, BTreeMap::new())),
            Some((s, option)) => {
                if let Some(found) = all.iter_mut().find(|x| x.0 == s) {
                    found.2.insert(option.into(), value);
                }
            }
        }
    }
    all
}

/// Is the rule about one device or address only?
fn narrow(o: &BTreeMap<String, String>) -> bool {
    ["src_mac", "src_ip", "src_port", "dest_ip"].iter().any(|k| o.contains_key(*k))
}

pub(super) fn read(text: &str) -> Value {
    let all = sections(text);
    let of = |kind: &'static str| all.iter().filter(move |s| s.1 == kind);
    let get = |o: &BTreeMap<String, String>, k: &str| o.get(k).cloned().unwrap_or_default();
    let zones: Vec<Value> = of("zone").map(|s| json!({"name": get(&s.2, "name"), "forward": get(&s.2, "forward")})).collect();
    let forwardings: Vec<Value> = of("forwarding").filter(|s| get(&s.2, "enabled") != "0").map(|s| json!([get(&s.2, "src"), get(&s.2, "dest")])).collect();
    let rules: Vec<Value> = of("rule")
        .filter(|s| s.2.contains_key("src") && s.2.contains_key("dest"))
        .map(|(id, _, o)| json!({"id": id, "name": get(o, "name"), "src": get(o, "src"), "dest": get(o, "dest"), "action": get(o, "target"),
            "proto": get(o, "proto"), "port": get(o, "dest_port"), "enabled": get(o, "enabled") != "0", "narrow": narrow(o), "own": id.starts_with(PREFIX)}))
        .collect();
    json!({"available": true, "zones": zones, "forwardings": forwardings, "rules": rules})
}

fn zone_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The `uci` changes of one request. `zones` and `own` are what there is now.
pub(super) fn commands(body: &Value, zones: &[&str], own: &[&str], id: u64) -> Result<Vec<(&'static str, String)>, String> {
    let word = |k: &str| body[k].as_str().unwrap_or("").trim();
    let existing = || own.iter().find(|s| **s == word("id") && s.starts_with(PREFIX)).ok_or_else(|| "only rules made here can be changed".to_string());
    Ok(match word("action") {
        "add" => {
            let (name, src, dest, proto, port) = (word("name"), word("src"), word("dest"), word("proto"), word("port"));
            if !zones.contains(&src) || !zones.contains(&dest) || !zone_name(src) || !zone_name(dest) {
                return Err("there is no such zone".into());
            }
            if name.is_empty() || name.len() > 64 || name.chars().any(|c| c.is_control() || c == '\'') {
                return Err("the rule needs a name".into());
            }
            let target = match word("target") {
                "allow" => "ACCEPT",
                "block" => "REJECT",
                _ => return Err("bad action".into()),
            };
            let ports_fine = port.split(' ').all(|p| p.split('-').count() <= 2 && p.split('-').all(|n| n.parse::<u16>().is_ok_and(|n| n > 0)));
            if !["", "tcp", "udp", "tcp udp", "all"].contains(&proto) || (!port.is_empty() && !ports_fine) {
                return Err("bad protocol or port".into());
            }
            let s = format!("firewall.{PREFIX}{id:x}");
            let mut all = vec![("set", format!("{s}=rule")), ("set", format!("{s}.name={name}")), ("set", format!("{s}.src={src}")), ("set", format!("{s}.dest={dest}")), ("set", format!("{s}.target={target}"))];
            all.push(("set", format!("{s}.proto={}", if proto.is_empty() { if port.is_empty() { "all" } else { "tcp udp" } } else { proto })));
            if !port.is_empty() {
                all.push(("set", format!("{s}.dest_port={port}")));
            }
            all
        }
        "toggle" => vec![("set", format!("firewall.{}.enabled={}", existing()?, u8::from(body["enabled"] == true)))],
        "delete" => vec![("delete", format!("firewall.{}", existing()?))],
        _ => return Err("unknown action".into()),
    })
}

fn shown(sh: &Shared) -> Result<String, String> {
    sh.host.runner.run_limited("uci", &["show", "firewall"], Duration::from_secs(10), 1 << 20)
}

pub(super) fn get(sh: &Arc<Shared>, path: &str) -> Option<Answer> {
    (path == "/api/policy/zones").then(|| {
        let v = match shown(sh) {
            Ok(text) => read(&text),
            Err(e) => unavailable(reason(&e, "The firewall settings could not be read.")),
        };
        Ok(Reply::json(v))
    })
}

fn apply(sh: &Shared, body: &Value, from: IpAddr) -> Result<(), String> {
    super::safety::confirmed(sh, body, "zone.change", "firewall", from)?;
    let now = read(&shown(sh)?);
    let zones: Vec<&str> = now["zones"].as_array().into_iter().flatten().filter_map(|z| z["name"].as_str()).collect();
    let own: Vec<&str> = now["rules"].as_array().into_iter().flatten().filter(|r| r["own"] == true).filter_map(|r| r["id"].as_str()).collect();
    let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let commands = commands(body, &zones, &own, id)?;
    let commands: Vec<(&str, &str)> = commands.iter().map(|(op, a)| (*op, a.as_str())).collect();
    let edit = safety::stage_uci(&sh.host, "firewall", &commands)?;
    safety::apply(&sh.host, &[edit], &["firewall"])?;
    Ok(())
}

pub(super) fn post(sh: &Arc<Shared>, path: &str, body: &Value, from: IpAddr) -> Option<Result<(), String>> {
    (path == "/api/policy/zones").then(|| apply(sh, body, from))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOW: &str = "firewall.@zone[0]=zone\nfirewall.@zone[0].name='lan'\nfirewall.@zone[0].forward='ACCEPT'\nfirewall.@zone[1]=zone\nfirewall.@zone[1].name='wan'\nfirewall.@forwarding[0]=forwarding\nfirewall.@forwarding[0].src='lan'\nfirewall.@forwarding[0].dest='wan'\nfirewall.rustylab_zone_1=rule\nfirewall.rustylab_zone_1.name='Web'\nfirewall.rustylab_zone_1.src='wan'\nfirewall.rustylab_zone_1.dest='lan'\nfirewall.rustylab_zone_1.target='ACCEPT'\nfirewall.rustylab_zone_1.dest_port='443'\n";

    #[test]
    fn zones_and_only_own_rules_change() {
        let v = read(SHOW);
        assert_eq!(v["zones"][0]["name"], "lan");
        assert_eq!(v["forwardings"], json!([["lan", "wan"]]));
        assert_eq!((&v["rules"][0]["own"], &v["rules"][0]["port"], &v["rules"][0]["narrow"]), (&json!(true), &json!("443"), &json!(false)));
        let paused = read("firewall.rustylab_pause_1=rule\nfirewall.rustylab_pause_1.src='lan'\nfirewall.rustylab_pause_1.dest='wan'\nfirewall.rustylab_pause_1.src_mac='02:00:00:00:00:01'\n");
        assert_eq!(paused["rules"][0]["narrow"], true);
        let zones = ["lan", "wan"];
        let add = json!({"action": "add", "name": "Cameras", "src": "lan", "dest": "wan", "target": "block", "port": "80 8000-8010"});
        let c = commands(&add, &zones, &[], 10).unwrap();
        assert!(c.iter().any(|c| c.1 == "firewall.rustylab_zone_a.target=REJECT") && c.iter().any(|c| c.1 == "firewall.rustylab_zone_a.proto=tcp udp"), "{c:?}");
        for bad in [json!({"action": "add", "name": "x", "src": "lan", "dest": "moon", "target": "block"}), json!({"action": "add", "name": "x'", "src": "lan", "dest": "wan", "target": "block"}),
            json!({"action": "delete", "id": "@zone[0]"}), json!({"action": "add", "name": "x", "src": "lan", "dest": "wan", "target": "block", "port": "22;reboot"})] {
            assert!(commands(&bad, &zones, &["rustylab_zone_1"], 1).is_err(), "{bad}");
        }
        assert_eq!(commands(&json!({"action": "toggle", "id": "rustylab_zone_1", "enabled": false}), &zones, &["rustylab_zone_1"], 1).unwrap()[0].1, "firewall.rustylab_zone_1.enabled=0");
    }
}
