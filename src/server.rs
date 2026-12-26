//! Router agent: `rustylab-os --serve`.
//!
//! Runs on the OpenWrt router itself (or any Linux box, or a Mac for a try-out), reads the
//! system's own files and commands, and serves a small web console plus a JSON API.
//! No window code is needed, so it builds small and static (see `docker/router.Dockerfile`).
//!
//! Safety: it only listens on the loopback address unless you give it a password; the
//! password is checked on every request; commands only accept strictly validated input and
//! are started without a shell; POSTs must be JSON, which browsers will not send
//! cross-site without a permission check that this server never grants.
use crate::openwrt::{self, ContainerInfo, Lease};
use crate::speedtest;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ------------------------------------------------------------------ host access

/// Starts programs. Replaced by a recorder in tests.
pub trait Runner: Send + Sync {
    fn run(&self, cmd: &str, args: &[&str]) -> Result<String, String>;
}

pub struct SysRunner;

impl Runner for SysRunner {
    fn run(&self, cmd: &str, args: &[&str]) -> Result<String, String> {
        let out = std::process::Command::new(cmd).args(args).output().map_err(|e| format!("{cmd}: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(if err.is_empty() { format!("{cmd} exited with {}", out.status) } else { err })
        }
    }
}

pub struct Host {
    /// Files are read below this folder ("/" on a real router, a fixture folder in tests).
    pub root: PathBuf,
    pub wan: String,
    pub runner: Box<dyn Runner>,
}

pub fn parse_uptime(text: &str) -> u64 {
    text.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0) as u64
}

pub fn parse_loadavg(text: &str) -> f32 {
    text.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0.0)
}

/// (total, available) in bytes.
pub fn parse_meminfo(text: &str) -> (u64, u64) {
    let get = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|r| r.split_whitespace().next())
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0)
            * 1024
    };
    let total = get("MemTotal:");
    let avail = match get("MemAvailable:") {
        0 => get("MemFree:"),
        a => a,
    };
    (total, avail)
}

/// (received, sent) byte counters of one interface from `/proc/net/dev`.
pub fn parse_net_dev(text: &str, dev: &str) -> Option<(u64, u64)> {
    text.lines().find_map(|l| {
        let (name, rest) = l.split_once(':')?;
        if name.trim() != dev {
            return None;
        }
        let f: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        Some((*f.first()?, *f.get(8)?))
    })
}

/// First address from `ip -4 -o addr show dev eth0`.
pub fn parse_ip_addr(text: &str) -> Option<String> {
    let rest = text.split(" inet ").nth(1)?;
    Some(rest.split(['/', ' ']).next()?.to_string())
}

/// Pause rules from `uci show firewall`, as MAC addresses.
pub fn parse_uci_paused(text: &str) -> Vec<String> {
    let v = json!({"values": text.lines().filter_map(|l| {
        let name = l.strip_prefix("firewall.")?.split('=').next()?;
        if name.contains('.') { None } else { Some((name.to_string(), Value::Null)) }
    }).collect::<serde_json::Map<String, Value>>()});
    openwrt::paused_from_sections(&v)
}

pub fn valid_mac(s: &str) -> bool {
    s.len() == 17 && s.split(':').count() == 6 && s.split(':').all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()))
}

pub fn valid_container(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)) && !s.starts_with('-')
}

impl Host {
    fn read(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join(path.trim_start_matches('/'))).ok()
    }

    fn counters(&self) -> Option<(u64, u64)> {
        parse_net_dev(&self.read("/proc/net/dev")?, &self.wan)
    }

    pub fn set_paused(&self, mac: &str, pause: bool) -> Result<(), String> {
        if !valid_mac(mac) {
            return Err("bad MAC address".into());
        }
        let sec = openwrt::pause_section(mac);
        let r = &self.runner;
        let _ = r.run("uci", &["-q", "delete", &format!("firewall.{sec}")]);
        if pause {
            let p = |k: &str| format!("firewall.{sec}.{k}");
            r.run("uci", &["set", &format!("firewall.{sec}=rule")])?;
            for (k, v) in [("name", sec.as_str()), ("src", "lan"), ("dest", "wan"), ("target", "REJECT")] {
                r.run("uci", &["set", &format!("{}={v}", p(k))])?;
            }
            r.run("uci", &["set", &format!("{}={}", p("src_mac"), mac.to_uppercase())])?;
        }
        r.run("uci", &["commit", "firewall"])?;
        r.run("/etc/init.d/firewall", &["reload"]).map(|_| ())
    }

    pub fn docker(&self, name: &str, action: &str) -> Result<(), String> {
        if !valid_container(name) || !["start", "stop", "restart"].contains(&action) {
            return Err("bad container request".into());
        }
        self.runner.run("docker", &[action, name]).map(|_| ())
    }

    pub fn action(&self, name: &str) -> Result<(), String> {
        let r = &self.runner;
        match name {
            "reboot" => r.run("reboot", &[]).map(|_| ()),
            "dns" => r.run("/etc/init.d/dnsmasq", &["restart"]).map(|_| ()),
            "dhcp" => r.run("/etc/init.d/odhcpd", &["restart"]).map(|_| ()),
            "wan" => {
                r.run("ifdown", &["wan"])?;
                r.run("ifup", &["wan"]).map(|_| ())
            }
            "snapshot" => r.run("sysupgrade", &["-b", "/tmp/rustylab-snapshot.tar.gz"]).map(|_| ()),
            _ => Err("unknown action".into()),
        }
    }
}

// ------------------------------------------------------------------ shared state

#[derive(Default)]
pub struct Status {
    pub hostname: String,
    pub model: String,
    pub uptime_s: u64,
    pub load1: f32,
    pub mem_total: u64,
    pub mem_free: u64,
    pub temp_c: Option<f32>,
    pub wan_ip: Option<String>,
    pub leases: Vec<Lease>,
    pub paused: Vec<String>,
    pub containers: Option<Vec<ContainerInfo>>,
    pub hist: VecDeque<(f32, f32)>,
    last: Option<(u64, u64, Instant)>,
}

/// The latest internet speed test, measured on this device.
pub struct Speed {
    pub url: String,
    pub plan: speedtest::Plan,
    /// Set while a test runs: the part and its speed right now.
    running: Option<(speedtest::Part, Option<f32>)>,
    last: Option<Result<speedtest::Report, String>>,
}

pub struct Shared {
    pub speed: Mutex<Speed>,
    pub host: Host,
    pub password: String,
    pub status: Mutex<Status>,
}

impl Shared {
    /// Starts a speed test in the background; `/api/status` tells how it goes.
    pub fn start_speed_test(self: &Arc<Self>) -> Result<(), String> {
        let mut s = self.speed.lock().unwrap();
        if s.running.is_some() {
            return Err("a speed test is already running".into());
        }
        s.running = Some((speedtest::Part::Latency, None));
        s.last = None;
        let (url, plan, sh) = (s.url.clone(), s.plan, self.clone());
        std::thread::spawn(move || {
            let r = speedtest::run(&url, plan, &mut |e| {
                if let speedtest::Event::Progress(part, live) = e {
                    sh.speed.lock().unwrap().running = Some((part, live));
                }
            });
            let mut s = sh.speed.lock().unwrap();
            s.running = None;
            s.last = Some(r);
        });
        Ok(())
    }

    fn speed_json(&self) -> Value {
        let s = self.speed.lock().unwrap();
        json!({
            "running": s.running.map(|(p, live)| json!({"part": p.id(), "mbps": live})),
            "result": s.last.as_ref().and_then(|r| r.as_ref().ok()).map(|r| r.json()),
            "error": s.last.as_ref().and_then(|r| r.as_ref().err()),
        })
    }

    /// Reads the host once. `slow` also refreshes things that are costly to ask for.
    pub fn refresh(&self, slow: bool) {
        let h = &self.host;
        let mut s = self.status.lock().unwrap();
        let now = Instant::now();
        if let Some((rx, tx)) = h.counters() {
            let sample = match s.last {
                Some((rx0, tx0, t0)) => {
                    let dt = now.duration_since(t0).as_secs_f32().max(0.05);
                    openwrt::rate_mbps(tx0, tx, dt, rx0, rx)
                }
                None => (0.0, 0.0),
            };
            s.last = Some((rx, tx, now));
            s.hist.push_back(sample);
            while s.hist.len() > 1200 {
                s.hist.pop_front();
            }
        }
        s.uptime_s = h.read("/proc/uptime").map(|t| parse_uptime(&t)).unwrap_or(0);
        s.load1 = h.read("/proc/loadavg").map(|t| parse_loadavg(&t)).unwrap_or(0.0);
        let (t, f) = h.read("/proc/meminfo").map(|t| parse_meminfo(&t)).unwrap_or((0, 0));
        s.mem_total = t;
        s.mem_free = f;
        if !slow {
            return;
        }
        s.hostname = h.read("/proc/sys/kernel/hostname").map(|x| x.trim().to_string()).unwrap_or_default();
        s.model = h.read("/tmp/sysinfo/model").map(|x| x.trim().to_string()).unwrap_or_default();
        s.temp_c = h.read("/sys/class/thermal/thermal_zone0/temp").and_then(|t| openwrt::parse_temp(&t));
        s.leases = h.read("/tmp/dhcp.leases").map(|t| openwrt::parse_leases(&t)).unwrap_or_default();
        s.wan_ip = h.runner.run("ip", &["-4", "-o", "addr", "show", "dev", &h.wan]).ok().and_then(|t| parse_ip_addr(&t));
        s.paused = h.runner.run("uci", &["show", "firewall"]).map(|t| parse_uci_paused(&t)).unwrap_or_default();
        s.containers = h
            .runner
            .run("docker", &["ps", "-a", "--format", "{{.Names}}|{{.Image}}|{{.State}}|{{.Ports}}|{{.Status}}"])
            .ok()
            .map(|t| openwrt::parse_docker_ps(&t));
    }

    pub fn status_json(&self) -> Value {
        let s = self.status.lock().unwrap();
        let (up, down) = s.hist.back().copied().unwrap_or((0.0, 0.0));
        let hist: Vec<[f32; 2]> = s.hist.iter().rev().take(600).rev().map(|(u, d)| [*u, *d]).collect();
        json!({
            "hostname": s.hostname, "model": s.model, "uptime_s": s.uptime_s, "load1": s.load1,
            "mem_total": s.mem_total, "mem_free": s.mem_free, "temp_c": s.temp_c,
            "speedtest": self.speed_json(),
            "wan_ip": s.wan_ip, "wan_dev": self.host.wan,
            "rate": {"up": up, "down": down}, "history": hist,
            "leases": s.leases.iter().map(|l| json!({"hostname": l.hostname, "ip": l.ip, "mac": l.mac,
                "paused": s.paused.iter().any(|m| m.eq_ignore_ascii_case(&l.mac))})).collect::<Vec<_>>(),
            "containers": s.containers.as_ref().map(|c| c.iter().map(|c| json!({"name": c.name, "image": c.image,
                "running": c.running, "port": c.port, "status": c.status})).collect::<Vec<_>>()),
        })
    }
}

// ------------------------------------------------------------------ HTTP

struct Request {
    method: String,
    path: String,
    auth: Option<String>,
    json: bool,
    body: Vec<u8>,
}

fn read_request(stream: &TcpStream) -> Option<Request> {
    let mut r = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    r.by_ref().take(4096).read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next()?.to_string(), parts.next()?.to_string());
    let (mut auth, mut json_ct, mut len) = (None, false, 0usize);
    for _ in 0..64 {
        let mut h = String::new();
        r.by_ref().take(8192).read_line(&mut h).ok()?;
        let h = h.trim_end();
        if h.is_empty() {
            let mut body = vec![0u8; len.min(8192)];
            if len > 8192 {
                return None;
            }
            r.read_exact(&mut body).ok()?;
            return Some(Request { method, path, auth, json: json_ct, body });
        }
        let (k, v) = h.split_once(':')?;
        let v = v.trim();
        match k.to_lowercase().as_str() {
            "authorization" => auth = Some(v.to_string()),
            "content-type" => json_ct = v.to_lowercase().starts_with("application/json"),
            "content-length" => len = v.parse().ok()?,
            _ => {}
        }
    }
    None
}

fn respond(mut s: &TcpStream, code: u16, ctype: &str, body: &[u8], extra: &str) {
    let reason = match code { 200 => "OK", 400 => "Bad Request", 401 => "Unauthorized", 404 => "Not Found", 415 => "Unsupported Media Type", 500 => "Internal Server Error", _ => "Error" };
    let head = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nContent-Security-Policy: default-src 'self'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src 'self' data:\r\nConnection: close\r\n{extra}\r\n",
        body.len()
    );
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body);
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

pub fn b64_encode(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for ch in data.chunks(3) {
        let n = (ch[0] as u32) << 16 | (*ch.get(1).unwrap_or(&0) as u32) << 8 | *ch.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= ch.len() { out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char) } else { out.push('=') }
        }
    }
    out
}

/// Compares without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

pub fn authorized(header: Option<&str>, password: &str) -> bool {
    if password.is_empty() {
        return true;
    }
    let Some(h) = header.and_then(|h| h.strip_prefix("Basic ")) else { return false };
    let Some(raw) = b64_decode(h.trim()) else { return false };
    let text = String::from_utf8_lossy(&raw).into_owned();
    match text.split_once(':') {
        Some((_, pw)) => same(pw.as_bytes(), password.as_bytes()),
        None => false,
    }
}

fn handle(stream: TcpStream, sh: Arc<Shared>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Some(req) = read_request(&stream) else { return respond(&stream, 400, "text/plain", b"bad request", "") };
    if !authorized(req.auth.as_deref(), &sh.password) {
        return respond(&stream, 401, "text/plain", b"password required", "WWW-Authenticate: Basic realm=\"RustyLab OS\", charset=\"UTF-8\"\r\n");
    }
    let path = req.path.split('?').next().unwrap_or("");
    match (req.method.as_str(), path) {
        ("GET", "/") => respond(&stream, 200, "text/html; charset=utf-8", PAGE.as_bytes(), ""),
        ("GET", "/api/status") => respond(&stream, 200, "application/json", sh.status_json().to_string().as_bytes(), ""),
        ("POST", p) if p.starts_with("/api/") => {
            if !req.json {
                return respond(&stream, 415, "application/json", br#"{"error":"send application/json"}"#, "");
            }
            let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            let s = |k: &str| body.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            let result = match p {
                "/api/pause" => sh.host.set_paused(&s("mac"), body.get("pause").and_then(|v| v.as_bool()).unwrap_or(true)),
                "/api/docker" => sh.host.docker(&s("name"), &s("action")),
                "/api/speedtest" => sh.start_speed_test(),
                "/api/action" => sh.host.action(&s("name")),
                _ => Err("unknown request".into()),
            };
            let (code, out) = match result {
                Ok(()) => (200, json!({"ok": true})),
                Err(e) => (400, json!({"ok": false, "error": e})),
            };
            if code == 200 {
                sh.refresh(true);
            }
            respond(&stream, code, "application/json", out.to_string().as_bytes(), "");
        }
        _ => respond(&stream, 404, "text/plain", b"not found", ""),
    }
}

/// Starts sampling and serving. Returns the bound address; the threads run until the process ends.
pub fn start(host: Host, password: String, listen: &str) -> Result<(SocketAddr, Arc<Shared>), String> {
    let addr: SocketAddr = listen.parse().map_err(|_| format!("bad listen address: {listen}"))?;
    if password.is_empty() && !addr.ip().is_loopback() {
        return Err("refusing to listen on the network without a password (set --password or RUSTYLAB_PASSWORD)".into());
    }
    let listener = TcpListener::bind(addr).map_err(|e| format!("cannot listen on {addr}: {e}"))?;
    let bound = listener.local_addr().map_err(|e| e.to_string())?;
    let sh = Arc::new(Shared { speed: Mutex::new(Speed { url: speedtest::base_url(), plan: speedtest::Plan::default(), running: None, last: None }), host, password, status: Mutex::new(Status::default()) });
    sh.refresh(true);
    let sampler = sh.clone();
    std::thread::spawn(move || {
        let mut n = 0u32;
        loop {
            std::thread::sleep(Duration::from_secs(1));
            n += 1;
            sampler.refresh(n % 5 == 0);
        }
    });
    let shared = sh.clone();
    std::thread::spawn(move || {
        for c in listener.incoming().flatten() {
            let sh = shared.clone();
            std::thread::spawn(move || handle(c, sh));
        }
    });
    Ok((bound, sh))
}

// ------------------------------------------------------------------ command line

pub fn wants_cli(args: &[String]) -> bool {
    args.iter().any(|a| a == "--serve" || a == "--mock-openwrt" || a == "--speed-test")
}

pub fn cli_main(args: &[String]) {
    if let Some(i) = args.iter().position(|a| a == "--speed-test") {
        std::process::exit(speedtest::cli(args.get(i + 1).map(|s| s.as_str())));
    }
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    if let Some(port) = flag("--mock-openwrt").or_else(|| args.iter().any(|a| a == "--mock-openwrt").then(|| "8080".to_string())) {
        let addr = openwrt::serve_mock(&format!("0.0.0.0:{port}")).expect("cannot start the stand-in router");
        println!("stand-in OpenWrt router listening on {addr} (user {}, password {})", openwrt::MOCK_USER, openwrt::MOCK_PASS);
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }
    let listen = flag("--listen").or_else(|| std::env::var("RUSTYLAB_LISTEN").ok()).unwrap_or_else(|| "127.0.0.1:4180".into());
    let password = flag("--password").or_else(|| std::env::var("RUSTYLAB_PASSWORD").ok()).unwrap_or_default();
    let wan = flag("--wan").or_else(|| std::env::var("RUSTYLAB_WAN").ok()).unwrap_or_else(|| "eth0".into());
    let root = PathBuf::from(flag("--root").unwrap_or_else(|| "/".into()));
    match start(Host { root, wan, runner: Box::new(SysRunner) }, password, &listen) {
        Ok((addr, _)) => {
            println!("RustyLab OS agent: open http://{addr}/  (Ctrl+C to stop)");
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}

// ------------------------------------------------------------------ the web page

const PAGE: &str = r##"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>RustyLab OS</title>
<link rel="icon" href="data:image/svg+xml,%3Csvg%20xmlns=%22http://www.w3.org/2000/svg%22%20viewBox=%220%200%2064%2064%22%3E%3Crect%20width=%2264%22%20height=%2264%22%20rx=%2215%22%20fill=%22%23ff7a1a%22/%3E%3Cpath%20d=%22M19.8%2039H44.2L49%2047L45%2053H19L15%2047Z%22%20fill=%22%23fff%22/%3E%3Cpath%20d=%22M27%2014V27L15%2047L19%2053H45L49%2047L37%2027V14M23%2014H41%22%20fill=%22none%22%20stroke=%22%23fff%22%20stroke-width=%223.5%22%20stroke-linecap=%22round%22%20stroke-linejoin=%22round%22/%3E%3Ccircle%20cx=%2229%22%20cy=%2233%22%20r=%222.4%22%20fill=%22%23fff%22/%3E%3Ccircle%20cx=%2234%22%20cy=%2223%22%20r=%221.8%22%20fill=%22%23fff%22/%3E%3C/svg%3E">
<style>
:root{--bg:#fff;--surface:#fff;--subtle:#f2f4f7;--line:#e3e7ef;--ink:#14161a;--ink2:#4e5665;--ink3:#6b7382;--blue:#006fff;--ok:#16a34a;--bad:#dc2626;--sel:#edf5ff}
@media (prefers-color-scheme:dark){:root{--bg:#0d0e11;--surface:#1b1c20;--subtle:#23252b;--line:#2c2f38;--ink:#f2f3f5;--ink2:#989ea8;--ink3:#767c87;--blue:#3b8bff;--ok:#22c55e;--bad:#ef4444;--sel:#1a2a45}}
:root[data-theme=light]{--bg:#fff;--surface:#fff;--subtle:#f2f4f7;--line:#e3e7ef;--ink:#14161a;--ink2:#4e5665;--ink3:#6b7382;--blue:#006fff;--ok:#16a34a;--bad:#dc2626;--sel:#edf5ff}
:root[data-theme=dark]{--bg:#0d0e11;--surface:#1b1c20;--subtle:#23252b;--line:#2c2f38;--ink:#f2f3f5;--ink2:#989ea8;--ink3:#767c87;--blue:#3b8bff;--ok:#22c55e;--bad:#ef4444;--sel:#1a2a45}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--ink);font:14px/1.45 system-ui,-apple-system,Segoe UI,sans-serif}
header{display:flex;align-items:center;gap:16px;padding:0 24px;height:56px;border-bottom:1px solid var(--line)}
header svg{flex:none}header .t{flex:1;text-align:center;color:var(--ink2)}header button{width:34px;height:34px;padding:0}
main{display:grid;grid-template-columns:340px 1fr;gap:0;min-height:calc(100vh - 57px)}
@media(max-width:900px){main{grid-template-columns:1fr}}
aside{padding:20px 24px;border-right:1px solid var(--line)}section{padding:20px 28px}
h2{font-size:16px;margin:0 0 10px}h3{font-size:12px;color:var(--ink3);font-weight:600;text-transform:uppercase;letter-spacing:.04em;margin:22px 0 8px}
.kv{display:flex;justify-content:space-between;padding:5px 0;color:var(--ink2)}.kv span:last-child{color:var(--ink)}
.up{color:var(--blue)}.down{color:var(--ok)}canvas{width:100%;height:190px;display:block}
table{width:100%;border-collapse:collapse}th{font-weight:500;color:var(--ink3);text-align:left;font-size:12px;padding:6px 8px}td{padding:8px;border-top:1px solid var(--line)}
button{font:inherit;color:var(--ink);background:var(--surface);border:1px solid var(--line);border-radius:9px;padding:6px 12px;cursor:pointer}button:hover{background:var(--subtle)}
button.p{background:var(--blue);border-color:var(--blue);color:#fff}.row{display:flex;gap:8px;flex-wrap:wrap;margin-top:6px}
.dot{display:inline-block;width:8px;height:8px;border-radius:50%;margin-right:8px;background:var(--ink3)}.dot.on{background:var(--ok)}
.card{display:flex;align-items:center;justify-content:space-between;gap:12px;border:1px solid var(--line);border-radius:12px;padding:10px 14px;margin-bottom:8px}
#msg{position:fixed;left:50%;bottom:24px;transform:translateX(-50%);background:#14161a;color:#fff;padding:10px 16px;border-radius:12px;display:none}
</style></head><body>
<header><svg width="30" height="30" role="img" aria-label="RustyLab" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="15" fill="#ff7a1a"/><path d="M19.8 39H44.2L49 47L45 53H19L15 47Z" fill="#fff"/><path d="M27 14V27L15 47L19 53H45L49 47L37 27V14M23 14H41" fill="none" stroke="#fff" stroke-width="3.5" stroke-linecap="round" stroke-linejoin="round"/><circle cx="29" cy="33" r="2.4" fill="#fff"/><circle cx="34" cy="23" r="1.8" fill="#fff"/></svg><span class="t" id="host">RustyLab</span><button id="theme" title="Light / dark">&#9680;</button></header>
<main>
<aside>
 <h2>Gateway</h2>
 <div class="kv"><span>Model</span><span id="model">-</span></div>
 <div class="kv"><span>Uptime</span><span id="uptime">-</span></div>
 <div class="kv"><span>WAN IPv4</span><span id="wanip">-</span></div>
 <div class="kv"><span>Load</span><span id="load">-</span></div>
 <div class="kv"><span>Memory</span><span id="mem">-</span></div>
 <div class="kv"><span>Temperature</span><span id="temp">-</span></div>
 <h3>Quick actions</h3>
 <div class="row" id="actions"></div>
</aside>
<section>
 <h2>Live internet throughput <span class="up" id="rup"></span> <span class="down" id="rdown"></span></h2>
 <canvas id="chart"></canvas>
 <h3>Speed test</h3>
 <div class="card"><div><div id="spd">Measured on this device, not over your Wi-Fi.</div><div id="spdnote" style="color:var(--ink3)">Contacts a public test server and uses the full line for about 15 seconds.</div></div><button id="spdgo">Start test</button></div>
 <h3>Clients</h3>
 <table><thead><tr><th>Device</th><th>IP address</th><th>MAC address</th><th></th></tr></thead><tbody id="clients"></tbody></table>
 <h3 id="ctitle">Containers</h3>
 <div id="containers"></div>
</section></main>
<div id="msg"></div>
<script>
"use strict";
const $=id=>document.getElementById(id);
const rate=v=>v>=1000?(v/1000).toFixed(2)+" Gbps":v>=100?v.toFixed(0)+" Mbps":v>=1?v.toFixed(1)+" Mbps":(v*1000).toFixed(0)+" Kbps";
function say(t){const m=$("msg");m.textContent=t;m.style.display="block";clearTimeout(say.t);say.t=setTimeout(()=>m.style.display="none",3500)}
async function post(path,body,ask){
  if(ask&&!confirm(ask))return;
  try{const r=await fetch(path,{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify(body)});
    const j=await r.json();say(j.ok?"Done":"Failed: "+(j.error||r.status));load()}catch(e){say("Failed: "+e)}
}
const css=n=>getComputedStyle(document.documentElement).getPropertyValue(n).trim();
function chart(h){
  const c=$("chart"),d=devicePixelRatio||1,w=c.clientWidth,ht=c.clientHeight;c.width=w*d;c.height=ht*d;
  const x=c.getContext("2d");x.scale(d,d);x.clearRect(0,0,w,ht);
  const n=Math.max(2,Math.floor(w/3)),s=h.slice(-n),mid=ht/2,half=mid-4;
  let m=5;for(const[u,dn]of s)m=Math.max(m,u,dn);
  x.fillStyle=css("--line");x.fillRect(0,mid,w,1);
  s.forEach(([u,dn],i)=>{const px=w-(s.length-i)*3+1;
    x.fillStyle=css("--blue");const a=Math.max(1,u/m*half);x.fillRect(px,mid-a,2,a);
    x.fillStyle=css("--ok");const b=Math.max(1,dn/m*half);x.fillRect(px,mid+1,2,b)});
}
function speed(s){
  const o=$("spd"),n=$("spdnote"),b=$("spdgo"),num=(v,f)=>v==null?"–":f(v);
  b.disabled=!!s.running;b.textContent=s.running?"Testing…":s.result||s.error?"Run again":"Start test";
  if(s.running){o.textContent="Testing "+s.running.part+(s.running.mbps==null?"…":": "+rate(s.running.mbps))}
  else if(s.error){o.textContent="The test failed";n.textContent=s.error}
  else if(s.result){const r=s.result,d=document.createElement("span"),u=document.createElement("span");
    d.className="down";d.textContent="↓ "+num(r.down_mbps,rate);u.className="up";u.textContent=" ↑ "+num(r.up_mbps,rate)+" ";
    o.replaceChildren(d,u,num(r.latency_ms,v=>v.toFixed(1)+" ms"));n.textContent=r.problem||"Measured on this device."}
}
function td(t){const e=document.createElement("td");e.textContent=t;return e}
async function load(){
  let j;try{j=await(await fetch("/api/status")).json()}catch(e){return}
  $("host").textContent=j.hostname||"RustyLab";$("model").textContent=j.model||"-";
  const u=j.uptime_s;$("uptime").textContent=Math.floor(u/86400)+"d "+Math.floor(u/3600)%24+"h "+Math.floor(u/60)%60+"m";
  $("wanip").textContent=j.wan_ip||"-";$("load").textContent=j.load1.toFixed(2);
  $("mem").textContent=j.mem_total?Math.round((1-j.mem_free/j.mem_total)*100)+"% of "+(j.mem_total/1e9).toFixed(1)+" GB":"-";
  $("temp").textContent=j.temp_c==null?"-":j.temp_c.toFixed(0)+" °C";
  $("rup").textContent="↑ "+rate(j.rate.up);$("rdown").textContent="↓ "+rate(j.rate.down);chart(j.history);speed(j.speedtest);
  const tb=$("clients");tb.replaceChildren();
  for(const l of j.leases){const tr=document.createElement("tr");tr.append(td(l.hostname),td(l.ip),td(l.mac));
    const t=document.createElement("td"),b=document.createElement("button");b.textContent=l.paused?"Resume internet":"Pause internet";
    b.onclick=()=>post("/api/pause",{mac:l.mac,pause:!l.paused});t.append(b);tr.append(t);tb.append(tr)}
  const cs=$("containers");cs.replaceChildren();$("ctitle").style.display=j.containers?"":"none";
  for(const c of j.containers||[]){const d=document.createElement("div");d.className="card";
    const i=document.createElement("div"),dot=document.createElement("span");dot.className="dot"+(c.running?" on":"");
    const nm=document.createElement("b");nm.textContent=c.name;const st=document.createElement("div");st.style.color="var(--ink3)";st.textContent=c.image+" · "+c.status;
    const top=document.createElement("div");top.append(dot,nm);i.append(top,st);
    const r=document.createElement("div");r.className="row";
    for(const a of c.running?["restart","stop"]:["start"]){const b=document.createElement("button");b.textContent=a[0].toUpperCase()+a.slice(1);
      b.onclick=()=>post("/api/docker",{name:c.name,action:a});r.append(b)}
    d.append(i,r);cs.append(d)}
}
const acts=[["Restart gateway","reboot","Restart the router? The network drops for about a minute."],["Flush DNS cache","dns"],["Renew DHCP leases","dhcp","Restart the DHCP service?"],["Reconnect WAN","wan","Redial the uplink?"],["Create snapshot","snapshot"]];
for(const[t,k,ask]of acts){const b=document.createElement("button");b.textContent=t;b.onclick=()=>post("/api/action",{name:k},ask);$("actions").append(b)}
$("spdgo").onclick=()=>post("/api/speedtest",{});
$("theme").onclick=()=>{const r=document.documentElement;const dark=(r.dataset.theme||(matchMedia("(prefers-color-scheme:dark)").matches?"dark":"light"))==="dark";r.dataset.theme=dark?"light":"dark";load()};
load();setInterval(load,1000);
</script></body></html>
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as M;

    struct Rec(Arc<M<Vec<String>>>);
    impl Runner for Rec {
        fn run(&self, cmd: &str, args: &[&str]) -> Result<String, String> {
            self.0.lock().unwrap().push(format!("{cmd} {}", args.join(" ")));
            match (cmd, args.first().copied()) {
                ("docker", Some("ps")) => Ok("web|nginx|running|0.0.0.0:8080->80/tcp|Up 2 hours\n".into()),
                ("uci", Some("show")) => Ok("firewall.cfg1=defaults\nfirewall.rustylab_pause_024CAB00000A=rule\nfirewall.rustylab_pause_024CAB00000A.name='x'\n".into()),
                ("ip", _) => Ok("2: eth0    inet 203.0.113.9/24 brd 203.0.113.255 scope global eth0\n".into()),
                _ => Ok(String::new()),
            }
        }
    }

    fn fixture(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rustylab-test-{}-{tag}", std::process::id()));
        for (p, t) in [
            ("proc/uptime", "3650.50 100.0\n"),
            ("proc/loadavg", "0.42 0.30 0.20 1/100 999\n"),
            ("proc/meminfo", "MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 400 kB\n"),
            ("proc/net/dev", "Inter-|   Receive |  Transmit\n face |bytes packets errs drop fifo frame compressed multicast|bytes packets errs drop fifo colls carrier compressed\n  eth0: 1000 10 0 0 0 0 0 0 500 5 0 0 0 0 0 0\n    lo: 1 1 0 0 0 0 0 0 1 1 0 0 0 0 0 0\n"),
            ("proc/sys/kernel/hostname", "mockbox\n"),
            ("tmp/dhcp.leases", "1767000000 02:4c:ab:00:00:0a 192.168.1.10 studio-mac *\n"),
            ("tmp/sysinfo/model", "Test Router\n"),
            ("sys/class/thermal/thermal_zone0/temp", "48000\n"),
        ] {
            let f = d.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, t).unwrap();
        }
        d
    }

    fn up(tag: &str, password: &str) -> (SocketAddr, Arc<Shared>, Arc<M<Vec<String>>>) {
        let log = Arc::new(M::new(Vec::new()));
        let host = Host { root: fixture(tag), wan: "eth0".into(), runner: Box::new(Rec(log.clone())) };
        let (a, s) = start(host, password.into(), "127.0.0.1:0").unwrap();
        (a, s, log)
    }

    fn auth(pw: &str) -> String {
        format!("Basic {}", b64_encode(format!("admin:{pw}").as_bytes()))
    }

    #[test]
    fn parses_linux_files() {
        assert_eq!(parse_uptime("3650.50 1"), 3650);
        assert!((parse_loadavg("0.42 0.3") - 0.42).abs() < 1e-6);
        assert_eq!(parse_meminfo("MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 400 kB\n"), (1024000, 409600));
        assert_eq!(parse_meminfo("MemTotal: 10 kB\nMemFree: 5 kB\n"), (10240, 5120));
        let dev = "  eth0: 1000 10 0 0 0 0 0 0 500 5 0 0 0 0 0 0\n";
        assert_eq!(parse_net_dev(dev, "eth0"), Some((1000, 500)));
        assert_eq!(parse_net_dev(dev, "wan"), None);
        assert_eq!(parse_ip_addr("2: eth0    inet 10.1.2.3/24 brd 10.1.2.255").as_deref(), Some("10.1.2.3"));
        assert_eq!(parse_uci_paused("firewall.cfg1=defaults\nfirewall.rustylab_pause_024CAB00000A=rule\nfirewall.rustylab_pause_024CAB00000A.src='lan'\n"), vec!["02:4C:AB:00:00:0A".to_string()]);
    }

    #[test]
    fn input_checks_reject_odd_values() {
        assert!(valid_mac("02:4C:AB:00:00:0A") && !valid_mac("02:4C:AB:00:00") && !valid_mac("02:4C:AB:00:00:0G") && !valid_mac("; reboot ;"));
        assert!(valid_container("home-assistant_1.x") && !valid_container("-rm") && !valid_container("a b") && !valid_container("a;b") && !valid_container(""));
    }

    #[test]
    fn base64_and_password_check() {
        assert_eq!(b64_encode(b"admin:secret"), "YWRtaW46c2VjcmV0");
        assert_eq!(b64_decode("YWRtaW46c2VjcmV0").unwrap(), b"admin:secret");
        assert!(authorized(Some(&auth("pw")), "pw"));
        assert!(!authorized(Some(&auth("nope")), "pw"));
        assert!(!authorized(None, "pw"));
        assert!(authorized(None, ""));
    }

    #[test]
    fn refuses_network_listening_without_a_password() {
        let host = Host { root: fixture("np"), wan: "eth0".into(), runner: Box::new(SysRunner) };
        assert!(start(host, String::new(), "0.0.0.0:0").err().unwrap().contains("password"));
    }

    #[test]
    fn serves_status_and_requires_the_password() {
        let (addr, sh, _) = up("status", "pw");
        let url = format!("http://{addr}/api/status");
        let e = ureq::get(&url).call().unwrap_err();
        assert!(matches!(e, ureq::Error::Status(401, _)));
        let v: Value = ureq::get(&url).set("Authorization", &auth("pw")).call().unwrap().into_json().unwrap();
        assert_eq!(v["hostname"], "mockbox");
        assert_eq!(v["model"], "Test Router");
        assert_eq!(v["uptime_s"], 3650);
        assert_eq!(v["temp_c"], 48.0);
        assert_eq!(v["wan_ip"], "203.0.113.9");
        assert_eq!(v["leases"][0]["hostname"], "studio-mac");
        assert_eq!(v["leases"][0]["paused"], true);
        assert_eq!(v["containers"][0]["name"], "web");
        let page = ureq::get(&format!("http://{addr}/")).set("Authorization", &auth("pw")).call().unwrap().into_string().unwrap();
        assert!(page.contains("RustyLab OS"));
        assert!(sh.status.lock().unwrap().hist.len() >= 1);
    }

    #[test]
    fn commands_are_validated_and_run_without_a_shell() {
        let (addr, _, log) = up("cmd", "pw");
        let post = |path: &str, body: Value, json: bool| {
            let mut r = ureq::post(&format!("http://{addr}{path}")).set("Authorization", &auth("pw"));
            r = r.set("Content-Type", if json { "application/json" } else { "text/plain" });
            r.send_string(&body.to_string())
        };
        // not JSON: refused, nothing runs
        assert!(matches!(post("/api/action", json!({"name": "reboot"}), false).unwrap_err(), ureq::Error::Status(415, _)));
        assert!(!log.lock().unwrap().iter().any(|l| l.starts_with("reboot")));
        // bad input
        assert!(matches!(post("/api/pause", json!({"mac": "x; reboot", "pause": true}), true).unwrap_err(), ureq::Error::Status(400, _)));
        assert!(matches!(post("/api/docker", json!({"name": "a;b", "action": "stop"}), true).unwrap_err(), ureq::Error::Status(400, _)));
        assert!(matches!(post("/api/docker", json!({"name": "web", "action": "rm"}), true).unwrap_err(), ureq::Error::Status(400, _)));
        assert!(matches!(post("/api/action", json!({"name": "format-disk"}), true).unwrap_err(), ureq::Error::Status(400, _)));
        // good requests
        assert!(post("/api/pause", json!({"mac": "02:4c:ab:00:00:0b", "pause": true}), true).is_ok());
        assert!(post("/api/docker", json!({"name": "web", "action": "restart"}), true).is_ok());
        assert!(post("/api/action", json!({"name": "dns"}), true).is_ok());
        let l = log.lock().unwrap().join("\n");
        for want in ["uci set firewall.rustylab_pause_024CAB00000B.src_mac=02:4C:AB:00:00:0B", "uci commit firewall", "/etc/init.d/firewall reload", "docker restart web", "/etc/init.d/dnsmasq restart"] {
            assert!(l.contains(want), "missing {want:?} in\n{l}");
        }
    }

    #[test]
    fn speed_test_runs_once_at_a_time_and_ends_in_the_status() {
        let (addr, sh, _) = up("speed", "pw");
        {
            let mut s = sh.speed.lock().unwrap();
            s.url = speedtest::testing::server(false);
            s.plan = speedtest::testing::QUICK;
        }
        let post = |pw: &str| ureq::post(&format!("http://{addr}/api/speedtest")).set("Authorization", &auth(pw)).send_json(json!({}));
        assert!(matches!(post("nope").unwrap_err(), ureq::Error::Status(401, _)));
        assert!(sh.status_json()["speedtest"]["running"].is_null());
        assert!(post("pw").is_ok());
        assert!(matches!(post("pw").unwrap_err(), ureq::Error::Status(400, _)));
        let until = Instant::now() + Duration::from_secs(20);
        let v = loop {
            let v = sh.status_json()["speedtest"].clone();
            if v["running"].is_null() { break v; }
            assert!(Instant::now() < until, "still running: {v}");
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(v["result"]["down_mbps"].as_f64().unwrap() > 1.0, "{v}");
        assert!(v["error"].is_null());
    }

    #[test]
    fn rate_comes_from_counter_changes() {
        let (_, sh, _) = up("rate", "");
        let dev = sh.host.root.join("proc/net/dev");
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(&dev, "  eth0: 126000000 10 0 0 0 0 0 0 25500000 5 0 0 0 0 0 0\n").unwrap();
        sh.refresh(false);
        let (u, d) = *sh.status.lock().unwrap().hist.back().unwrap();
        assert!(d > 100.0, "download should be large, got {d}");
        assert!(u > 10.0 && u < d, "upload should be smaller, got {u}");
    }
}
