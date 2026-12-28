//!
//! `/etc/nikki/mixin.yaml` is only written through `server::safety` (backup, 30 s to keep).
//!
//! * `GET /api/nikki` (rules with their version, local names)
//! * `POST /api/nikki/rules` `{"op": "add"|"delete"|"move", "rule"?, "index"?, "to"?, "version"}`,
//!   one change at a time, so that a request stays small
//! * `POST /api/nikki/action` `{"action": "start"|"stop"|"restart"|"update", "token"}`
//! * `POST /api/nikki/dns` `{"op": "add"|"delete", "domain", "a"?, "aaaa"?, "token"}`,
//!   `/dns-sync` `{}` (copies the local names into Nikki)

use super::proxy::{self, Mihomo};
use super::Answer;
use crate::server::host::config_lock;
use crate::server::http::Reply;
use crate::server::{safety, Host, Shared};
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const NAMES: &str = "etc/rustylab/dns-rewrites.json";
const HOSTS: &str = "tmp/hosts/rustylab-rewrites";
const MAX_NAMES: usize = 64;
const MAX_RULES: usize = 200;
const TYPES: [&str; 11] = ["DOMAIN", "DOMAIN-SUFFIX", "DOMAIN-KEYWORD", "IP-CIDR", "IP-CIDR6", "GEOIP", "GEOSITE", "PROCESS-NAME", "SRC-IP-CIDR", "DST-PORT", "RULE-SET"];
const NO_MIXIN: &str = "Nikki's settings file cannot be read.";
const STALE: &str = "The rules were changed elsewhere, look at them again.";
/// One writer of our list and of the mixin at a time.
static WRITING: Mutex<()> = Mutex::new(());

/// Which state of the file a change was made for.
fn version(text: &str) -> String {
    let h = text.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    format!("{h:016x}")
}

fn is_header(line: &str) -> bool {
    let t = line.trim();
    t.strip_prefix("nikki-rules:").is_some_and(|rest| matches!(rest.trim(), "" | "[]") || rest.trim().starts_with('#')) && !line.starts_with(' ')
}

/// The end of the `nikki-rules` block that starts after `at`.
fn block_end(lines: &[&str], at: usize) -> usize {
    lines.iter().enumerate().skip(at + 1).find(|(_, l)| !(l.trim().is_empty() || l.starts_with([' ', '\t']) || l.starts_with("- "))).map_or(lines.len(), |(i, _)| i)
}

pub fn rules(mixin: &str) -> Vec<String> {
    let lines: Vec<&str> = mixin.lines().collect();
    let Some(at) = lines.iter().position(|l| is_header(l)) else { return Vec::new() };
    lines[at + 1..block_end(&lines, at)].iter()
        .filter_map(|l| l.trim().strip_prefix("- "))
        .map(|v| {
            let v = v.trim();
            match v.chars().next() {
                Some(q @ ('"' | '\'')) if v.len() > 1 && v.ends_with(q) => v[1..v.len() - 1].replace("\\\"", "\"").replace("\\\\", "\\"),
                _ => v.split(" #").next().unwrap_or(v).trim().to_string(),
            }
        })
        .take(MAX_RULES)
        .collect()
}

pub fn render_rules(mixin: &str, rules: &[String]) -> String {
    let lines: Vec<&str> = mixin.lines().collect();
    let mut block = vec![if rules.is_empty() { "nikki-rules: []".to_string() } else { "nikki-rules:".to_string() }];
    block.extend(rules.iter().map(|r| format!("  - \"{}\"", r.replace('\\', "\\\\").replace('"', "\\\""))));
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    match lines.iter().position(|l| is_header(l)) {
        Some(at) => {
            out.splice(at..block_end(&lines, at), block);
        }
        None => out.extend(block),
    }
    out.join("\n") + "\n"
}

/// `TYPE,VALUE,POLICY[,no-resolve]` with a policy the core knows.
fn valid_rule(rule: &str, policies: &[String]) -> Result<(), &'static str> {
    const BAD: &str = "A rule is TYPE,VALUE,POLICY.";
    if rule.len() > 200 || rule.chars().any(|c| c.is_control() || c == '"' || c == '\'') {
        return Err(BAD);
    }
    let parts: Vec<&str> = rule.split(',').collect();
    match parts.as_slice() {
        [kind, value, policy] | [kind, value, policy, "no-resolve"] => {
            if !TYPES.contains(kind) || value.trim().is_empty() {
                Err(BAD)
            } else if !["DIRECT", "REJECT"].contains(policy) && !policies.iter().any(|p| p == policy) {
                Err("There is no such group or node.")
            } else {
                Ok(())
            }
        }
        _ => Err(BAD),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Name {
    pub domain: String,
    pub a: String,
    pub aaaa: String,
}

fn valid_domain(d: &str) -> bool {
    d.len() <= 253 && d.contains('.') && !d.ends_with(".local") && d != "localhost"
        && d.split('.').all(|l| !l.is_empty() && l.len() <= 63 && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'))
        && !d.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

/// Every value is checked again: the file may have been edited by hand.
fn name_of(v: &Value) -> Option<Name> {
    let text = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
    let n = Name { domain: text("domain").to_ascii_lowercase(), a: text("a"), aaaa: text("aaaa") };
    let ok = valid_domain(&n.domain)
        && (!n.a.is_empty() || !n.aaaa.is_empty())
        && (n.a.is_empty() || n.a.parse::<Ipv4Addr>().is_ok())
        && (n.aaaa.is_empty() || n.aaaa.parse::<Ipv6Addr>().is_ok());
    ok.then_some(n)
}

fn names(host: &Host) -> Vec<Name> {
    let text = host.try_read_bounded(&format!("/{NAMES}"), 64 << 10).unwrap_or_default();
    serde_json::from_str::<Value>(&text).ok().and_then(|v| v.as_array().map(|a| a.iter().filter_map(name_of).take(MAX_NAMES).collect())).unwrap_or_default()
}

fn json_of(list: &[Name]) -> Value {
    list.iter().map(|n| json!({"domain": n.domain, "a": n.a, "aaaa": n.aaaa})).collect()
}

fn hosts_text(list: &[Name]) -> String {
    list.iter().flat_map(|n| [&n.a, &n.aaaa].into_iter().filter(|ip| !ip.is_empty()).map(move |ip| format!("{ip} {}\n", n.domain))).collect()
}

/// The running dnsmasq reads its extra hosts files again, without a restart.
fn publish(host: &Host, list: &[Name]) -> Result<(), String> {
    super::proxy_traffic::write(host, HOSTS, &hosts_text(list));
    if std::fs::read_to_string(host.root.join(HOSTS)).ok().as_deref() != Some(hosts_text(list).as_str()) {
        return Err("The list of local names cannot be written.".into());
    }
    host.runner.run("killall", &["-HUP", "dnsmasq"]).map(|_| ()).map_err(|_| "dnsmasq could not be told to read the names.".into())
}

/// `/tmp` is empty after a restart of the router.
pub(super) fn restore_names(host: &Host) {
    let list = names(host);
    if !list.is_empty() && !host.root.join(HOSTS).exists() {
        let _ = publish(host, &list);
    }
}

const MARK: &str = "# rustylab-rewrites:";

fn marker(line: &str, end: &str) -> bool {
    line.trim().strip_prefix(MARK).is_some_and(|r| r.ends_with(end))
}

/// Replaces our marked `hosts` block and `fake-ip-filter` entries in the mixin. What someone
/// wrote by hand in their place is not merged but refused.
pub fn render_names(mixin: &str, list: &[Name]) -> Result<String, &'static str> {
    const BY_HAND: &str = "Nikki's settings have names of their own that have to be merged by hand.";
    let (mut out, mut skip, mut in_dns, mut filter) = (Vec::<String>::new(), false, false, None);
    for line in mixin.lines() {
        if marker(line, "begin") {
            skip = true;
        } else if marker(line, "end") {
            skip = false;
        } else if !skip {
            if !line.is_empty() && !line.starts_with([' ', '\t', '#', '-']) {
                if line.starts_with("hosts:") {
                    return Err(BY_HAND);
                }
                in_dns = line.starts_with("dns:");
            }
            let mut line = line.to_string();
            if in_dns {
                if let Some(rest) = line.trim_start().strip_prefix("fake-ip-filter:") {
                    let rest = rest.split(" #").next().unwrap_or("").trim().to_string();
                    let indent = line.len() - line.trim_start().len();
                    if filter.is_some() || !(rest.is_empty() || rest == "[]" || rest.starts_with('#')) {
                        return Err(BY_HAND);
                    }
                    line = format!("{}fake-ip-filter:", " ".repeat(indent));
                    filter = Some((out.len(), indent));
                }
            }
            out.push(line);
        }
    }
    if skip {
        return Err(BY_HAND);
    }
    let items = |out: &[String], at: usize, indent: usize| {
        out[at + 1..].iter().find(|l| !l.trim().is_empty() && !l.trim().starts_with('#'))
            .filter(|l| l.trim().starts_with('-') && l.len() - l.trim_start().len() >= indent)
            .map(|l| l.len() - l.trim_start().len())
    };
    if list.is_empty() {
        if let Some((at, indent)) = filter.filter(|(at, indent)| items(&out, *at, *indent).is_none()) {
            out[at] = format!("{}fake-ip-filter: []", " ".repeat(indent));
        }
        return Ok(out.join("\n") + "\n");
    }
    let (at, indent) = filter.ok_or("Nikki's settings have no list for names that skip fake addresses.")?;
    let pad = " ".repeat(items(&out, at, indent).unwrap_or(indent + 2));
    let mut block = vec![format!("{pad}# rustylab-rewrites:filter:begin")];
    block.extend(list.iter().map(|n| format!("{pad}- \"{}\"", n.domain)));
    block.push(format!("{pad}# rustylab-rewrites:filter:end"));
    out.splice(at + 1..at + 1, block);
    out.push("# rustylab-rewrites:hosts:begin".into());
    out.push("hosts:".into());
    for n in list {
        let ips: Vec<String> = [&n.a, &n.aaaa].iter().filter(|ip| !ip.is_empty()).map(|ip| format!("\"{ip}\"")).collect();
        out.push(format!("  \"{}\": [{}]", n.domain, ips.join(", ")));
    }
    out.push("# rustylab-rewrites:hosts:end".into());
    Ok(out.join("\n") + "\n")
}

fn mixin(host: &Host) -> Option<String> {
    safety::current(host, safety::MIXIN).ok()
}

/// Backup, write, restart Nikki; the user has to keep it.
fn write_mixin(host: &Host, before: String, after: String) -> Result<(), String> {
    if before == after {
        return Ok(());
    }
    safety::apply(host, &[safety::Edit { file: safety::MIXIN.into(), before, after }], &["nikki"])?;
    Ok(())
}

pub(super) fn get(sh: &Shared, path: &str) -> Option<Answer> {
    if path != "/api/nikki" {
        return None;
    }
    let text = mixin(&sh.host);
    let list = names(&sh.host);
    let synced = text.as_deref().map(|t| render_names(t, &list).is_ok_and(|r| r.trim_end() == t.trim_end()));
    Some(Ok(Reply::json(json!({"available": true,
        "rules": text.as_deref().map(rules), "version": text.as_deref().map(version),
        "names": json_of(&list), "synced": synced}))))
}

pub(super) fn post(sh: &Arc<Shared>, path: &str, body: &Value, from: IpAddr) -> Option<Result<(), String>> {
    let rest = path.strip_prefix("/api/nikki/")?;
    if !["rules", "action", "dns", "dns-sync"].contains(&rest) {
        return None;
    }
    let _one = super::lock(&WRITING);
    Some(act(sh, rest, body, from))
}

fn act(sh: &Arc<Shared>, what: &str, body: &Value, from: IpAddr) -> Result<(), String> {
    let word = |k: &str| body[k].as_str().unwrap_or("");
    let host = &sh.host;
    match what {
        "rules" => {
            let before = mixin(host).ok_or(NO_MIXIN)?;
            if word("version") != version(&before) {
                return Err(STALE.into());
            }
            let mut list = rules(&before);
            let index = body["index"].as_u64().map_or(usize::MAX, |i| i as usize);
            match word("op") {
                "add" => {
                    let rule = word("rule").trim().to_string();
                    let proxies = Mihomo::find(sh).and_then(|m| m.get("/proxies").ok()).ok_or("The proxy core does not answer.")?;
                    let known: Vec<String> = proxies["proxies"].as_object().into_iter().flatten().map(|(n, _)| n.clone()).collect();
                    valid_rule(&rule, &known)?;
                    if list.len() >= MAX_RULES {
                        return Err("There are too many rules.".into());
                    }
                    list.insert(0, rule);
                }
                "delete" if index < list.len() => {
                    list.remove(index);
                }
                "move" if index < list.len() => {
                    let to = (body["to"].as_u64().unwrap_or(0) as usize).min(list.len() - 1);
                    let rule = list.remove(index);
                    list.insert(to, rule);
                }
                _ => return Err("unknown request".into()),
            }
            let after = render_rules(&before, &list);
            write_mixin(host, before, after)?;
        }
        "action" => {
            let action = word("action");
            if !["start", "stop", "restart", "update"].contains(&action) {
                return Err("unknown request".into());
            }
            super::safety::confirmed(sh, body, "nikki-op", action, from)?;
            let init = |verb: &[&str]| host.runner.run_limited("/etc/init.d/nikki", verb, Duration::from_secs(45), 1 << 16).map(|_| ()).map_err(|_| "Nikki did not do that.".to_string());
            if matches!(action, "start" | "stop") {
                // a writer outside the safety flow
                let _config = config_lock();
                safety::check_free(host)?;
                let value = format!("nikki.config.enabled={}", u8::from(action == "start"));
                let uci = |a: &[&str]| host.runner.run("uci", a).map(|_| ()).map_err(|_| "Nikki's switch could not be written.".to_string());
                uci(&["set", &value])?;
                uci(&["commit", "nikki"])?;
            }
            match action {
                "stop" => init(&["stop"])?,
                "update" => {
                    init(&["update_subscription", "main"])?;
                    init(&["restart"])?;
                }
                _ => init(&["restart"])?,
            }
        }
        "dns" => {
            let mut list = names(host);
            let domain = word("domain").trim().to_ascii_lowercase();
            super::safety::confirmed(sh, body, "config.apply", &domain, from)?;
            match word("op") {
                "add" => {
                    let new = name_of(body).ok_or("A name needs a domain and an IPv4 or IPv6 address.")?;
                    list.retain(|n| n.domain != new.domain);
                    if list.len() >= MAX_NAMES {
                        return Err("There are too many local names.".into());
                    }
                    list.push(new);
                    list.sort_by(|a, b| a.domain.cmp(&b.domain));
                }
                "delete" => list.retain(|n| n.domain != domain),
                _ => return Err("unknown request".into()),
            }
            publish(host, &list)?;
            super::proxy_traffic::write(host, NAMES, &json_of(&list).to_string());
        }
        _ => {
            let before = mixin(host).ok_or(NO_MIXIN)?;
            let after = render_names(&before, &names(host))?;
            write_mixin(host, before, after)?;
        }
    }
    proxy::changed(sh);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIXIN: &str = "mode: rule\ndns:\n  enable: true\n  fake-ip-filter: []\nnikki-rules:\n  - \"DOMAIN,a.example,DIRECT\"\n  - DOMAIN-SUFFIX,b.example,Proxy # mine\nlog-level: info\n";

    #[test]
    fn rules_are_read_and_written_back() {
        assert_eq!(rules(MIXIN), ["DOMAIN,a.example,DIRECT", "DOMAIN-SUFFIX,b.example,Proxy"]);
        let new = render_rules(MIXIN, &["DOMAIN,c.example,REJECT".into()]);
        assert!(new.contains("nikki-rules:\n  - \"DOMAIN,c.example,REJECT\"\nlog-level: info"));
        assert_eq!(rules(&render_rules("mode: rule\n", &rules(&new))), ["DOMAIN,c.example,REJECT"]);
        assert!(render_rules(MIXIN, &[]).contains("nikki-rules: []\nlog-level"));
        assert!(valid_rule("DOMAIN,a.example,Proxy", &["Proxy".into()]).is_ok());
        for bad in ["DOMAIN,a.example", "DOMAIN,a.example,Nowhere", "NOPE,a,DIRECT", "DOMAIN,a\n,DIRECT", "DOMAIN,\"a,DIRECT"] {
            assert!(valid_rule(bad, &[]).is_err(), "{bad}");
        }
    }

    #[test]
    fn local_names_go_into_marked_blocks_and_out_again() {
        let list = vec![name_of(&json!({"domain": "Nas.home.arpa", "a": "192.0.2.5"})).unwrap()];
        let with = render_names(MIXIN, &list).unwrap();
        assert!(with.contains("fake-ip-filter:\n    # rustylab-rewrites:filter:begin\n    - \"nas.home.arpa\""));
        assert!(with.contains("hosts:\n  \"nas.home.arpa\": [\"192.0.2.5\"]"));
        assert_eq!(render_names(&with, &list).unwrap(), with);
        assert_eq!(render_names(&with, &[]).unwrap(), MIXIN);
        assert!(render_names("hosts:\n  a: b\n", &list).is_err());
        assert!(render_names("dns:\n  fake-ip-filter: [x]\n", &list).is_err());
        for bad in [json!({"domain": "a.local", "a": "192.0.2.1"}), json!({"domain": "a.example", "a": "x"}), json!({"domain": "a b.example", "a": "192.0.2.1"}), json!({"domain": "a.example"})] {
            assert_eq!(name_of(&bad), None);
        }
        assert_eq!(hosts_text(&list), "192.0.2.5 nas.home.arpa\n");
    }
}
