//! `GET /api/gateway/dns` (upstreams, the query log, local names) and
//! `POST /api/gateway/dns` `{"action": "add"|"delete", "domain", "ip"}`.
//!
//! Local names are uci `dhcp` entries (`domain`, and `address` of dnsmasq for `*.name`), so that
//! they take the safe way like every other setting.

use super::gateway::{sections, valid_id, Section};
use super::{safety::confirmed, unavailable, Answer};
use crate::server::http::Reply;
use crate::server::{safety, Host, Shared};
use serde_json::{json, Value};
use std::io::{Read, Seek, SeekFrom};
use std::net::IpAddr;

pub(super) const LOG: &str = "tmp/dnsmasq-queries.log";
/// The end of the log that is read.
const TAIL: u64 = 1 << 17;
const QUERIES: usize = 100;

pub(super) fn get(sh: &Shared, path: &str) -> Option<Answer> {
    (path == "/api/gateway/dns").then(|| Ok(Reply::json(view(&sh.host))))
}

pub(super) fn post(sh: &Shared, path: &str, body: &Value, from: IpAddr) -> Option<Result<(), String>> {
    (path == "/api/gateway/dns").then(|| {
        let s = |k: &str| body[k].as_str().unwrap_or("");
        confirmed(sh, body, "dns.rewrite", &[s("action"), s("domain"), s("ip")].join("|"), from)?;
        change(&sh.host, body)
    })
}

/// A host name, optionally with `*.` in front.
fn valid_domain(s: &str) -> bool {
    let name = s.strip_prefix("*.").unwrap_or(s);
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
}

fn dnsmasq(secs: &[Section]) -> Option<&Section> {
    secs.iter().find(|s| s.kind == "dnsmasq")
}

fn list<'a>(s: &'a Section, key: &str) -> &'a [String] {
    s.lists.get(key).map(Vec::as_slice).unwrap_or(&[])
}

/// (domain, address)
fn names(secs: &[Section]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = secs.iter().filter(|s| s.kind == "domain").map(|s| (s.get("name").to_string(), s.get("ip").to_string())).filter(|(n, ip)| !n.is_empty() && !ip.is_empty()).collect();
    for a in dnsmasq(secs).map(|s| list(s, "address")).unwrap_or(&[]) {
        if let Some((domain, ip)) = a.strip_prefix('/').and_then(|a| a.split_once('/')) {
            if !domain.is_empty() && ip.parse::<IpAddr>().is_ok() {
                out.push((format!("*.{domain}"), ip.into()));
            }
        }
    }
    out.sort();
    out
}

fn change(h: &Host, body: &Value) -> Result<(), String> {
    let s = |k: &str| body[k].as_str().unwrap_or("").trim().to_ascii_lowercase();
    let (action, domain) = (s("action"), s("domain").trim_end_matches('.').to_string());
    if !valid_domain(&domain) {
        return Err("this is not a domain name".into());
    }
    let ip: IpAddr = s("ip").parse().map_err(|_| "this is not an IP address")?;
    let secs = sections(h, "dhcp")?;
    let main = dnsmasq(&secs).map(|s| s.id.clone()).filter(|i| valid_id(i));
    let have = names(&secs).contains(&(domain.clone(), ip.to_string()));
    let wild = domain.strip_prefix("*.");
    let commands: Vec<(&str, String)> = match (action.as_str(), wild) {
        ("add", _) if have => return Err("this name is already there".into()),
        ("add", Some(name)) => vec![("add_list", format!("dhcp.{}.address=/{name}/{ip}", main.ok_or("dnsmasq has no settings")?))],
        ("add", None) => {
            let id = format!("rustylab_dns_{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
            vec![("set", format!("dhcp.{id}=domain")), ("set", format!("dhcp.{id}.name={domain}")), ("set", format!("dhcp.{id}.ip={ip}"))]
        }
        ("delete", _) if !have => return Err("this name is gone already".into()),
        ("delete", Some(name)) => vec![("del_list", format!("dhcp.{}.address=/{name}/{ip}", main.ok_or("dnsmasq has no settings")?))],
        ("delete", None) => secs
            .iter()
            .filter(|s| s.kind == "domain" && s.get("name").eq_ignore_ascii_case(&domain) && s.get("ip") == ip.to_string() && valid_id(&s.id))
            .map(|s| ("delete", format!("dhcp.{}", s.id)))
            .collect(),
        _ => return Err("unknown request".into()),
    };
    let commands: Vec<(&str, &str)> = commands.iter().map(|(a, b)| (*a, b.as_str())).collect();
    let edit = safety::stage_uci(h, "dhcp", &commands)?;
    safety::apply(h, &[edit], &["dnsmasq"])?;
    Ok(())
}

fn tail(h: &Host) -> Option<String> {
    let mut f = std::fs::File::open(h.root.join(LOG)).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut bytes = Vec::new();
    f.take(TAIL).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    // the first line is likely cut
    Some(if len > TAIL { text.split_once('\n').map_or(String::new(), |t| t.1.to_string()) } else { text })
}

/// The newest queries first, and how many of the answered ones came from the cache.
fn log(text: &str) -> (Vec<Value>, Option<u64>) {
    let (mut queries, mut cached, mut forwarded) = (Vec::new(), 0u64, 0u64);
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(i) = words.iter().position(|w| w.starts_with("query[") || *w == "cached" || *w == "forwarded") else { continue };
        match words[i] {
            "cached" => cached += 1,
            "forwarded" => forwarded += 1,
            kind => {
                // `Dec 28 12:00:01 dnsmasq[1]: query[A] example.org from 192.168.1.5`
                let (Some(name), Some(&"from"), Some(client)) = (words.get(i + 1), words.get(i + 2), words.get(i + 3)) else { continue };
                let time = words.get(2).filter(|t| t.len() == 8 && t.contains(':'));
                queries.push(json!({"time": time, "type": kind.trim_start_matches("query[").trim_end_matches(']'), "domain": name, "client": client}));
            }
        }
    }
    let from = queries.len().saturating_sub(QUERIES);
    let mut latest = queries.split_off(from);
    latest.reverse();
    (latest, (cached + forwarded > 0).then(|| cached * 100 / (cached + forwarded)))
}

fn view(h: &Host) -> Value {
    let secs = match sections(h, "dhcp") {
        Ok(s) => s,
        Err(e) => return unavailable(e),
    };
    let mut upstreams: Vec<String> = dnsmasq(&secs).map(|s| list(s, "server").to_vec()).unwrap_or_default();
    if upstreams.is_empty() {
        let resolv = h.read("/tmp/resolv.conf.d/resolv.conf.auto").unwrap_or_default();
        upstreams = resolv.lines().filter_map(|l| l.strip_prefix("nameserver ")).map(|s| s.trim().to_string()).collect();
    }
    let rewrites: Vec<Value> = names(&secs).into_iter().map(|(domain, ip)| json!({"domain": domain, "ip": ip})).collect();
    // the file alone says nothing: it stays behind when logging is turned off
    let on = dnsmasq(&secs).is_some_and(super::adblock_stats::logging);
    let (logging, (queries, hit)) = match tail(h).filter(|_| on) {
        Some(t) => (true, log(&t)),
        None => (false, (Vec::new(), None)),
    };
    json!({"available": true, "upstreams": upstreams, "rewrites": rewrites, "logging": logging, "queries": queries, "cacheHit": hit})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_log_lines() {
        assert!(valid_domain("nas.lan") && valid_domain("*.home.example"));
        for bad in ["", "-a.lan", "a b", "a..b", "*", "a/b", "x'; reboot"] {
            assert!(!valid_domain(bad), "{bad:?}");
        }
        let text = "Dec 28 12:00:01 dnsmasq[1]: query[A] example.org from 192.168.1.5\nDec 28 12:00:01 dnsmasq[1]: forwarded example.org to 192.0.2.1\n\
            Dec 28 12:00:02 dnsmasq[1]: query[AAAA] example.net from 192.168.1.6\nDec 28 12:00:02 dnsmasq[1]: cached example.net is 2001:db8::1\n";
        let (q, hit) = log(text);
        assert_eq!((q.len(), q[0]["domain"].as_str(), q[0]["type"].as_str(), hit), (2, Some("example.net"), Some("AAAA"), Some(50)));
    }
}
