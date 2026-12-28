//! The proxy core (Mihomo, as Nikki runs it): status, groups, connections, controls.
//!
//! Only the controller's API is used; no router file is written, so `server::safety` is not
//! involved. Changing the mode and closing all connections take a confirm token.
//!
//! Where the controller is: `RUSTYLAB_MIHOMO` (`host:port`) with `RUSTYLAB_MIHOMO_SECRET` or
//! `RUSTYLAB_MIHOMO_SECRET_FILE`, else what Nikki is set to, else `127.0.0.1:9090`. The secret
//! is never passed on or logged.
//!
//! * `GET /api/proxy/status`, `/api/proxy/flows`, `/api/proxy/traffic?window=24h|7d|30d|90d`
//! * `POST /api/proxy/mode` `{"mode", "token"}`, `/select` `{"group","name"}`,
//!   `/delay` `{"group"?}`, `/close` `{"id"}` or `{"all":true,"token"}`, `/rules` `{}`

use super::{autopilot, lock, proxy_direct as direct, proxy_traffic as traffic, unavailable, Answer, Cache};
use crate::http;
use crate::server::http::{parse_query, Reply};
use crate::server::Shared;
use serde_json::{json, Map, Value};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(super) const NO_CORE: &str = "The proxy core does not answer.";
const REFUSED: &str = "The proxy core refused the request.";
const NOT_FOUND: &str = "There is no such group or node.";
const BUSY: &str = "A test or update is already running.";
pub(super) const TEST_URL: &str = "https://www.gstatic.com/generate_204";
const TEST_MS: u64 = 5000;
/// Connections sent to a page; the total is told beside them.
const FLOWS: usize = 200;
const EVERY: Duration = Duration::from_secs(5);
/// How long to wait after the core did not answer.
const AGAIN: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct State {
    status: Cache<Option<Arc<Value>>>,
    rules: Cache<Option<u64>>,
    job: Mutex<Job>,
    pub(super) sampled: Mutex<traffic::Sampler>,
    direct: Mutex<direct::Direct>,
    pub(super) autopilot: Mutex<autopilot::Engine>,
}

impl State {
    pub(super) fn changed(&self) {
        self.status.clear();
    }
}

/// The delay test or rule update asked for last.
#[derive(Default, Clone)]
struct Job {
    kind: &'static str,
    running: bool,
    done: u64,
    failed: u64,
}

/// Something about the core was changed: the next status is read again.
pub(super) fn changed(sh: &Shared) {
    sh.api.proxy.changed();
}

pub(super) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// One path segment of the controller's API.
fn segment(name: &str) -> String {
    name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// `0.0.0.0:9090`, `[::]:9090` or `:9090`: the controller is on this machine.
fn local(listen: &str) -> Option<String> {
    let text = listen.trim();
    let text = text.strip_prefix("http://").unwrap_or(text).trim_end_matches('/');
    let (host, port) = text.rsplit_once(':')?;
    let port: u16 = port.parse().ok().filter(|p| *p > 0)?;
    let host = match host {
        "" | "0.0.0.0" | "[::]" | "::" => "127.0.0.1",
        h if h.bytes().all(|b| b.is_ascii_alphanumeric() || b".-[]:".contains(&b)) => h,
        _ => return None,
    };
    Some(format!("{host}:{port}"))
}

pub(super) struct Mihomo {
    base: String,
    secret: String,
}

impl Mihomo {
    pub(super) fn find(sh: &Shared) -> Option<Mihomo> {
        let env = |n: &str| std::env::var(n).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let uci = |key: &str| sh.host.runner.run_limited("uci", &["-q", "get", key], Duration::from_secs(5), 4096).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        // a test never talks to whatever runs on the developer's machine
        let env = |n: &str| if cfg!(test) { None } else { env(n) };
        let listen = env("RUSTYLAB_MIHOMO").or_else(|| uci("nikki.mixin.api_listen")).or_else(|| (!cfg!(test)).then(|| "127.0.0.1:9090".into()))?;
        let secret = env("RUSTYLAB_MIHOMO_SECRET")
            .or_else(|| env("RUSTYLAB_MIHOMO_SECRET_FILE").and_then(|f| std::fs::read_to_string(f).ok()).map(|s| s.trim().to_string()))
            .or_else(|| uci("nikki.mixin.api_secret"))
            .unwrap_or_default();
        Some(Mihomo { base: format!("http://{}", local(&listen)?), secret })
    }

    fn send(&self, method: &str, path: &str, body: Option<Value>, time: Duration) -> Result<Value, &'static str> {
        let agent = http::AgentBuilder::new().timeout_connect(Duration::from_secs(2)).timeout(time).redirects(0).build();
        let mut request = agent.request(method, &format!("{}{path}", self.base));
        if !self.secret.is_empty() {
            request = request.set("Authorization", &format!("Bearer {}", self.secret));
        }
        let answer = match body {
            Some(b) => request.send_json(b),
            None if method == "PUT" || method == "PATCH" => request.send_string(""),
            None => request.call(),
        };
        match answer {
            Ok(r) if r.status() == 204 => Ok(Value::Null),
            Ok(r) => r.into_string().map_err(|_| NO_CORE).map(|t| serde_json::from_str(&t).unwrap_or(Value::Null)),
            Err(http::Error::Status(..)) => Err(REFUSED),
            Err(http::Error::Transport(_)) => Err(NO_CORE),
        }
    }

    /// Where the controller, and with it the proxy, listens.
    pub(super) fn host(&self) -> &str {
        let at = self.base.trim_start_matches("http://");
        at.rsplit_once(':').map_or(at, |(host, _)| host)
    }

    pub(super) fn get(&self, path: &str) -> Result<Value, &'static str> {
        self.send("GET", path, None, Duration::from_secs(5))
    }

    pub(super) fn select(&self, group: &str, name: &str) -> Result<(), &'static str> {
        self.send("PUT", &format!("/proxies/{}", segment(group)), Some(json!({"name": name})), Duration::from_secs(5)).map(|_| ())
    }

    /// One delay test. `Ok(None)`: the node failed it; `Err`: with the HTTP code, if any.
    fn test(&self, path: &str) -> Result<Option<u32>, Option<u16>> {
        let agent = http::AgentBuilder::new().timeout_connect(Duration::from_secs(2)).timeout(Duration::from_millis(TEST_MS + 3000)).redirects(0).build();
        let mut request = agent.request("GET", &format!("{}{path}", self.base));
        if !self.secret.is_empty() {
            request = request.set("Authorization", &format!("Bearer {}", self.secret));
        }
        match request.call() {
            Ok(r) => {
                let v = r.into_json().map_err(|_| None)?;
                Ok(v["delay"].as_u64().filter(|d| *d > 0).map(|d| d.min(u32::MAX as u64) as u32))
            }
            // how Mihomo says that the test itself failed or took too long
            Err(http::Error::Status(408 | 503 | 504, _)) => Ok(None),
            Err(http::Error::Status(code, _)) => Err(Some(code)),
            Err(http::Error::Transport(_)) => Err(None),
        }
    }

    /// Milliseconds for one node; `Ok(None)`: it does not answer; `Err`: nothing could be told.
    pub(super) fn delay(&self, node: &str, url: &str) -> Result<Option<u32>, &'static str> {
        let query = format!("timeout={TEST_MS}&url={}", segment(url));
        match self.test(&format!("/proxies/{}/delay?{query}", segment(node))) {
            Ok(d) => return Ok(d),
            Err(Some(404)) => {}
            Err(_) => return Err(REFUSED),
        }
        // a node of a proxy provider is only known there
        let providers = self.get("/providers/proxies")?;
        for (name, p) in providers["providers"].as_object().into_iter().flatten().take(32) {
            if p["vehicleType"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("Compatible")) {
                continue;
            }
            if let Ok(d) = self.test(&format!("/providers/proxies/{}/{}/healthcheck?{query}", segment(name), segment(node))) {
                return Ok(d);
            }
        }
        Err(NOT_FOUND)
    }
}

/// Groups with what they offer and what they use, and each name's last delay (0: no answer).
pub(super) fn groups(proxies: &Value) -> (Vec<Value>, Map<String, Value>) {
    let (mut groups, mut delays) = (Vec::new(), Map::new());
    let Some(all) = proxies["proxies"].as_object() else { return (groups, delays) };
    // the order of the configuration, which only GLOBAL remembers
    let order: Vec<&str> = all.get("GLOBAL").and_then(|g| g["all"].as_array()).into_iter().flatten().filter_map(Value::as_str).collect();
    for (name, p) in all {
        if let Some(d) = p["history"].as_array().and_then(|h| h.last()).and_then(|h| h["delay"].as_u64()) {
            delays.insert(name.clone(), json!(d));
        }
        if let Some(list) = p["all"].as_array().filter(|_| name != "GLOBAL") {
            let list: Vec<&str> = list.iter().filter_map(Value::as_str).take(500).collect();
            groups.push(json!({"name": name, "type": p["type"].as_str().unwrap_or(""), "now": p["now"].as_str().unwrap_or(""), "all": list}));
        }
    }
    groups.sort_by_key(|g| order.iter().position(|n| g["name"] == *n).unwrap_or(usize::MAX));
    (groups, delays)
}

fn read_status(m: &Mihomo, rules: &Cache<Option<u64>>) -> Option<Arc<Value>> {
    let config = m.get("/configs").ok()?;
    let proxies = m.get("/proxies").ok()?;
    let version = m.get("/version").unwrap_or_default();
    let (groups, delays) = groups(&proxies);
    let providers: Vec<Value> = m.get("/providers/rules").ok().and_then(|v| v["providers"].as_object().cloned()).into_iter().flatten()
        .take(200)
        .map(|(name, p)| json!({"name": name, "behavior": p["behavior"], "count": p["ruleCount"], "updated": p["updatedAt"]}))
        .collect();
    let rules = rules.get(|| m.get("/rules").ok().and_then(|v| v["rules"].as_array().map(|a| a.len() as u64)));
    Some(Arc::new(json!({
        "available": true,
        "version": version["version"],
        "mode": config["mode"].as_str().map(str::to_ascii_lowercase),
        "tun_stack": config["tun"]["stack"],
        "groups": groups,
        "delays": delays,
        "providers": providers,
        "rules": rules,
    })))
}

fn status(sh: &Shared) -> Value {
    let p = &sh.api.proxy;
    let status = p.status.get(|| Mihomo::find(sh).and_then(|m| read_status(&m, &p.rules)));
    let Some(status) = status else { return unavailable(NO_CORE) };
    let mut v = (*status).clone();
    let job = lock(&p.job).clone();
    if !job.kind.is_empty() {
        v["job"] = json!({"kind": job.kind, "running": job.running, "done": job.done, "failed": job.failed});
    }
    v["memory"] = json!(lock(&p.sampled).memory);
    v
}

/// The device names the router's leases give.
pub(super) fn names(sh: &Shared) -> std::collections::HashMap<String, String> {
    let text = sh.host.read("/tmp/dhcp.leases").unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            let (ip, name) = (w.get(2)?, w.get(3)?);
            (*name != "*").then(|| (ip.to_string(), name.chars().take(64).collect()))
        })
        .collect()
}

fn flows(sh: &Shared) -> Value {
    let s = lock(&sh.api.proxy.sampled);
    if !s.answering {
        return unavailable(NO_CORE);
    }
    let mut v = s.flows(FLOWS);
    drop(s);
    let names = names(sh);
    for c in v["conns"].as_array_mut().into_iter().flatten() {
        let name = c["client"].as_str().and_then(|ip| names.get(ip)).cloned();
        c["name"] = json!(name);
    }
    v
}

pub(super) fn get(sh: &Arc<Shared>, path: &str, query: &str) -> Option<Answer> {
    let v = match path {
        "/api/proxy/status" => status(sh),
        "/api/proxy/flows" => flows(sh),
        "/api/proxy/traffic" => {
            let q = parse_query(query).unwrap_or_default();
            let window = q.get("window").map_or("24h", String::as_str);
            let mut v = lock(&sh.api.proxy.sampled).report(window, now());
            let names = names(sh);
            for c in v["clients"].as_array_mut().into_iter().flatten() {
                let name = c["key"].as_str().and_then(|ip| names.get(ip)).cloned();
                c["name"] = json!(name);
            }
            v
        }
        _ => return None,
    };
    Some(Ok(Reply::json(v)))
}

pub(super) fn post(sh: &Arc<Shared>, path: &str, body: &Value, from: IpAddr) -> Option<Result<(), String>> {
    let rest = path.strip_prefix("/api/proxy/")?;
    if !["mode", "select", "delay", "close", "rules"].contains(&rest) {
        return None;
    }
    Some(act(sh, rest, body, from))
}

fn act(sh: &Arc<Shared>, what: &str, body: &Value, from: IpAddr) -> Result<(), String> {
    let word = |k: &str| body[k].as_str().unwrap_or("");
    let core = Mihomo::find(sh).ok_or(NO_CORE)?;
    match what {
        "mode" => {
            let mode = word("mode");
            if !["rule", "global", "direct"].contains(&mode) {
                return Err("unknown request".into());
            }
            super::safety::confirmed(sh, body, "proxy-mode", mode, from)?;
            core.send("PATCH", "/configs", Some(json!({"mode": mode})), Duration::from_secs(5))?;
        }
        "select" => {
            let (group, name) = (word("group"), word("name"));
            let (groups, _) = groups(&core.get("/proxies")?);
            let g = groups.iter().find(|g| g["name"] == group && g["type"] == "Selector").ok_or(NOT_FOUND)?;
            if !g["all"].as_array().is_some_and(|a| a.iter().any(|n| n == name)) {
                return Err(NOT_FOUND.into());
            }
            // chosen by hand: the autopilot leaves this group alone from now on. Its lock is held
            // over both, so that a check cannot switch in between.
            let mut pilot = lock(&sh.api.proxy.autopilot);
            core.select(group, name)?;
            pilot.chosen(&sh.host, group, name, now());
        }
        "close" => {
            let id = word("id");
            if body["all"] == true {
                super::safety::confirmed(sh, body, "nikki-op", "close-all", from)?;
                core.send("DELETE", "/connections", None, Duration::from_secs(5))?;
            } else if !id.is_empty() {
                core.send("DELETE", &format!("/connections/{}", segment(id)), None, Duration::from_secs(5))?;
            } else {
                return Err("unknown request".into());
            }
        }
        "delay" => {
            let group = word("group").to_string();
            let (groups, _) = groups(&core.get("/proxies")?);
            let names: Vec<String> = groups.iter().filter_map(|g| g["name"].as_str()).filter(|n| group.is_empty() || *n == group).map(String::from).collect();
            if names.is_empty() {
                return Err(NOT_FOUND.into());
            }
            start_job(sh, "delay", move |_| {
                let (mut done, mut failed) = (0, 0);
                for name in names {
                    let path = format!("/group/{}/delay?timeout={TEST_MS}&url={}", segment(&name), segment(TEST_URL));
                    match core.send("GET", &path, None, Duration::from_millis(TEST_MS + 3000)) {
                        Ok(_) => done += 1,
                        Err(_) => failed += 1,
                    }
                }
                (done, failed)
            })?;
        }
        _ => {
            let names: Vec<String> = core.get("/providers/rules")?["providers"].as_object().into_iter().flatten().take(200).map(|(n, _)| n.clone()).collect();
            start_job(sh, "rules", move |_| {
                let (mut done, mut failed) = (0, 0);
                for name in names {
                    match core.send("PUT", &format!("/providers/rules/{}", segment(&name)), None, Duration::from_secs(20)) {
                        Ok(_) => done += 1,
                        Err(_) => failed += 1,
                    }
                }
                (done, failed)
            })?;
        }
    }
    Ok(())
}

/// Longer work runs beside the request; `status` tells how it went.
fn start_job(sh: &Arc<Shared>, kind: &'static str, work: impl FnOnce(&Shared) -> (u64, u64) + Send + 'static) -> Result<(), String> {
    {
        let mut job = lock(&sh.api.proxy.job);
        if job.running {
            return Err(BUSY.into());
        }
        *job = Job { kind, running: true, done: 0, failed: 0 };
    }
    let other = sh.clone();
    let started = crate::server::background(move || {
        let (done, failed) = work(&other);
        other.api.proxy.rules.clear();
        other.api.proxy.status.clear();
        *lock(&other.api.proxy.job) = Job { kind, running: false, done, failed };
    });
    if started.is_err() {
        lock(&sh.api.proxy.job).running = false;
    }
    started
}

/// The global IPv6 prefixes of the home, as the LAN bridge has them.
fn lan6(sh: &Shared) -> Vec<std::net::Ipv6Addr> {
    let out = sh.host.runner.run_limited("ip", &["-6", "-o", "addr", "show", "dev", "br-lan"], Duration::from_secs(5), 4096).unwrap_or_default();
    out.split_whitespace().filter_map(|w| w.split('/').next()?.parse().ok()).collect()
}

/// The device ends of the connections the core lists.
fn carried(answer: Option<&Value>) -> std::collections::HashSet<direct::End> {
    answer.and_then(|a| a["connections"].as_array()).into_iter().flatten()
        .filter_map(|c| {
            let m = &c["metadata"];
            let port = m["sourcePort"].as_str().and_then(|p| p.parse().ok()).or_else(|| m["sourcePort"].as_u64().and_then(|p| u16::try_from(p).ok()))?;
            Some((m["sourceIP"].as_str()?.parse().ok()?, port))
        })
        .collect()
}

/// One look at the connections. `false`: neither the core nor the kernel's table told anything.
pub(super) fn sample(sh: &Shared) -> bool {
    let answer = Mihomo::find(sh).and_then(|m| m.get("/connections").ok());
    let mut s = lock(&sh.api.proxy.sampled);
    s.restore(&sh.host, now());
    let ok = answer.is_some();
    s.take(answer.as_ref(), now());
    let table = super::conntrack(sh);
    let past = lock(&sh.api.proxy.direct).take(table.as_deref(), &carried(answer.as_ref()), &lan6(sh));
    let ok = ok || past.is_some();
    if let Some(deltas) = past {
        s.past(&deltas, now());
    }
    s.store(&sh.host, now());
    ok
}

/// Counts the traffic.
pub(in crate::server) fn watch(sh: &Arc<Shared>) {
    let mut wait = EVERY;
    super::nikki::restore_names(&sh.host);
    loop {
        std::thread::sleep(wait);
        wait = if sample(sh) { EVERY } else { AGAIN };
    }
}

#[cfg(test)]
mod tests;
