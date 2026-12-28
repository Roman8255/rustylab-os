//! Containers: list, actions, details, logs, the last day's CPU and memory, Caddy routes.
//!
//! Docker is asked through its command line, without a shell. Container logs are the one
//! command output that is passed on as it is: they are what was asked for. Of the environment
//! only the names leave the router, never the values.

use super::{lock, unavailable, Answer, Cache};
use crate::openwrt::protection;
use crate::server::host::valid_container;
use crate::server::http::{parse_query, Reply};
use crate::server::{Host, Shared};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ASK_TIME: Duration = Duration::from_secs(15);
const ANSWER_BYTES: u64 = 1 << 20;
/// Lines asked for, and the longest one that is passed on.
const LOG_LINES: &str = "200";
const LINE_CHARS: usize = 2000;
const LOG_BYTES: u64 = 512 << 10;

const STEP_S: u64 = 300;
const STEPS: u64 = 24 * 3600 / STEP_S;
const MAX_CONTAINERS: usize = 64;
/// JSON lines, one per finished step. In `/tmp`, which is memory on OpenWrt: no flash wear.
const FILE: &str = "tmp/rustylab-docker-history.jsonl";
const FILE_BYTES: u64 = 1 << 20;
const SAMPLE_EVERY: Duration = Duration::from_secs(20);
/// How long to wait after Docker did not answer.
const SAMPLE_AGAIN: Duration = Duration::from_secs(300);
/// Older figures are not shown as the current ones.
const SAMPLE_GOOD: Duration = Duration::from_secs(90);
const CADDY_BYTES: u64 = 256 << 10;

const NO_DOCKER: &str = "Docker is not available on this router.";
const NOT_FOUND: &str = "There is no such container.";
const NO_CADDY: &str = "The Caddy configuration could not be read.";

/// CPU percent and memory bytes.
type Figures = (f32, u64);

#[derive(Default)]
pub(super) struct State {
    list: Cache<Option<Arc<Vec<Value>>>>,
    now: Mutex<Option<(Instant, HashMap<String, Figures>)>>,
    history: Mutex<History>,
}

impl State {
    pub(super) fn changed(&self) {
        self.list.clear();
    }
}

#[derive(Default)]
struct History {
    loaded: bool,
    steps: BTreeMap<u64, BTreeMap<String, Figures>>,
    /// The running step: its number, and per name the number of samples and their means.
    open: (u64, BTreeMap<String, (u32, f64, f64)>),
}

impl History {
    fn closed(&self, i: u64) -> BTreeMap<String, Figures> {
        debug_assert_eq!(i, self.open.0);
        self.open.1.iter().map(|(n, (_, cpu, mem))| (n.clone(), (*cpu as f32, *mem as u64))).collect()
    }

    /// Takes one sample in. Gives the line to store when a step ended.
    fn add(&mut self, now: f64, boot: &str, sample: &HashMap<String, Figures>) -> Option<String> {
        let i = (now.max(0.0) / STEP_S as f64) as u64;
        let mut line = None;
        if i != self.open.0 {
            if !self.open.1.is_empty() {
                let done = self.closed(self.open.0);
                line = Some(line_of(boot, self.open.0, &done));
                self.steps.insert(self.open.0, done);
            }
            self.open = (i, BTreeMap::new());
            self.steps.retain(|s, _| *s + STEPS >= i);
        }
        for (name, (cpu, mem)) in sample {
            if !self.open.1.contains_key(name) && self.open.1.len() >= MAX_CONTAINERS {
                continue;
            }
            let p = self.open.1.entry(name.clone()).or_default();
            p.0 += 1;
            p.1 += (*cpu as f64 - p.1) / p.0 as f64;
            p.2 += (*mem as f64 - p.2) / p.0 as f64;
        }
        line
    }

    /// Reads the stored lines of this start of the router; broken ones are left out.
    fn restore(&mut self, text: &str, now: f64, boot: &str) {
        let current = (now.max(0.0) / STEP_S as f64) as u64;
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            let Some(i) = v["i"].as_u64().filter(|i| v["boot"] == boot && *i <= current && *i + STEPS >= current) else { continue };
            let all = v["c"].as_object().into_iter().flatten().take(MAX_CONTAINERS);
            let step = all.filter_map(|(n, f)| Some((n.clone(), (f[0].as_f64()? as f32, f[1].as_u64()?)))).collect();
            self.steps.insert(i, step);
        }
    }

    fn all_lines(&self, boot: &str) -> String {
        self.steps.iter().map(|(i, s)| line_of(boot, *i, s)).collect()
    }

    /// Oldest first; a step without a sample of this container is simply not there.
    fn points(&self, name: &str, now: f64) -> Vec<Value> {
        let open = (!self.open.1.is_empty()).then(|| (self.open.0, self.closed(self.open.0)));
        let age = |i: u64| (now - (i * STEP_S) as f64).max(0.0) as u64;
        let done = self.steps.iter().map(|(i, s)| (*i, s.get(name).copied()));
        done.chain(open.iter().map(|(i, s)| (*i, s.get(name).copied())))
            .filter(|(i, _)| age(*i) < 24 * 3600)
            .filter_map(|(i, f)| f.map(|(cpu, mem)| json!({"age_s": age(i), "cpu": (cpu * 10.0).round() / 10.0, "mem": mem})))
            .collect()
    }
}

fn line_of(boot: &str, i: u64, step: &BTreeMap<String, Figures>) -> String {
    let c: serde_json::Map<String, Value> = step.iter().map(|(n, (cpu, mem))| (n.clone(), json!([cpu, mem]))).collect();
    format!("{}\n", json!({"boot": boot, "i": i, "c": c}))
}

/// `1.5GiB` and the like, as `docker stats` writes them.
fn bytes(text: &str) -> Option<u64> {
    let t = text.trim();
    let at = t.find(|c: char| c.is_ascii_alphabetic())?;
    let (number, unit) = t.split_at(at);
    let factor: f64 = match unit {
        "B" => 1.0,
        "kB" | "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        "TiB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    number.trim().parse::<f64>().ok().filter(|n| *n >= 0.0).map(|n| (n * factor) as u64)
}

fn json_lines(text: &str) -> impl Iterator<Item = Value> + '_ {
    text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok())
}

fn parse_stats(text: &str) -> HashMap<String, Figures> {
    json_lines(text)
        .filter_map(|v| {
            let name = v["Name"].as_str().filter(|n| valid_container(n))?.to_string();
            let cpu = v["CPUPerc"].as_str()?.trim_end_matches('%').parse::<f32>().ok()?;
            let mem = bytes(v["MemUsage"].as_str()?.split('/').next()?)?;
            Some((name, (cpu, mem)))
        })
        .collect()
}

fn docker(h: &Host, args: &[&str]) -> Result<String, String> {
    h.runner.run_limited("docker", args, ASK_TIME, ANSWER_BYTES)
}

fn read_list(h: &Host) -> Option<Arc<Vec<Value>>> {
    let text = docker(h, &["ps", "-a", "--no-trunc", "--format", "{{json .}}"]).ok()?;
    let mut all: Vec<Value> = json_lines(&text)
        .filter_map(|v| {
            let word = |k: &str| v[k].as_str().unwrap_or("").to_string();
            let name = word("Names").split(',').next().unwrap_or("").to_string();
            if !valid_container(&name) {
                return None;
            }
            let labels = word("Labels");
            let stack = labels.split(',').find_map(|l| l.strip_prefix("com.docker.compose.project=")).unwrap_or("").to_string();
            let id: String = word("ID").chars().take(12).collect();
            Some(json!({"name": name, "id": id, "image": word("Image"), "state": word("State"), "status": word("Status"), "ports": word("Ports"), "network": word("Networks"), "stack": stack, "protection": protection(&name)}))
        })
        .collect();
    all.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Some(Arc::new(all))
}

fn list(sh: &Shared) -> Value {
    let Some(all) = sh.api.docker.list.get(|| read_list(&sh.host)) else { return unavailable(NO_DOCKER) };
    let now = lock(&sh.api.docker.now);
    let fresh = now.as_ref().filter(|(at, _)| at.elapsed() < SAMPLE_GOOD).map(|(_, f)| f);
    let containers: Vec<Value> = all
        .iter()
        .map(|c| {
            let mut c = c.clone();
            let f = fresh.filter(|_| c["state"] == "running").and_then(|f| f.get(c["name"].as_str()?));
            c["cpu"] = f.map_or(Value::Null, |f| json!(f.0));
            c["mem"] = f.map_or(Value::Null, |f| json!(f.1));
            c
        })
        .collect();
    json!({"available": true, "containers": containers})
}

/// The whole of `docker inspect`; it holds secrets and never leaves this file as it is.
fn inspect_raw(h: &Host, name: &str) -> Result<Value, (u16, String)> {
    if !valid_container(name) {
        return Err((400, NOT_FOUND.into()));
    }
    let text = docker(h, &["inspect", "--type", "container", "--format", "{{json .}}", name]).map_err(|_| (400, NOT_FOUND.to_string()))?;
    serde_json::from_str::<Value>(text.trim()).ok().filter(Value::is_object).ok_or((502, NOT_FOUND.into()))
}

fn inspect(h: &Host, name: &str) -> Result<Value, (u16, String)> {
    let v = inspect_raw(h, name)?;
    let name = v["Name"].as_str().unwrap_or(name).trim_start_matches('/').to_string();
    let mut env: Vec<String> = v["Config"]["Env"].as_array().into_iter().flatten().filter_map(Value::as_str)
        .map(|kv| kv.split('=').next().unwrap_or("").trim().chars().take(96).collect::<String>())
        .filter(|k| !k.is_empty())
        .collect();
    env.sort();
    env.dedup();
    env.truncate(256);
    let volumes: Vec<String> = v["Mounts"].as_array().into_iter().flatten().take(64)
        .map(|m| format!("{}:{}:{}", m["Source"].as_str().unwrap_or(""), m["Destination"].as_str().unwrap_or(""), if m["RW"] == true { "rw" } else { "ro" }))
        .collect();
    let host = &v["HostConfig"];
    Ok(json!({
        "name": name,
        "protection": protection(&name),
        "env_keys": env,
        "volumes": volumes,
        "network": host["NetworkMode"].as_str(),
        "restart_policy": host["RestartPolicy"]["Name"].as_str(),
        "restart_count": v["RestartCount"].as_u64(),
        "health": v["State"]["Health"]["Status"].as_str(),
        "privileged": host["Privileged"].as_bool(),
        // Docker writes 0 for no limit
        "mem_limit": host["Memory"].as_u64().filter(|m| *m > 0),
    }))
}

/// Without terminal colour codes and other control characters.
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars();
    let mut n = 0;
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.next() == Some('[') {
                chars.by_ref().find(|c| ('@'..='~').contains(c));
            }
        } else if !c.is_control() || c == '\t' {
            out.push(c);
            n += 1;
            if n >= LINE_CHARS {
                out.push('…');
                break;
            }
        }
    }
    out
}

/// `2026-01-02T03:04:05.123Z text` with a shorter time.
fn short_time(line: &str) -> String {
    match line.split_once(' ') {
        Some((at, text)) if at.len() >= 19 && at.as_bytes().get(10) == Some(&b'T') && at.is_char_boundary(19) => format!("{} {text}", at[..19].replace('T', " ")),
        _ => line.to_string(),
    }
}

fn logs(h: &Host, name: &str) -> Result<Value, (u16, String)> {
    if !valid_container(name) {
        return Err((400, NOT_FOUND.into()));
    }
    let (out, err) = h.runner.run_both("docker", &["logs", "--timestamps", "--tail", LOG_LINES, name], ASK_TIME, LOG_BYTES).map_err(|_| (400, "The log could not be read.".to_string()))?;
    let mut lines: Vec<&str> = out.lines().chain(err.lines()).filter(|l| !l.trim().is_empty()).collect();
    // the two streams arrive apart; the time at the start of each line puts them in order
    lines.sort_by_key(|l| l.split(' ').next());
    let skip = lines.len().saturating_sub(200);
    let lines: Vec<String> = lines.into_iter().skip(skip).map(|l| short_time(&plain(l))).collect();
    Ok(json!({"lines": lines}))
}

#[derive(Default)]
struct Route {
    hosts: Vec<String>,
    upstreams: Vec<String>,
    kind: &'static str,
}

/// Site blocks and snippet names of a Caddyfile. Nothing else of it is passed on.
fn parse_caddyfile(src: &str) -> (Vec<Route>, Vec<String>) {
    let (mut routes, mut snippets, mut cur, mut depth) = (Vec::new(), Vec::new(), None::<Route>, 0usize);
    for raw in src.lines() {
        let mut line = raw.trim();
        if let Some(i) = line.find('#').filter(|&i| i == 0 || matches!(line.as_bytes().get(i - 1), Some(b' ' | b'\t'))) {
            line = line.get(..i).unwrap_or("").trim();
        }
        if line.is_empty() {
            continue;
        }
        let opens = line.ends_with('{');
        let head = line.strip_suffix('{').unwrap_or(line).trim();
        if depth == 0 && opens {
            if head.starts_with('(') && head.ends_with(')') {
                snippets.push(head.trim_matches(['(', ')']).to_string());
            } else if !head.is_empty() {
                let hosts = head.split([',', ' ', '\t']).filter(|h| !h.is_empty()).map(String::from).collect();
                cur = Some(Route { hosts, upstreams: Vec::new(), kind: "other" });
            }
        } else if let Some(route) = cur.as_mut().filter(|_| depth >= 1) {
            let mut words = head.split_whitespace();
            match words.next() {
                Some("reverse_proxy") => {
                    route.kind = "proxy";
                    route.upstreams.extend(words.filter(|u| !u.starts_with('/') && !u.starts_with('@') && *u != "*").map(String::from));
                }
                Some("file_server" | "root") if route.kind == "other" => route.kind = "static",
                Some("redir") if route.kind == "other" => route.kind = "redirect",
                _ => {}
            }
        }
        if opens {
            depth += 1;
        }
        if line == "}" && depth > 0 {
            depth -= 1;
            if depth == 0 {
                if let Some(r) = cur.take().filter(|_| routes.len() < 200) {
                    routes.push(r);
                }
            }
        }
    }
    (routes, snippets)
}

fn label(s: &str) -> bool {
    !s.is_empty() && s.len() <= 63 && !s.starts_with('-') && !s.ends_with('-') && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn valid_domain(s: &str) -> bool {
    s.len() <= 253 && s.contains('.') && s.split('.').all(label)
}

/// A private or loopback address, or a container name, with a port.
fn valid_upstream(s: &str) -> bool {
    let Some((host, port)) = s.rsplit_once(':') else { return false };
    if !port.parse::<u16>().is_ok_and(|p| p > 0 && p.to_string() == port) {
        return false;
    }
    let (address, bracketed) = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(inner) => (inner, true),
        None => (host, false),
    };
    match address.parse::<IpAddr>() {
        Ok(IpAddr::V4(a)) => !bracketed && (a.is_private() || a.is_loopback()),
        Ok(IpAddr::V6(a)) => bracketed && (a.is_loopback() || a.segments()[0] & 0xfe00 == 0xfc00),
        // all digits and dots would be a wrong address, not a name
        Err(_) => !bracketed && label(host) && !host.bytes().all(|b| b.is_ascii_digit()),
    }
}

/// The Caddyfile of that container, as it lies on the router: found by what is mounted into it.
fn caddyfile(h: &Host, name: &str) -> Option<(String, String)> {
    let v = inspect_raw(h, name).ok()?;
    let mounts = v["Mounts"].as_array()?;
    let source = |at: &str| mounts.iter().find(|m| m["Destination"] == at).and_then(|m| m["Source"].as_str());
    let path = source("/etc/caddy/Caddyfile").map(String::from).or_else(|| source("/etc/caddy").map(|d| format!("{d}/Caddyfile")))?;
    let file = h.root.join(path.trim_start_matches('/'));
    let meta = std::fs::symlink_metadata(&file).ok()?;
    if !meta.is_file() || meta.len() > CADDY_BYTES {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(file).ok()?.take(CADDY_BYTES).read_to_string(&mut text).ok()?;
    Some((path, text))
}

fn caddy(h: &Host, q: &HashMap<String, String>) -> Result<Value, (u16, String)> {
    let word = |k: &str| q.get(k).map_or_else(String::new, |v| v.trim().to_lowercase());
    let Some((file, text)) = caddyfile(h, q.get("name").map_or("", String::as_str)) else { return Ok(unavailable(NO_CADDY)) };
    let (routes, snippets) = parse_caddyfile(&text);
    let (host, upstream) = (word("host"), word("upstream"));
    if host.is_empty() && upstream.is_empty() {
        let routes: Vec<Value> = routes.iter().map(|r| json!({"hosts": r.hosts, "upstreams": r.upstreams, "kind": r.kind})).collect();
        return Ok(json!({"available": true, "routes": routes}));
    }
    if !valid_domain(&host) {
        return Err((400, "That is not a domain name.".into()));
    }
    if !valid_upstream(&upstream) {
        return Err((400, "The upstream must be a private address or a container name, with a port.".into()));
    }
    let taken = routes.iter().flat_map(|r| &r.hosts).any(|h| h.trim_start_matches("https://").trim_start_matches("http://").eq_ignore_ascii_case(&host));
    if taken {
        return Err((409, "This domain already has a route.".into()));
    }
    let tls = if snippets.iter().any(|s| s == "cf_tls") { "\timport cf_tls\n" } else { "" };
    Ok(json!({"snippet": format!("{host} {{\n{tls}\treverse_proxy {upstream}\n}}\n"), "file": file}))
}

fn history(sh: &Shared, name: &str) -> Result<Value, (u16, String)> {
    if !valid_container(name) {
        return Err((400, NOT_FOUND.into()));
    }
    let now = sh.uptime();
    let points = lock(&sh.api.docker.history).points(name, now);
    Ok(json!({"name": name, "bucket_s": STEP_S, "points": points}))
}

pub(super) fn get(sh: &Arc<Shared>, path: &str, query: &str) -> Option<Answer> {
    let rest = path.strip_prefix("/api/docker/")?;
    let q = parse_query(query).unwrap_or_default();
    let name = q.get("name").map_or("", String::as_str);
    let answer = match rest {
        "list" => Ok(list(sh)),
        "inspect" => inspect(&sh.host, name),
        "logs" => logs(&sh.host, name),
        "history" => history(sh, name),
        "caddy" => caddy(&sh.host, &q),
        _ => return None,
    };
    Some(answer.map(Reply::json))
}

pub(super) fn post(sh: &Arc<Shared>, path: &str, body: &Value, from: std::net::IpAddr) -> Option<Result<(), String>> {
    (path == "/api/docker/action").then(|| act(sh, body, from))
}

fn act(sh: &Shared, body: &Value, from: std::net::IpAddr) -> Result<(), String> {
    let (name, action) = (body["name"].as_str().unwrap_or(""), body["action"].as_str().unwrap_or(""));
    if !valid_container(name) || !["start", "stop", "restart"].contains(&action) {
        return Err("bad container request".into());
    }
    // the exact name, so that an id cannot get around the protection
    let all = read_list(&sh.host).ok_or(NO_DOCKER)?;
    if !all.iter().any(|c| c["name"] == name) {
        return Err(NOT_FOUND.into());
    }
    if action != "start" && protection(name) == "guarded" && body["confirmed"] != true {
        return Err("This container needs a second confirmation.".into());
    }
    if action != "start" {
        super::safety::confirmed(sh, body, &format!("docker.{action}"), name, from)?;
    }
    sh.host.docker(name, action).map_err(|e| if protection(name) == "locked" { e } else { "Docker could not do that.".into() })
}

/// One look at the load of the running containers. `false`: Docker did not answer.
pub(super) fn sample(sh: &Shared) -> bool {
    let Ok(text) = docker(&sh.host, &["stats", "--no-stream", "--format", "{{json .}}"]) else { return false };
    let figures = parse_stats(&text);
    let (now, boot) = (sh.uptime(), sh.booted.1.as_str());
    let file = sh.host.root.join(FILE);
    let mut history = lock(&sh.api.docker.history);
    if !history.loaded {
        history.loaded = true;
        let mut stored = Vec::new();
        if std::fs::File::open(&file).and_then(|f| f.take(2 * FILE_BYTES).read_to_end(&mut stored)).is_ok() {
            history.restore(&String::from_utf8_lossy(&stored), now, boot);
        }
    }
    if let Some(line) = history.add(now, boot, &figures) {
        store(&file, &line, || history.all_lines(boot));
    }
    drop(history);
    *lock(&sh.api.docker.now) = Some((Instant::now(), figures));
    true
}

/// Appends one line; a file grown too large, or not a plain file, is written anew.
fn store(file: &std::path::Path, line: &str, all: impl FnOnce() -> String) {
    let usable = std::fs::symlink_metadata(file).is_ok_and(|m| m.is_file() && m.len() + line.len() as u64 <= FILE_BYTES);
    if usable {
        let _ = std::fs::OpenOptions::new().append(true).open(file).and_then(|mut f| f.write_all(line.as_bytes()));
    } else {
        let _ = std::fs::remove_file(file);
        let _ = std::fs::OpenOptions::new().write(true).create_new(true).open(file).and_then(|mut f| f.write_all(all().as_bytes()));
    }
}

/// Runs for as long as the agent does.
pub(in crate::server) fn watch(sh: &Shared) {
    let mut wait = SAMPLE_EVERY;
    loop {
        std::thread::sleep(wait);
        wait = if sample(sh) { SAMPLE_EVERY } else { SAMPLE_AGAIN };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::api::testing::{post, put, Fake};
    use crate::server::testkit::{get_code, get_json};

    const PS: &str = "docker ps -a --no-trunc --format {{json .}}";
    const STATS: &str = "docker stats --no-stream --format {{json .}}";
    const INSPECT: &str = "docker inspect --type container --format {{json .}} ";
    const NAME: &str = "docker inspect --type container --format {{.Name}} ";

    fn ps() -> String {
        ["web", "caddy-tls", "go2rtc"].map(|n| format!(r#"{{"ID":"0123456789abcdef0123","Names":"{n}","Image":"example/{n}","State":"running","Status":"Up 2 hours","Ports":"0.0.0.0:8080->80/tcp","Networks":"bridge","Labels":"a=b,com.docker.compose.project=demo"}}"#)).join("\n")
    }

    fn fake() -> Fake {
        Fake::default()
            .on(PS, &ps())
            .on(STATS, r#"{"Name":"web","CPUPerc":"1.50%","MemUsage":"12MiB / 1.9GiB"}"#)
            .on(&format!("{INSPECT}web"), r#"{"Name":"/web","RestartCount":2,"Config":{"Env":["TOKEN=very-secret","PATH=/bin","TOKEN=other"]},"State":{"Health":{"Status":"healthy"}},"HostConfig":{"NetworkMode":"bridge","RestartPolicy":{"Name":"always"},"Privileged":false,"Memory":0},"Mounts":[{"Source":"/srv/caddy","Destination":"/etc/caddy","RW":false}]}"#)
            .on(&format!("{NAME}web"), "/web\n")
            .on(&format!("{NAME}0123456789ab"), "/caddy-tls\n")
            .on("docker restart web", "")
            .on("docker stop go2rtc", "")
            .on(&format!("{NAME}go2rtc"), "/go2rtc\n")
            .on("docker logs --timestamps --tail 200 web", "2026-01-01T10:00:02.5Z second\n2026-01-01T10:00:01.0Z \u{1b}[31mfirst\u{1b}[0m\n")
    }

    #[test]
    fn list_has_figures_only_after_a_sample() {
        let fake = fake();
        let (addr, sh) = fake.serve("docker-list");
        let v = get_json(addr, "/api/docker/list");
        assert_eq!((v["containers"][0]["name"].as_str(), v["containers"][0]["protection"].as_str()), (Some("caddy-tls"), Some("locked")));
        assert!(v["containers"][2]["cpu"].is_null());
        assert_eq!((v["containers"][2]["stack"].as_str(), v["containers"][2]["id"].as_str()), (Some("demo"), Some("0123456789ab")));
        assert!(sample(&sh));
        let v = get_json(addr, "/api/docker/list");
        assert_eq!(v["containers"][2]["mem"].as_u64(), Some(12 << 20));
        assert!(v["containers"][0]["mem"].is_null(), "not measured is not zero");
        let points = get_json(addr, "/api/docker/history?name=web");
        assert_eq!((points["points"].as_array().unwrap().len(), points["points"][0]["cpu"].as_f64()), (1, Some(1.5)));
        assert_eq!(get_code(addr, "/api/docker/history?name=a%3Bb"), 400);
        assert_eq!(get_code(addr, "/api/docker/nothing"), 404);
    }

    #[test]
    fn without_docker_it_says_so() {
        let (addr, sh) = Fake::default().serve("docker-none");
        assert_eq!(get_json(addr, "/api/docker/list")["available"], false);
        assert!(!sample(&sh));
    }

    #[test]
    fn environment_values_never_leave_the_router() {
        let (addr, _) = fake().serve("docker-inspect");
        let text = get_json(addr, "/api/docker/inspect?name=web").to_string();
        assert!(!text.contains("very-secret") && !text.contains("other") && text.contains(r#""env_keys":["PATH","TOKEN"]"#), "{text}");
        assert!(text.contains(r#""mem_limit":null"#) && text.contains("/srv/caddy:/etc/caddy:ro"));
    }

    #[test]
    fn logs_are_in_order_and_without_colours() {
        let (addr, _) = fake().serve("docker-logs");
        let v = get_json(addr, "/api/docker/logs?name=web");
        assert_eq!(v["lines"], json!(["2026-01-01 10:00:01 first", "2026-01-01 10:00:02 second"]));
        assert_eq!(get_code(addr, "/api/docker/logs?name=--help"), 400);
    }

    #[cfg(feature = "gui")]
    #[test]
    fn the_window_sends_the_confirmation_along() {
        let fake = fake();
        let (addr, _sh) = fake.serve("docker-confirm");
        let mut agent = crate::agent::Agent::default();
        agent.connect(&format!("http://{addr}"), "pw");
        assert!(agent.post_confirmed("/api/docker/action", json!({"name": "web", "action": "restart"}), "docker.restart", "web"));
        let result = (0..500).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            agent.take_result("/api/docker/action")
        });
        assert!(matches!(result, Some(Ok(_))), "{result:?}");
        assert_eq!(fake.ran("docker restart web"), 1);
    }

    #[test]
    fn protected_containers_are_kept_and_guarded_ones_need_a_yes() {
        let fake = fake();
        let (addr, _) = fake.serve("docker-act");
        let act = |name: &str, action: &str, yes: bool| {
            let mut body = json!({"name": name, "action": action, "confirmed": yes});
            if action == "stop" || action == "restart" {
                let ticket = post(addr, "/api/confirm", json!({"op": format!("docker.{action}"), "target": name})).1;
                body["token"] = ticket["token"].clone();
                std::thread::sleep(std::time::Duration::from_millis(450));
            }
            post(addr, "/api/docker/action", body).0
        };
        assert_eq!(post(addr, "/api/docker/action", json!({"name": "web", "action": "stop"})).0, 400, "no token");
        assert_eq!(act("web", "restart", false), 200);
        assert_eq!(act("web", "rm", false), 400);
        assert_eq!(act("caddy-tls", "stop", true), 400);
        assert_eq!(act("0123456789ab", "stop", true), 400, "an id is not a name");
        assert_eq!(act("go2rtc", "stop", false), 400);
        assert_eq!(fake.ran("docker stop"), 0);
        assert_eq!(act("go2rtc", "stop", true), 200);
        // the old request keeps working, and the protection holds there too, also for an id
        assert_eq!(post(addr, "/api/docker", json!({"name": "web", "action": "restart"})).0, 200);
        for name in ["caddy-tls", "0123456789ab"] {
            assert_eq!(post(addr, "/api/docker", json!({"name": name, "action": "stop"})).0, 400);
        }
        assert_eq!((fake.ran("docker stop"), fake.ran("docker restart web")), (1, 2));
    }

    #[test]
    fn caddy_routes_and_snippet() {
        let (addr, sh) = fake().serve("docker-caddy");
        assert_eq!(get_json(addr, "/api/docker/caddy?name=web")["available"], false);
        put(&sh, "srv/caddy/Caddyfile", "{\n\temail a@example.com\n}\n(cf_tls) {\n\ttls internal\n}\nnas.example.com {\n\timport cf_tls\n\treverse_proxy 192.168.1.2:5244 # secret note\n}\nfiles.example.com {\n\tfile_server\n}\n");
        let v = get_json(addr, "/api/docker/caddy?name=web");
        assert_eq!(v["routes"], json!([{"hosts": ["nas.example.com"], "upstreams": ["192.168.1.2:5244"], "kind": "proxy"}, {"hosts": ["files.example.com"], "upstreams": [], "kind": "static"}]));
        let v = get_json(addr, "/api/docker/caddy?name=web&host=tv.example.com&upstream=jellyfin%3A8096");
        assert_eq!(v["snippet"], "tv.example.com {\n\timport cf_tls\n\treverse_proxy jellyfin:8096\n}\n");
        assert_eq!(get_code(addr, "/api/docker/caddy?name=web&host=nas.example.com&upstream=a%3A1"), 409);
        assert_eq!(get_code(addr, "/api/docker/caddy?name=web&host=tv.example.com&upstream=203.0.113.5%3A80"), 400);
        assert!(!valid_upstream("10.0.0.1:080") && valid_upstream("[::1]:80") && !valid_domain("a_b.example.com"));
    }

    #[test]
    fn history_is_bounded_and_survives_a_restart() {
        let sample = |cpu| HashMap::from([("web".to_string(), (cpu, 100u64))]);
        let mut h = History::default();
        let mut stored = String::from("not json\n");
        for t in (0..30 * 3600).step_by(60) {
            stored.extend(h.add(t as f64, "boot-1", &sample(2.0)));
        }
        let now = (30 * 3600 - 60) as f64;
        assert!(h.steps.len() as u64 <= STEPS + 1);
        let points = h.points("web", now);
        assert!(points.len() as u64 <= STEPS && points.len() > 280);
        let mut again = History::default();
        again.restore(&stored, now, "boot-1");
        assert!(again.points("web", now).len() > 280);
        let mut other = History::default();
        other.restore(&stored, now, "boot-2");
        assert!(other.points("web", now).is_empty());
        assert_eq!((bytes("1.5KiB"), bytes("2GB"), bytes("x")), (Some(1536), Some(2_000_000_000), None));
    }
}
