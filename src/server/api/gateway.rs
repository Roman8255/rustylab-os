//! * `GET /api/gateway/ledger`: DHCP pools, static entries, leases and neighbours;
//! * `GET|POST /api/gateway/forwards`: WAN to LAN port forwards (token `port-forward`) and UPnP mappings;
//! * `POST /api/gateway/upnp`: take back one UPnP mapping (token `upnp-revoke`);
//! * `GET|POST /api/gateway/sqm`: traffic shaping and queue counters;
//! * `GET /api/gateway/exposure`: what is reachable from the internet.
//!
//! Every change of settings goes through `server::safety`. The UPnP mappings are runtime state
//! of a service and cannot be rolled back.

use super::{reason, safety::confirmed, unavailable, Answer};
use crate::server::host::config_lock;
use crate::server::http::Reply;
use crate::server::{safety, Host, Shared};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

const ASK: Duration = Duration::from_secs(8);
/// Ports of the router's own management, never forwarded to a device.
const RESERVED: [u16; 5] = [22, 53, 80, 443, 4180];
/// Longest range one rule may cover.
const SPAN: u16 = 1000;

/// One section of `uci -X show`.
pub(super) struct Section {
    pub id: String,
    pub kind: String,
    pub options: HashMap<String, String>,
    /// List options, value by value.
    pub lists: HashMap<String, Vec<String>>,
}

impl Section {
    pub fn get(&self, key: &str) -> &str {
        self.options.get(key).map_or("", String::as_str)
    }
}

/// Values of a uci line: `'a' 'b'`, with a quote inside written as `'\''`.
fn words(s: &str) -> Vec<String> {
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

pub(super) fn parse_uci(package: &str, text: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    for line in text.lines() {
        let Some((key, value)) = line.strip_prefix(package).and_then(|l| l.strip_prefix('.')).and_then(|l| l.split_once('=')) else { continue };
        match key.split_once('.') {
            None => out.push(Section { id: key.into(), kind: value.trim_matches('\'').into(), options: HashMap::new(), lists: HashMap::new() }),
            Some((id, option)) => {
                if let Some(s) = out.iter_mut().rev().find(|s| s.id == id) {
                    let values = words(value);
                    s.options.insert(option.into(), values.join(" "));
                    s.lists.insert(option.into(), values);
                }
            }
        }
    }
    out
}

pub(super) fn sections(host: &Host, package: &str) -> Result<Vec<Section>, &'static str> {
    host.runner
        .run_limited("uci", &["-X", "show", package], ASK, 1 << 20)
        .map(|t| parse_uci(package, &t))
        .map_err(|e| reason(&e, "The router's settings could not be read."))
}

/// A section id as `uci` gives it, safe to put into a command.
pub(super) fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(super) fn get(sh: &Shared, path: &str) -> Option<Answer> {
    let h = &sh.host;
    let v = match path {
        "/api/gateway/ledger" => ledger(h),
        "/api/gateway/forwards" => forwards_view(h),
        "/api/gateway/sqm" => sqm_view(h),
        "/api/gateway/exposure" => exposure(h),
        _ => return None,
    };
    Some(Ok(Reply::json(v)))
}

pub(super) fn post(sh: &Shared, path: &str, body: &Value, from: IpAddr) -> Option<Result<(), String>> {
    Some(match path {
        "/api/gateway/forwards" => change_forward(sh, body, from),
        "/api/gateway/upnp" => revoke(sh, body, from),
        "/api/gateway/sqm" => set_sqm(sh, body),
        _ => return None,
    })
}

// ---- DHCP ledger

fn lan_prefix(h: &Host) -> Option<(Ipv4Addr, u8)> {
    let out = h.runner.run("ip", &["-4", "addr", "show", "dev", &h.lan]).ok()?;
    let cidr = out.split_whitespace().skip_while(|w| *w != "inet").nth(1)?;
    let (ip, bits) = cidr.split_once('/')?;
    let bits: u8 = bits.parse().ok().filter(|b| (1..=30).contains(b))?;
    Some((ip.parse().ok()?, bits))
}

fn pool_range(prefix: Option<(Ipv4Addr, u8)>, start: &str, limit: &str) -> Option<(Ipv4Addr, Ipv4Addr)> {
    let (ip, bits) = prefix?;
    let (start, count): (u64, u64) = (start.parse().ok()?, limit.parse().ok()?);
    if count == 0 || start + count > 1u64 << (32 - bits) {
        return None;
    }
    let base = u64::from(u32::from(ip) & (u32::MAX << (32 - bits)));
    Some((Ipv4Addr::from((base + start) as u32), Ipv4Addr::from((base + start + count - 1) as u32)))
}

#[derive(Default)]
struct Row {
    name: String,
    kind: &'static str,
    expires: Option<u64>,
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn mac(s: &str) -> String {
    s.to_ascii_uppercase()
}

fn ledger(h: &Host) -> Value {
    let config = sections(h, "dhcp");
    let leases = h.try_read_bounded("/tmp/dhcp.leases", 1 << 18);
    let neighbours = h.runner.run_limited("ip", &["neigh"], ASK, 1 << 18);
    if config.is_err() && leases.is_err() {
        return unavailable("The router's address table could not be read.");
    }
    let mut rows: BTreeMap<(Ipv4Addr, String), Row> = BTreeMap::new();
    let mut pools = Vec::new();
    let prefix = lan_prefix(h);
    for s in config.as_deref().unwrap_or(&[]) {
        match s.kind.as_str() {
            "dhcp" if s.get("ignore") != "1" && s.get("dhcpv4") != "disabled" => {
                let range = (s.get("interface") == "lan").then(|| pool_range(prefix, s.get("start"), s.get("limit"))).flatten();
                let lease = Some(s.get("leasetime")).filter(|l| !l.is_empty());
                pools.push(json!({"interface": s.get("interface"), "start": range.map(|r| r.0.to_string()), "end": range.map(|r| r.1.to_string()), "lease": lease}));
            }
            "host" => {
                let Ok(ip) = s.get("ip").parse::<Ipv4Addr>() else { continue };
                let macs: Vec<String> = s.get("mac").split_whitespace().map(mac).collect();
                for m in if macs.is_empty() { vec![String::new()] } else { macs } {
                    rows.insert((ip, m), Row { name: s.get("name").into(), kind: "static", expires: None });
                }
            }
            _ => {}
        }
    }
    let pinned: HashMap<String, Ipv4Addr> = rows.keys().map(|(ip, m)| (m.clone(), *ip)).collect();
    let time = now();
    for line in leases.as_deref().unwrap_or("").lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 4 {
            continue;
        }
        let (Ok(expires), Ok(ip)) = (f[0].parse::<u64>(), f[2].parse::<Ipv4Addr>()) else { continue };
        if expires != 0 && expires <= time {
            continue;
        }
        let row = rows.entry((ip, mac(f[1]))).or_default();
        row.expires = Some(expires);
        if row.kind != "static" {
            row.kind = "dynamic";
        }
        if row.name.is_empty() && f[3] != "*" {
            row.name = f[3].into();
        }
    }
    let mut online = BTreeSet::new();
    for line in neighbours.as_deref().unwrap_or("").lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let (Some(Ok(ip)), Some(state)) = (f.first().map(|a| a.parse::<Ipv4Addr>()), f.last()) else { continue };
        let Some(m) = f.iter().position(|w| *w == "lladdr").and_then(|i| f.get(i + 1)).map(|m| mac(m)) else { continue };
        if ["FAILED", "INCOMPLETE"].contains(state) || !f.contains(&h.lan.as_str()) {
            continue;
        }
        if *state == "REACHABLE" {
            online.insert((ip, m.clone()));
        }
        let row = rows.entry((ip, m)).or_default();
        if row.kind.is_empty() {
            row.kind = "observed";
        }
    }
    // one address with two devices, or a device that has not the address set aside for it
    let mut owners: HashMap<Ipv4Addr, usize> = HashMap::new();
    for (ip, _) in rows.keys() {
        *owners.entry(*ip).or_default() += 1;
    }
    let mut entries: Vec<(bool, Value)> = rows
        .iter()
        .map(|((ip, m), r)| {
            let elsewhere = r.expires.is_some() && pinned.get(m).is_some_and(|p| p != ip);
            let kind = if owners[ip] > 1 || elsewhere { "conflict" } else { r.kind };
            let v = json!({"ip": ip.to_string(), "mac": m, "name": r.name, "kind": kind, "expires": r.expires, "online": online.contains(&(*ip, m.clone()))});
            (kind != "conflict", v)
        })
        .collect();
    entries.sort_by_key(|e| e.0); // conflicts first, then by address as the map had them
    let entries: Vec<Value> = entries.into_iter().map(|e| e.1).collect();
    json!({"available": true, "pools": pools, "entries": entries,
        "sources": {"config": config.is_ok(), "leases": leases.is_ok(), "neighbors": neighbours.is_ok()}})
}

// ---- port forwards

fn port_range(s: &str) -> Result<(u16, u16, String), String> {
    let bad = || "the port must be a number from 1 to 65535, or a range".to_string();
    let port = |p: &str| p.trim().parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(bad);
    match s.trim().split_once('-') {
        None => port(s).map(|p| (p, p, p.to_string())),
        Some((a, b)) => {
            let (a, b) = (port(a)?, port(b)?);
            if a >= b || b - a > SPAN {
                return Err(bad());
            }
            Ok((a, b, format!("{a}-{b}")))
        }
    }
}

fn protos(p: &str) -> Result<&'static str, String> {
    match p.trim().to_ascii_lowercase().as_str() {
        "tcp" => Ok("tcp"),
        "udp" => Ok("udp"),
        "" | "tcp udp" | "tcpudp" => Ok("tcp udp"),
        _ => Err("the protocol must be TCP, UDP or both".into()),
    }
}

fn overlap(a: &str, b: &str) -> bool {
    a == "tcp udp" || b == "tcp udp" || a == b
}

struct Forward {
    id: String,
    name: String,
    enabled: bool,
    proto: String,
    src: String,
    ext: String,
    dest_ip: String,
    dest_port: String,
}

fn forwards(secs: &[Section]) -> Vec<Forward> {
    secs.iter()
        .filter(|s| s.kind == "redirect" && ["", "DNAT"].contains(&s.get("target").to_ascii_uppercase().as_str()))
        .map(|s| {
            let or = |v: &str, d: &str| if v.is_empty() { d.to_string() } else { v.to_string() };
            let ext = s.get("src_dport").to_string();
            Forward {
                id: s.id.clone(),
                name: s.get("name").into(),
                enabled: s.get("enabled") != "0",
                proto: protos(s.get("proto")).map_or_else(|_| s.get("proto").to_string(), str::to_string),
                src: or(s.get("src"), "wan"),
                dest_port: or(s.get("dest_port"), &ext),
                dest_ip: s.get("dest_ip").into(),
                ext,
            }
        })
        .collect()
}

fn conflict(rules: &[Forward], own: &str, proto: &str, a: u16, b: u16) -> Result<(), String> {
    for o in rules.iter().filter(|o| o.id != own && o.enabled && o.src == "wan") {
        let Ok((x, y, _)) = port_range(&o.ext) else { continue };
        if a <= y && x <= b && overlap(proto, &o.proto) {
            return Err(format!("the outside port is already used by the rule {}", if o.name.is_empty() { &o.id } else { &o.name }));
        }
    }
    Ok(())
}

fn reserved(a: u16, b: u16) -> Result<(), String> {
    match RESERVED.iter().find(|p| (a..=b).contains(p)) {
        Some(p) => Err(format!("port {p} belongs to the router itself and is not forwarded")),
        None => Ok(()),
    }
}

/// A host of the LAN: not its network, broadcast or the router's own address.
fn lan_host(h: &Host, text: &str) -> Result<Ipv4Addr, String> {
    let bad = || "the target must be the IPv4 address of a device in your network".to_string();
    let ip: Ipv4Addr = text.trim().parse().map_err(|_| bad())?;
    let fine = match lan_prefix(h) {
        Some((router, bits)) => {
            let mask = u32::MAX << (32 - bits);
            let (r, a) = (u32::from(router), u32::from(ip));
            r & mask == a & mask && a != r && a & !mask != 0 && a & !mask != !mask
        }
        None => ip.is_private() && ![0, 1, 255].contains(&ip.octets()[3]),
    };
    fine.then_some(ip).ok_or_else(bad)
}

/// What the user was shown and said yes to; the page builds the same text.
pub(super) fn forward_target(body: &Value) -> String {
    let s = |k: &str| body[k].as_str().unwrap_or("").to_string();
    ["action", "id", "name", "proto", "srcDport", "destIp", "destPort"].map(s).join("|")
}

fn change_forward(sh: &Shared, body: &Value, from: IpAddr) -> Result<(), String> {
    let s = |k: &str| body[k].as_str().unwrap_or("").trim().to_string();
    let action = s("action");
    if !["add", "toggle", "delete"].contains(&action.as_str()) {
        return Err("unknown request".into());
    }
    confirmed(sh, body, "port-forward", &forward_target(body), from)?;
    let h = &sh.host;
    let rules = forwards(&sections(h, "firewall")?);
    let commands: Vec<(&str, String)> = if action == "add" {
        let name = s("name");
        if name.is_empty() || name.chars().count() > 48 || !name.chars().all(|c| c.is_alphanumeric() || " ._-".contains(c)) {
            return Err("the name needs 1 to 48 letters, numbers, spaces, dots or dashes".into());
        }
        let proto = protos(&s("proto"))?;
        let (a, b, ext) = port_range(&s("srcDport"))?;
        reserved(a, b)?;
        let ip = lan_host(h, &s("destIp"))?;
        let inner = Some(s("destPort")).filter(|p| !p.is_empty()).unwrap_or_else(|| ext.clone());
        let (c, d, inner) = port_range(&inner)?;
        if a != b && d != c && d - c != b - a {
            return Err("for a range, the inside port must be one port or a range of the same length".into());
        }
        conflict(&rules, "", proto, a, b)?;
        let id = format!("rustylab_pf_{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        let set = |o: &str, v: &str| ("set", format!("firewall.{id}.{o}={v}"));
        vec![
            ("set", format!("firewall.{id}=redirect")),
            set("name", &name),
            set("target", "DNAT"),
            set("src", "wan"),
            set("dest", "lan"),
            set("proto", proto),
            set("src_dport", &ext),
            set("dest_ip", &ip.to_string()),
            set("dest_port", &inner),
            set("enabled", "1"),
        ]
    } else {
        let id = s("id");
        let rule = rules.iter().find(|r| r.id == id && valid_id(&id)).ok_or("this rule is no longer there")?;
        // the rule the user saw, not one that took its place
        if rule.name != body["name"].as_str().unwrap_or("") || rule.ext != body["srcDport"].as_str().unwrap_or("") {
            return Err("this rule was changed elsewhere, look again".into());
        }
        if action == "delete" {
            vec![("delete", format!("firewall.{id}"))]
        } else {
            let on = !rule.enabled;
            if on {
                let (a, b, _) = port_range(&rule.ext)?;
                reserved(a, b)?;
                if rule.src == "wan" {
                    conflict(&rules, &id, &rule.proto, a, b)?;
                }
            }
            vec![("set", format!("firewall.{id}.enabled={}", u8::from(on)))]
        }
    };
    let commands: Vec<(&str, &str)> = commands.iter().map(|(a, b)| (*a, b.as_str())).collect();
    let edit = safety::stage_uci(h, "firewall", &commands)?;
    safety::apply(h, &[edit], &["firewall"])?;
    Ok(())
}

fn forwards_view(h: &Host) -> Value {
    let secs = match sections(h, "firewall") {
        Ok(s) => s,
        Err(e) => return unavailable(e),
    };
    let rules: Vec<Value> = forwards(&secs)
        .iter()
        .map(|r| json!({"id": r.id, "name": r.name, "enabled": r.enabled, "proto": r.proto, "src": r.src, "srcDport": r.ext, "destIp": r.dest_ip, "destPort": r.dest_port}))
        .collect();
    json!({"available": true, "rules": rules, "reserved": RESERVED, "upnp": upnp_status(h)})
}

// ---- UPnP

#[derive(Debug, PartialEq)]
struct Lease {
    proto: &'static str,
    port: u16,
    ip: Ipv4Addr,
    inner: u16,
    expires: u64,
    desc: String,
}

fn parse_lease(line: &str) -> Option<Lease> {
    let f: Vec<&str> = line.trim().splitn(6, ':').collect();
    let proto = match f.first()?.to_ascii_uppercase().as_str() {
        "TCP" => "TCP",
        "UDP" => "UDP",
        _ => return None,
    };
    let port = |i: usize| f.get(i)?.parse::<u16>().ok().filter(|p| *p > 0);
    Some(Lease { proto, port: port(1)?, ip: f.get(2)?.parse().ok()?, inner: port(3)?, expires: f.get(4)?.parse().ok()?, desc: f.get(5).map_or(String::new(), |d| d.chars().take(80).collect()) })
}

/// The lease file is named by uci. Only places in memory are accepted.
fn lease_file(secs: &[Section]) -> Option<String> {
    let named = secs.iter().find(|s| s.id == "config").map_or("", |s| s.get("upnp_lease_file"));
    let path = if named.is_empty() { "/var/run/miniupnpd.leases" } else { named };
    (!path.contains("..") && (path.starts_with("/var/run/") || path.starts_with("/tmp/"))).then(|| path.to_string())
}

/// `known`: the list is complete; else the page must not call it empty.
fn upnp_status(h: &Host) -> Value {
    let Ok(secs) = sections(h, "upnpd") else {
        // without miniupnpd there is nothing to list, which is not the same as a failed read
        let absent = !h.root.join("etc/config/upnpd").exists();
        return json!({"known": absent, "enabled": absent.then_some(false), "leases": []});
    };
    let enabled = secs.iter().any(|s| s.id == "config" && s.get("enabled") == "1");
    let mut known = false;
    let mut leases = Vec::new();
    if let Some(path) = lease_file(&secs) {
        match h.try_read_bounded(&path, 1 << 18) {
            Ok(text) => {
                leases = text.lines().filter_map(parse_lease).take(256).collect();
                known = text.lines().filter(|l| !l.trim().is_empty()).count() == leases.len();
            }
            Err(e) => known = !enabled && e.kind() == std::io::ErrorKind::NotFound,
        }
    }
    let leases: Vec<Value> = leases.iter().map(|l| json!({"proto": l.proto, "extPort": l.port, "intAddr": l.ip.to_string(), "intPort": l.inner, "expires": l.expires, "desc": l.desc})).collect();
    json!({"known": known, "enabled": enabled, "leases": leases})
}

fn revoke(sh: &Shared, body: &Value, from: IpAddr) -> Result<(), String> {
    let proto = body["proto"].as_str().unwrap_or("").to_ascii_uppercase();
    let port = body["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
    let Some(port) = port.filter(|_| proto == "TCP" || proto == "UDP") else { return Err("unknown request".into()) };
    confirmed(sh, body, "upnp-revoke", &format!("{proto}|{port}"), from)?;
    let h = &sh.host;
    let _config = config_lock();
    safety::check_free(h)?;
    let path = lease_file(&sections(h, "upnpd")?).ok_or("the lease file is in an unusual place")?;
    let read = || h.try_read_bounded(&path, 1 << 18).map_err(|_| "the mappings cannot be read".to_string());
    let text = read()?;
    let same = |l: &str| parse_lease(l).is_some_and(|l| l.proto == proto && l.port == port);
    if !text.lines().any(same) {
        return Err("this mapping is gone already".into());
    }
    let kept: String = text.lines().filter(|l| !same(l) && !l.trim().is_empty()).map(|l| format!("{l}\n")).collect();
    // miniupnpd appends to the file whenever a device asks for a port
    if read()? != text {
        return Err("the mappings have just changed, try again".into());
    }
    let file = h.root.join(path.trim_start_matches('/'));
    std::fs::write(&file, kept).map_err(|_| "the mappings could not be written")?;
    if h.runner.run_limited("/etc/init.d/miniupnpd", &["restart"], Duration::from_secs(20), 1 << 16).is_err() {
        let _ = std::fs::write(&file, text);
        return Err("the UPnP service did not restart".into());
    }
    if read()?.lines().any(same) {
        return Err("the service restarted, but the mapping is still there".into());
    }
    Ok(())
}

// ---- SQM

fn queues(h: &Host) -> Value {
    let Ok(out) = h.runner.run_limited("tc", &["-s", "-j", "qdisc"], ASK, 1 << 18) else { return Value::Null };
    let Ok(Value::Array(all)) = serde_json::from_str::<Value>(&out) else { return Value::Null };
    all.iter()
        .filter(|q| ["cake", "fq_codel"].contains(&q["kind"].as_str().unwrap_or("")) && q["root"].as_bool() == Some(true))
        .map(|q| {
            // cake says bytes per second
            let kbps = q["options"]["bandwidth"].as_u64().map(|b| b * 8 / 1000);
            json!({"dev": q["dev"], "kind": q["kind"], "bandwidthKbps": kbps, "sentBytes": q["bytes"], "drops": q["drops"], "backlogBytes": q["backlog"], "ecnMarks": q["ecn_mark"]})
        })
        .collect()
}

fn sqm_view(h: &Host) -> Value {
    let secs = match sections(h, "sqm") {
        Ok(s) => s,
        Err(_) => return unavailable("SQM is not installed (package sqm-scripts)."),
    };
    let rate = |s: &Section, k: &str| s.get(k).parse::<u64>().ok();
    let list: Vec<Value> = secs
        .iter()
        .filter(|s| s.kind == "queue")
        .map(|s| json!({"section": s.id, "interface": s.get("interface"), "enabled": s.get("enabled") == "1", "downKbps": rate(s, "download"), "upKbps": rate(s, "upload")}))
        .collect();
    json!({"available": true, "sections": list, "queues": queues(h)})
}

/// `mode`: `off`, `upload` (only the upload is shaped) or `both`.
fn set_sqm(sh: &Shared, body: &Value) -> Result<(), String> {
    let h = &sh.host;
    let id = body["section"].as_str().unwrap_or("");
    let mode = body["mode"].as_str().unwrap_or("");
    if !["off", "upload", "both"].contains(&mode) {
        return Err("unknown request".into());
    }
    if !sections(h, "sqm")?.iter().any(|s| s.kind == "queue" && s.id == id && valid_id(id)) {
        return Err("this queue is no longer there".into());
    }
    let rate = |k: &str| body[k].as_u64().filter(|r| (1000..=10_000_000).contains(r)).ok_or("the speed must be from 1 to 10000 Mbit/s");
    let mut commands = vec![format!("sqm.{id}.enabled={}", u8::from(mode != "off"))];
    if mode != "off" {
        commands.push(format!("sqm.{id}.upload={}", rate("upKbps")?));
        // 0: sqm leaves that direction alone
        commands.push(format!("sqm.{id}.download={}", if mode == "both" { rate("downKbps")? } else { 0 }));
    }
    let commands: Vec<(&str, &str)> = commands.iter().map(|c| ("set", c.as_str())).collect();
    let edit = safety::stage_uci(h, "sqm", &commands)?;
    safety::apply(h, &[edit], &["sqm"])?;
    Ok(())
}

// ---- exposure

/// Rules of the settings that let something in from the WAN.
fn from_config(secs: &[Section]) -> Vec<Value> {
    let mut out = Vec::new();
    for s in secs.iter().filter(|s| s.get("enabled") != "0" && ["wan", "*"].contains(&s.get("src"))) {
        let (kind, port) = match s.kind.as_str() {
            "redirect" if ["", "DNAT"].contains(&s.get("target").to_ascii_uppercase().as_str()) => ("dnat", s.get("src_dport")),
            "rule" if s.get("target").eq_ignore_ascii_case("ACCEPT") => (if s.get("dest").is_empty() { "input" } else { "forward" }, s.get("dest_port")),
            _ => continue,
        };
        let inner = Some(s.get("dest_port")).filter(|p| !p.is_empty()).unwrap_or(port);
        let proto = Some(s.get("proto")).filter(|p| !p.is_empty() && *p != "tcpudp").unwrap_or("tcp udp");
        out.push(json!({"kind": kind, "source": "static", "protocol": proto, "externalPort": port, "target": s.get("dest_ip"), "internalPort": inner,
            "family": s.get("family"), "name": s.get("name"), "consistency": "unknown"}));
    }
    out
}

/// Whether the running firewall has a `dnat` for this port to this target.
fn in_kernel(ruleset: &str, port: &str, target: &str) -> bool {
    ruleset.lines().any(|l| {
        let words: Vec<&str> = l.split_whitespace().collect();
        let to = words.windows(2).any(|w| w[0] == "to" && w[1].split(':').next() == Some(target));
        l.contains("dnat") && to && words.windows(2).any(|w| w[0] == "dport" && w[1] == port)
    })
}

fn exposure(h: &Host) -> Value {
    let config = sections(h, "firewall");
    let upnp = upnp_status(h);
    let kernel = h.runner.run_limited("nft", &["-n", "list", "ruleset"], ASK, 1 << 20);
    if config.is_err() && kernel.is_err() {
        return unavailable("The firewall could not be read.");
    }
    let mut entries = from_config(config.as_deref().unwrap_or(&[]));
    let time = now();
    for l in upnp["leases"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if l["expires"].as_u64().is_some_and(|e| e > 0 && e <= time) {
            continue;
        }
        entries.push(json!({"kind": "dnat", "source": "upnp", "protocol": l["proto"].as_str().unwrap_or("").to_ascii_lowercase(),
            "externalPort": l["extPort"].to_string(), "target": l["intAddr"], "internalPort": l["intPort"].to_string(), "family": "ipv4", "name": l["desc"], "consistency": "unknown"}));
    }
    if let Ok(rules) = &kernel {
        for e in entries.iter_mut().filter(|e| e["kind"] == "dnat") {
            let (port, target) = (e["externalPort"].as_str().unwrap_or(""), e["target"].as_str().unwrap_or(""));
            e["consistency"] = json!(if in_kernel(rules, port, target) { "match" } else { "mismatch" });
        }
    }
    json!({"available": true, "entries": entries, "sources": {"static": config.is_ok(), "upnp": upnp["known"], "kernel": kernel.is_ok()}})
}

#[cfg(test)]
#[path = "gateway_tests.rs"]
mod tests;
