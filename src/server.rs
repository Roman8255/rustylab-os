//! Router agent: `rustylab-os --serve`.
//!
//! Runs on the OpenWrt router itself (or any Linux box, or a Mac for a try-out), reads the
//! system's own files and commands, and serves a small web console plus a JSON API.
//! No window code is needed, so it builds small and static (see `docker/router.Dockerfile`).
//!
//! Safety: it only listens on the loopback address unless you give it a password; the
//! password is checked on every request; commands only accept strictly validated input and
//! are started without a shell; POSTs must be JSON, which browsers will not send
//! cross-site without a permission check that this server never grants. Packet capture is
//! off until someone starts it, and its interface comes from the command line only.
use crate::openwrt::{self, ContainerInfo, Lease};
use crate::speedtest;
use crate::traffic::{self, capture, conntrack, dissect, filter::Filter, flows, pcap};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv6Addr, SocketAddr, TcpListener, TcpStream};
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
    /// The home-side interface that packet capture listens on.
    pub lan: String,
    /// Where captured bytes come from. Replaced by a fake in tests.
    pub capture: Arc<dyn capture::Source>,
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

    /// Like `read`, but never more than `max` bytes; empty when the file cannot be read.
    fn read_bounded(&self, path: &str, max: u64) -> String {
        let mut buf = Vec::new();
        if let Ok(f) = std::fs::File::open(self.root.join(path.trim_start_matches('/'))) {
            let _ = f.take(max).read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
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
    /// The LAN's public IPv6 /64s.
    pub lan6: Vec<Ipv6Addr>,
    pub leases: Vec<Lease>,
    pub paused: Vec<String>,
    /// `None` when the firewall could not be read.
    pub offload: Option<bool>,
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
    pub traffic: capture::Capture,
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
        let firewall = h.runner.run("uci", &["show", "firewall"]).ok();
        s.paused = firewall.as_deref().map(parse_uci_paused).unwrap_or_default();
        s.offload = firewall.as_deref().map(openwrt::parse_uci_offload);
        s.containers = h
            .runner
            .run("docker", &["ps", "-a", "--format", "{{.Names}}|{{.Image}}|{{.State}}|{{.Ports}}|{{.Status}}"])
            .ok()
            .map(|t| openwrt::parse_docker_ps(&t));
        if let Ok(t) = h.runner.run("ip", &["-6", "-o", "addr", "show", "dev", &h.lan]) {
            s.lan6 = openwrt::parse_ip6_prefixes(&t);
        }
        // never hold the status and the store locks together
        let lan6 = s.lan6.clone();
        drop(s);
        self.store().set_home_prefixes(&lan6);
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

// ------------------------------------------------------------------ traffic requests

/// Most packets in one list, and how many without `limit`.
const MAX_LIST: usize = 2000;
const DEFAULT_LIST: usize = 500;
const MAX_FILTER: usize = 500;
const MAX_FLOWS: usize = 1000;

/// Decodes `%xx` and `+`. `None` for a broken escape or bytes that are not UTF-8.
fn percent_decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    let hex = |b: Option<u8>| (b? as char).to_digit(16);
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'+' => b' ',
            b'%' => (hex(bytes.next())? * 16 + hex(bytes.next())?) as u8,
            b => b,
        });
    }
    String::from_utf8(out).ok()
}

fn parse_query(q: &str) -> Option<HashMap<String, String>> {
    q.split('&')
        .filter(|p| !p.is_empty())
        .take(16)
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            Some((percent_decode(k)?, percent_decode(v)?))
        })
        .collect()
}

fn number<T: std::str::FromStr>(q: &HashMap<String, String>, key: &str) -> Result<Option<T>, (u16, String)> {
    match q.get(key) {
        None => Ok(None),
        Some(v) => v.parse().map(Some).map_err(|_| (400, format!("bad {key}"))),
    }
}

struct Reply {
    ctype: &'static str,
    body: Vec<u8>,
    extra: String,
}

impl Reply {
    fn json(v: Value) -> Reply {
        Reply { ctype: "application/json", body: v.to_string().into_bytes(), extra: String::new() }
    }
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

fn flow_json(f: &traffic::Flow) -> Value {
    json!({"local": f.local.to_string(), "local_port": f.local_port, "remote": f.remote.to_string(), "remote_port": f.remote_port,
        "transport": f.transport.label(), "proto": f.proto.label(), "name": f.name, "up": f.up, "down": f.down,
        "packets": f.packets, "state": f.state})
}

impl Shared {
    fn traffic_status(&self) -> Value {
        // ask the capture first: it takes its own lock before the store's
        let (running, error, preset) = (self.traffic.running(), self.traffic.error(), self.traffic.preset());
        let offload = self.status.lock().unwrap_or_else(|e| e.into_inner()).offload;
        let store = self.store();
        json!({"offload": offload, "running": running, "iface": self.traffic.iface, "error": error,
            "preset": {"kind": preset.kind(), "value": preset.value()},
            "home6": store.home_prefixes().iter().map(Ipv6Addr::to_string).collect::<Vec<_>>(),
            "count": store.packets().len(), "next_seq": store.next_seq(), "dropped": store.dropped()})
    }

    fn store(&self) -> std::sync::MutexGuard<'_, flows::Store> {
        self.traffic.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Device names from the DHCP leases, by address. Call without the store's lock.
    fn lease_names(&self) -> HashMap<String, String> {
        let s = self.status.lock().unwrap_or_else(|e| e.into_inner());
        // a lease without a name carries the address in its place
        s.leases.iter().filter(|l| l.hostname != l.ip).map(|l| (l.ip.clone(), l.hostname.clone())).collect()
    }

    fn traffic_packets(&self, q: &HashMap<String, String>) -> Result<Reply, (u16, String)> {
        let since: u64 = number(q, "since")?.unwrap_or(0);
        let limit = number::<usize>(q, "limit")?.unwrap_or(DEFAULT_LIST).clamp(1, MAX_LIST);
        let text = q.get("filter").map(String::as_str).unwrap_or("");
        if text.len() > MAX_FILTER {
            return Err((400, "filter is too long".into()));
        }
        let filter = Filter::parse(text).map_err(|e| (400, e))?;
        let names = self.lease_names();
        let store = self.store();
        let mut list = Vec::new();
        let mut next = store.next_seq();
        let mut scanned = since;
        for p in store.packets().iter().skip_while(|p| p.seq < since) {
            if list.len() == limit {
                next = scanned; // there is more: go on right after the last one looked at
                break;
            }
            scanned = p.seq + 1;
            if filter.matches(p) {
                let (src, dst) = (p.d.src(), p.d.dst());
                list.push(json!({"seq": p.seq, "t_us": p.raw.ts_us, "len": p.raw.orig_len, "src_name": names.get(&src),
                    "dst_name": names.get(&dst), "src": src, "dst": dst,
                    "proto": p.d.proto.label(), "info": p.d.info}));
            }
        }
        drop(store);
        Ok(Reply::json(json!({"next": next, "packets": list})))
    }

    fn traffic_packet(&self, q: &HashMap<String, String>) -> Result<Reply, (u16, String)> {
        let seq: u64 = number(q, "seq")?.ok_or((400, "seq is missing".to_string()))?;
        let store = self.store();
        let p = store.get(seq).ok_or((404, "that packet is no longer kept".to_string()))?;
        let (seq, data) = (p.seq, p.raw.data.clone());
        drop(store);
        let range = |r: (usize, usize)| [r.0, r.1];
        let layers: Vec<Value> = dissect::layers(&data)
            .iter()
            .map(|l| {
                let fields: Vec<Value> = l.fields.iter().map(|f| json!({"name": f.name, "value": f.value, "range": range(f.range)})).collect();
                json!({"name": l.name, "range": range(l.range), "fields": fields})
            })
            .collect();
        Ok(Reply::json(json!({"seq": seq, "layers": layers, "hex": hex(&data)})))
    }

    fn traffic_pcap(&self, q: &HashMap<String, String>) -> Result<Reply, (u16, String)> {
        let since: u64 = number(q, "since")?.unwrap_or(0);
        let limit: usize = number(q, "limit")?.unwrap_or(usize::MAX).max(1);
        let store = self.store();
        let wanted = || store.packets().iter().skip_while(|p| p.seq < since);
        let next = match wanted().nth(limit) {
            Some(first_left_out) => first_left_out.seq,
            None => store.next_seq(),
        };
        let body = pcap::to_bytes(wanted().take(limit).map(|p| &p.raw));
        // packets the reader was due that the limits pushed out; a `clear` is not a gap
        let oldest = store.packets().front().map_or(store.next_seq(), |p| p.seq);
        let missed = if since == 0 { 0 } else { oldest.saturating_sub(since).min(store.dropped()) };
        drop(store);
        let extra = format!("X-Next-Seq: {next}\r\nX-Missed: {missed}\r\nContent-Disposition: attachment; filename=\"rustylab.pcap\"\r\n");
        Ok(Reply { ctype: "application/vnd.tcpdump.pcap", body, extra })
    }

    /// From the captured packets, or from the kernel's table when nothing was captured.
    fn traffic_flows(&self) -> Reply {
        let names = self.lease_names();
        let store = self.store();
        let mut list = store.flows();
        let mut protocols = store.protocols();
        let lan6 = store.home_prefixes().to_vec();
        drop(store);
        let mut source = "capture";
        if list.is_empty() {
            source = "conntrack";
            protocols.clear();
            let table = self.host.read_bounded("/proc/net/nf_conntrack", 4 << 20);
            list = conntrack::parse_with(&table, &|ip| flows::is_home(ip, &lan6));
        }
        let devices: Vec<Value> = flows::by_device(&list)
            .iter()
            .map(|d| {
                let talked: Vec<Value> = d.names.iter().take(20).map(|(n, b)| json!({"name": n, "bytes": b})).collect();
                let ip = d.ip.to_string();
                json!({"hostname": names.get(&ip), "ip": ip, "up": d.up, "down": d.down, "flows": d.flows, "names": talked})
            })
            .collect();
        let protocols: Vec<Value> = protocols.iter().map(|(p, n, b)| json!({"proto": p.label(), "packets": n, "bytes": b})).collect();
        let list: Vec<Value> = list
            .iter()
            .take(MAX_FLOWS)
            .map(|f| {
                let mut v = flow_json(f);
                v["hostname"] = json!(names.get(&f.local.to_string()));
                v
            })
            .collect();
        Reply::json(json!({"source": source, "flows": list, "devices": devices, "protocols": protocols}))
    }

    fn traffic_get(&self, path: &str, query: &str) -> Result<Reply, (u16, String)> {
        let q = parse_query(query).ok_or((400, "bad query".to_string()))?;
        match path {
            "/api/traffic/status" => Ok(Reply::json(self.traffic_status())),
            "/api/traffic/packets" => self.traffic_packets(&q),
            "/api/traffic/packet" => self.traffic_packet(&q),
            "/api/traffic/pcap" => self.traffic_pcap(&q),
            "/api/traffic/flows" => Ok(self.traffic_flows()),
            _ => Err((404, "not found".into())),
        }
    }

    fn traffic_action(&self, request: &Value) -> Result<(), String> {
        match request.get("action").and_then(Value::as_str).unwrap_or("") {
            "start" => self.traffic.start(preset_of(request)?),
            "stop" => {
                self.traffic.stop();
                Ok(())
            }
            "clear" => {
                self.traffic.clear();
                Ok(())
            }
            _ => Err("unknown action".into()),
        }
    }
}

/// The preset of a start request. A field that is misspelt or of the wrong type is an
/// error: it must never turn into "capture everything".
fn preset_of(request: &Value) -> Result<capture::Preset, String> {
    let unknown = || "unknown capture preset".to_string();
    if !request.as_object().is_some_and(|o| o.keys().all(|k| ["action", "preset", "value"].contains(&k.as_str()))) {
        return Err(unknown());
    }
    let word = |key, default| match request.get(key) {
        None => Ok(default),
        Some(v) => v.as_str().ok_or_else(unknown),
    };
    capture::Preset::parse(word("preset", "all")?, word("value", "")?)
}

// ------------------------------------------------------------------ routing

fn handle(stream: TcpStream, sh: Arc<Shared>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let Some(req) = read_request(&stream) else { return respond(&stream, 400, "text/plain", b"bad request", "") };
    if !authorized(req.auth.as_deref(), &sh.password) {
        return respond(&stream, 401, "text/plain", b"password required", "WWW-Authenticate: Basic realm=\"RustyLab OS\", charset=\"UTF-8\"\r\n");
    }
    let (path, query) = req.path.split_once('?').unwrap_or((&req.path, ""));
    match (req.method.as_str(), path) {
        ("GET", "/") => respond(&stream, 200, "text/html; charset=utf-8", PAGE.as_bytes(), ""),
        ("GET", "/api/status") => respond(&stream, 200, "application/json", sh.status_json().to_string().as_bytes(), ""),
        ("GET", p) if p.starts_with("/api/traffic/") => match sh.traffic_get(p, query) {
            Ok(r) => respond(&stream, 200, r.ctype, &r.body, &r.extra),
            Err((code, e)) => respond(&stream, code, "application/json", json!({"error": e}).to_string().as_bytes(), ""),
        },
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
                "/api/traffic" => sh.traffic_action(&body),
                _ => Err("unknown request".into()),
            };
            let (code, out) = match result {
                Ok(()) => (200, json!({"ok": true})),
                Err(e) => (400, json!({"ok": false, "error": e})),
            };
            // capture changes nothing on the router, so no costly re-read for it
            if code == 200 && p != "/api/traffic" {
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
    let traffic = capture::Capture::new(host.capture.clone(), &host.lan, bound.port(), capture::MAX_RUN);
    let sh = Arc::new(Shared { speed: Mutex::new(Speed { url: speedtest::base_url(), plan: speedtest::Plan::default(), running: None, last: None }), host, password, status: Mutex::new(Status::default()), traffic });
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
    let lan = flag("--lan").or_else(|| std::env::var("RUSTYLAB_LAN").ok()).unwrap_or_else(|| "br-lan".into());
    let root = PathBuf::from(flag("--root").unwrap_or_else(|| "/".into()));
    let capture = Arc::new(capture::Tcpdump::default());
    match start(Host { root, wan, lan, capture, runner: Box::new(SysRunner) }, password, &listen) {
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
button.p{background:var(--blue);border-color:var(--blue);color:#fff}button:disabled{opacity:.45;cursor:default}.row{display:flex;gap:8px;flex-wrap:wrap;margin-top:6px}
.dot{display:inline-block;width:8px;height:8px;border-radius:50%;margin-right:8px;background:var(--ink3)}.dot.on{background:var(--ok)}
.card{display:flex;align-items:center;justify-content:space-between;gap:12px;border:1px solid var(--line);border-radius:12px;padding:10px 14px;margin-bottom:8px}
nav{display:flex;gap:4px}nav button[aria-selected=true],.tabs button[aria-selected=true]{background:var(--sel);border-color:var(--blue);color:var(--blue)}
header nav button{width:auto;height:34px;padding:0 12px}
[hidden]{display:none!important}
#traffic{padding:20px 28px}#traffic .bar{display:flex;gap:8px;flex-wrap:wrap;align-items:center;margin-bottom:10px}
#tstate{color:var(--ink2)}.err{color:var(--bad)}.warn{color:#b45309;margin-top:6px}.muted{color:var(--ink3)}a{color:var(--blue)}
.tabs{display:flex;gap:4px;margin-bottom:12px;border-bottom:1px solid var(--line);padding-bottom:8px}
select,#tvalue{font:inherit;color:var(--ink);background:var(--surface);border:1px solid var(--line);border-radius:9px;padding:6px 8px}
input[type=search]{font:inherit;color:var(--ink);background:var(--surface);border:1px solid var(--line);border-radius:9px;padding:6px 10px;flex:1;min-width:220px}
.scroll{overflow:auto;max-height:50vh;border:1px solid var(--line);border-radius:12px}
.scroll th{position:sticky;top:0;background:var(--subtle)}.scroll td{padding:3px 8px;font-size:13px;white-space:nowrap}
#plist tr{cursor:pointer}#plist tr:hover{background:var(--subtle)}#plist tr.sel{background:var(--sel)}
.detail{display:grid;grid-template-columns:1fr 1fr;gap:16px;margin-top:12px}@media(max-width:900px){.detail{grid-template-columns:1fr}}
.detail>div{overflow:auto;max-height:40vh;border:1px solid var(--line);border-radius:12px;padding:10px 14px;font-size:13px}
.field{padding:1px 0 1px 18px;cursor:pointer;overflow-wrap:anywhere}.field:hover{background:var(--subtle)}summary{cursor:pointer;font-weight:600}
pre{margin:0;font:12px/1.6 ui-monospace,Menlo,Consolas,monospace}pre .hl{background:var(--blue);color:#fff}
.group{margin-bottom:18px;overflow-x:auto}.share{height:6px;border-radius:3px;background:var(--blue)}
#msg{position:fixed;left:50%;bottom:24px;transform:translateX(-50%);background:#14161a;color:#fff;padding:10px 16px;border-radius:12px;display:none}
</style></head><body>
<header><svg width="30" height="30" role="img" aria-label="RustyLab" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="15" fill="#ff7a1a"/><path d="M19.8 39H44.2L49 47L45 53H19L15 47Z" fill="#fff"/><path d="M27 14V27L15 47L19 53H45L49 47L37 27V14M23 14H41" fill="none" stroke="#fff" stroke-width="3.5" stroke-linecap="round" stroke-linejoin="round"/><circle cx="29" cy="33" r="2.4" fill="#fff"/><circle cx="34" cy="23" r="1.8" fill="#fff"/></svg><span class="t" id="host">RustyLab</span><nav><button id="nav-overview">Overview</button><button id="nav-traffic">Traffic</button></nav><button id="theme" title="Light / dark">&#9680;</button></header>
<main id="overview">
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
<div id="traffic" hidden>
 <div class="bar"><h2 style="margin:0 8px 0 0">Traffic</h2><select id="tpreset" aria-label="What to capture"><option value="all">Everything</option><option value="device">One device</option><option value="dns">DNS only</option><option value="port">One port</option></select><input id="tvalue" maxlength="45" aria-label="Preset value" hidden><button class="p" id="tstart">Start</button><button id="tstop">Stop</button><button id="tclear">Clear</button>
  <span id="tstate">-</span><span style="flex:1"></span><a href="/api/traffic/pcap" download="rustylab.pcap">Download pcap</a></div>
 <div class="err" id="terr"></div>
 <div class="warn" id="toffload" hidden>Flow offloading is on: the router passes much traffic around the capture, so packets and byte counts are missing.</div>
 <p class="muted">Captures contain other people's traffic. Tell the people who use your network. A capture stops by itself after 10 minutes.</p>
 <div class="tabs" role="tablist"><button data-tab="packets">Packets</button><button data-tab="connections">Connections</button><button data-tab="statistics">Statistics</button></div>
 <div id="tab-packets">
  <div class="bar"><input type="search" id="filter" placeholder="Filter, e.g. dns or port 443" maxlength="200" aria-label="Display filter"><span class="err" id="ferr"></span></div>
  <div class="scroll" id="pscroll"><table><thead><tr><th>No.</th><th>Time</th><th>Source</th><th>Destination</th><th>Protocol</th><th>Length</th><th>Info</th></tr></thead><tbody id="plist"></tbody></table></div>
  <div class="detail" id="detail" hidden><div id="tree"></div><div><pre id="hex"></pre></div></div>
 </div>
 <div id="tab-connections"><p class="muted" id="csource"></p><div id="groups"></div></div>
 <div id="tab-statistics"><h3>Protocols</h3><div id="sprotos"></div><h3>Top devices</h3><div id="sdevices"></div><h3>Most visited names</h3><div id="snames"></div></div>
</div>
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
function el(tag,text,cls){const e=document.createElement(tag);if(text!=null)e.textContent=text;if(cls)e.className=cls;return e}
function td(t,cls){return el("td",t==null?"—":t,cls)}
function speed(s){
  const o=$("spd"),n=$("spdnote"),b=$("spdgo"),num=(v,f)=>v==null?"–":f(v);
  b.disabled=!!s.running;b.textContent=s.running?"Testing…":s.result||s.error?"Run again":"Start test";
  if(s.running){o.textContent="Testing "+s.running.part+(s.running.mbps==null?"…":": "+rate(s.running.mbps))}
  else if(s.error){o.textContent="The test failed";n.textContent=s.error}
  else if(s.result){const r=s.result,d=document.createElement("span"),u=document.createElement("span");
    d.className="down";d.textContent="↓ "+num(r.down_mbps,rate);u.className="up";u.textContent=" ↑ "+num(r.up_mbps,rate)+" ";
    o.replaceChildren(d,u,num(r.latency_ms,v=>v.toFixed(1)+" ms"));n.textContent=r.problem||"Measured on this device."}
}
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

// ---- traffic. Everything here that came off the network goes in as text, never as markup.
const MAX_ROWS=1000;
let tab="packets",since=0,epoch=0,busy=false,picked=null;
const bytes=v=>v==null?"—":v>=1e9?(v/1e9).toFixed(2)+" GB":v>=1e6?(v/1e6).toFixed(1)+" MB":v>=1e3?(v/1e3).toFixed(1)+" KB":v+" B";
const updown=(u,d)=>{const s=el("span");s.append(el("span","↑ "+bytes(u),"up")," ",el("span","↓ "+bytes(d),"down"));return s};
// name and address when a lease has a name, otherwise just the address
const named=(n,ip)=>n?n+" ("+ip+")":ip;
const visible=()=>!$("traffic").hidden&&!document.hidden;
function resetList(){epoch++;since=0;picked=null;$("plist").replaceChildren();$("detail").hidden=true}
async function getJson(path){const r=await fetch(path);let j={};try{j=await r.json()}catch(e){}
  if(!r.ok){const e=new Error(j.error||"HTTP "+r.status);e.status=r.status;throw e}return j}
function presetBody(){const preset=$("tpreset").value;
  return preset==="device"||preset==="port"?{action:"start",preset,value:$("tvalue").value.trim()}:{action:"start",preset}}
const presetText=p=>!p||p.kind==="all"?"":p.kind==="dns"?" · only DNS":p.kind==="port"?" · only port "+p.value:" · only device "+p.value;
function presetChanged(){const k=$("tpreset").value,v=$("tvalue");v.hidden=k!=="device"&&k!=="port";v.value="";
  v.placeholder=k==="port"?"Port number":"IP or MAC address"}
async function act(action){
  try{const body=action==="start"?presetBody():{action};
    const r=await fetch("/api/traffic",{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify(body)});
    const j=await r.json();if(!j.ok)say("Failed: "+(j.error||r.status));else if(action==="clear")resetList()}catch(e){say("Failed: "+e)}
  poll();
}
function clock(us){const d=new Date(us/1000),p=(n,w)=>String(n).padStart(w||2,"0");
  return p(d.getHours())+":"+p(d.getMinutes())+":"+p(d.getSeconds())+"."+p(d.getMilliseconds(),3)}
function row(p){const tr=el("tr");tr.append(td(p.seq),td(clock(p.t_us)),td(named(p.src_name,p.src)),td(named(p.dst_name,p.dst)),td(p.proto),td(p.len),td(p.info));
  if(p.seq===picked)tr.className="sel";
  tr.onclick=()=>{for(const o of $("plist").querySelectorAll("tr.sel"))o.className="";tr.className="sel";show(p.seq)};return tr}
async function packets(){
  const mine=epoch,box=$("pscroll");
  for(let page=0;page<6;page++){
    const q=new URLSearchParams({since:since,limit:MAX_ROWS,filter:$("filter").value});
    let j;try{j=await getJson("/api/traffic/packets?"+q)}catch(e){if(mine===epoch&&e.status===400)$("ferr").textContent=e.message;return}
    if(mine!==epoch)return;
    $("ferr").textContent="";
    if(j.next<since){resetList();return}
    const bottom=box.scrollHeight-box.scrollTop-box.clientHeight<30,tb=$("plist"),full=j.packets.length===MAX_ROWS;
    for(const p of j.packets)tb.append(row(p));
    while(tb.childElementCount>MAX_ROWS)tb.firstChild.remove();
    if(bottom&&j.packets.length)box.scrollTop=box.scrollHeight;
    since=j.next;
    if(!full)return;
  }
}
async function show(seq){
  picked=seq;let j;
  try{j=await getJson("/api/traffic/packet?seq="+seq)}catch(e){say(e.message);return}
  if(picked!==seq)return;
  const hex=$("hex"),spans=[];hex.replaceChildren();
  for(let i=0;i*2<j.hex.length;i++){
    if(i%16===0){if(i)hex.append("\n");hex.append(el("span",i.toString(16).padStart(4,"0")+"  ","muted"))}
    const s=el("span",j.hex.substr(i*2,2));spans.push(s);hex.append(s," ");
  }
  const mark=([a,b])=>spans.forEach((s,i)=>s.className=i>=a&&i<b?"hl":"");
  const tree=$("tree");tree.replaceChildren();
  for(const l of j.layers){const d=el("details"),head=el("summary",l.name);d.open=true;head.onclick=()=>mark(l.range);d.append(head);
    for(const f of l.fields){const line=el("div",f.name+": "+f.value,"field");line.onclick=()=>mark(f.range);d.append(line)}
    tree.append(d)}
  $("detail").hidden=false;
}
function table(heads,rows){const t=el("table"),h=el("tr"),b=el("tbody"),th=el("thead");
  for(const x of heads)h.append(el("th",x));th.append(h);
  for(const r of rows){const tr=el("tr");for(const c of r){if(c instanceof Node){const d=el("td");d.append(c);tr.append(d)}else tr.append(td(c))}b.append(tr)}
  t.append(th,b);return t}
function connections(j){
  $("csource").textContent=j.source==="capture"?"From the captured packets.":"From the router's connection table. Start a capture to see names and protocols.";
  const box=$("groups");box.replaceChildren();
  if(!j.flows.length){box.append(el("p","No connections to show.","muted"));return}
  for(const d of j.devices){
    const g=el("div",null,"group"),h=el("h3",(d.hostname?d.hostname+" · ":"")+d.ip+" · "+d.flows+" connections ");h.append(updown(d.up,d.down));
    const rows=j.flows.filter(f=>f.local===d.ip).map(f=>[f.name||f.remote,f.remote_port||null,f.proto==="Other"?f.transport:f.proto,f.state||null,
      el("span","↑ "+bytes(f.up),"up"),el("span","↓ "+bytes(f.down),"down"),f.packets]);
    g.append(h,table(["Host","Port","Protocol","State","Upload","Download","Packets"],rows));box.append(g)}
}
function fill(id,heads,rows,empty){$(id).replaceChildren(rows.length?table(heads,rows):el("p",empty,"muted"))}
function statistics(j){
  const total=j.protocols.reduce((a,p)=>a+p.bytes,0);
  fill("sprotos",["Protocol","Packets","Bytes","Share"],j.protocols.map(p=>{const pc=total?p.bytes/total*100:0,w=el("div"),bar=el("div",null,"share");
    bar.style.width=Math.max(1,pc)+"px";w.append(el("span",pc.toFixed(1)+" %"),bar);return[p.proto,p.packets,bytes(p.bytes),w]}),"Protocol shares need a capture.");
  fill("sdevices",["Device","Connections","Traffic"],j.devices.slice(0,10).map(d=>[d.hostname||d.ip,d.flows,updown(d.up,d.down)]),"No devices seen.");
  const names=new Map();for(const d of j.devices)for(const n of d.names)names.set(n.name,(names.get(n.name)||0)+n.bytes);
  fill("snames",["Name","Bytes"],[...names].sort((a,b)=>b[1]-a[1]).slice(0,15).map(([n,b])=>[n,bytes(b)]),"No names seen yet.");
}
async function poll(){
  if(busy||!visible())return;busy=true;
  try{
    const s=await getJson("/api/traffic/status");
    $("tstate").textContent=(s.running?"Capturing on "+s.iface:"Stopped")+presetText(s.preset)+" · "+s.count+" packets"+(s.dropped?" · "+s.dropped+" older ones discarded":"");
    $("terr").textContent=s.error||"";$("toffload").hidden=s.offload!==true;$("tstart").disabled=s.running;$("tstop").disabled=!s.running;$("tpreset").disabled=$("tvalue").disabled=s.running;
    if(tab==="packets"){if(!s.count&&$("plist").childElementCount)resetList();await packets()}
    else{const j=await getJson("/api/traffic/flows");tab==="connections"?connections(j):statistics(j)}
  }catch(e){$("terr").textContent="Cannot reach the router: "+e.message}
  finally{busy=false}
}
function pickTab(t){tab=t;for(const b of document.querySelectorAll(".tabs button")){const on=b.dataset.tab===t;b.setAttribute("aria-selected",on);$("tab-"+b.dataset.tab).hidden=!on}poll()}
function route(){const t=location.hash==="#traffic";$("traffic").hidden=!t;$("overview").hidden=t;
  $("nav-traffic").setAttribute("aria-selected",t);$("nav-overview").setAttribute("aria-selected",!t);if(t)poll();else load()}
$("nav-traffic").onclick=()=>location.hash="traffic";$("nav-overview").onclick=()=>location.hash="";
for(const b of document.querySelectorAll(".tabs button"))b.onclick=()=>pickTab(b.dataset.tab);
$("tpreset").onchange=presetChanged;$("tstart").onclick=()=>act("start");$("tstop").onclick=()=>act("stop");$("tclear").onclick=()=>act("clear");
let typing;$("filter").oninput=()=>{clearTimeout(typing);typing=setTimeout(()=>{resetList();poll()},300)};
addEventListener("hashchange",route);pickTab("packets");route();setInterval(poll,1000);
</script></body></html>
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traffic::capture::fake::{header, record, udp_frame, wait_for, FakeSource};
    use std::sync::Mutex as M;

    struct Rec(Arc<M<Vec<String>>>);
    impl Runner for Rec {
        fn run(&self, cmd: &str, args: &[&str]) -> Result<String, String> {
            self.0.lock().unwrap().push(format!("{cmd} {}", args.join(" ")));
            match (cmd, args.first().copied()) {
                ("docker", Some("ps")) => Ok("web|nginx|running|0.0.0.0:8080->80/tcp|Up 2 hours\n".into()),
                ("uci", Some("show")) => Ok("firewall.cfg1=defaults\nfirewall.cfg1.flow_offloading='1'\nfirewall.rustylab_pause_024CAB00000A=rule\nfirewall.rustylab_pause_024CAB00000A.name='x'\n".into()),
                ("ip", Some("-6")) => Ok("4: br-lan    inet6 2001:db8:1:10::1/60 scope global dynamic\n".into()),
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

    fn host(tag: &str, runner: Box<dyn Runner>, source: FakeSource) -> Host {
        Host { root: fixture(tag), wan: "eth0".into(), lan: "br-lan".into(), capture: Arc::new(source), runner }
    }

    fn up(tag: &str, password: &str) -> (SocketAddr, Arc<Shared>, Arc<M<Vec<String>>>) {
        let log = Arc::new(M::new(Vec::new()));
        let (a, s) = start(host(tag, Box::new(Rec(log.clone())), Default::default()), password.into(), "127.0.0.1:0").unwrap();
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
        let host = host("np", Box::new(SysRunner), Default::default());
        assert!(start(host, String::new(), "0.0.0.0:0").err().unwrap().contains("password"));
    }

    #[test]
    fn serves_status_and_requires_the_password() {
        let (addr, sh, _) = up("status", "pw");
        let url = format!("http://{addr}/api/status");
        let e = crate::http::get(&url).call().unwrap_err();
        assert!(matches!(e, crate::http::Error::Status(401, _)));
        let v: Value = crate::http::get(&url).set("Authorization", &auth("pw")).call().unwrap().into_json().unwrap();
        assert_eq!(v["hostname"], "mockbox");
        assert_eq!(v["model"], "Test Router");
        assert_eq!(v["uptime_s"], 3650);
        assert_eq!(v["temp_c"], 48.0);
        assert_eq!(v["wan_ip"], "203.0.113.9");
        assert_eq!(v["leases"][0]["hostname"], "studio-mac");
        assert_eq!(v["leases"][0]["paused"], true);
        assert_eq!(v["containers"][0]["name"], "web");
        let page = crate::http::get(&format!("http://{addr}/")).set("Authorization", &auth("pw")).call().unwrap().into_string().unwrap();
        assert!(page.contains("RustyLab OS"));
        assert!(sh.status.lock().unwrap().hist.len() >= 1);
    }

    #[test]
    fn commands_are_validated_and_run_without_a_shell() {
        let (addr, _, log) = up("cmd", "pw");
        let post = |path: &str, body: Value, json: bool| {
            let mut r = crate::http::post(&format!("http://{addr}{path}")).set("Authorization", &auth("pw"));
            r = r.set("Content-Type", if json { "application/json" } else { "text/plain" });
            r.send_string(&body.to_string())
        };
        // not JSON: refused, nothing runs
        assert!(matches!(post("/api/action", json!({"name": "reboot"}), false).unwrap_err(), crate::http::Error::Status(415, _)));
        assert!(!log.lock().unwrap().iter().any(|l| l.starts_with("reboot")));
        // bad input
        assert!(matches!(post("/api/pause", json!({"mac": "x; reboot", "pause": true}), true).unwrap_err(), crate::http::Error::Status(400, _)));
        assert!(matches!(post("/api/docker", json!({"name": "a;b", "action": "stop"}), true).unwrap_err(), crate::http::Error::Status(400, _)));
        assert!(matches!(post("/api/docker", json!({"name": "web", "action": "rm"}), true).unwrap_err(), crate::http::Error::Status(400, _)));
        assert!(matches!(post("/api/action", json!({"name": "format-disk"}), true).unwrap_err(), crate::http::Error::Status(400, _)));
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
        let post = |pw: &str| crate::http::post(&format!("http://{addr}/api/speedtest")).set("Authorization", &auth(pw)).send_json(json!({}));
        assert!(matches!(post("nope").unwrap_err(), crate::http::Error::Status(401, _)));
        assert!(sh.status_json()["speedtest"]["running"].is_null());
        assert!(post("pw").is_ok());
        assert!(matches!(post("pw").unwrap_err(), crate::http::Error::Status(400, _)));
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

    fn get(addr: SocketAddr, path: &str) -> Result<crate::http::Response, Box<crate::http::Error>> {
        crate::http::get(&format!("http://{addr}{path}")).set("Authorization", &auth("pw")).call().map_err(Box::new)
    }

    fn get_json(addr: SocketAddr, path: &str) -> Value {
        get(addr, path).unwrap().into_json().unwrap()
    }

    fn get_code(addr: SocketAddr, path: &str) -> u16 {
        match get(addr, path) {
            Ok(r) => r.status(),
            Err(e) => match *e {
                crate::http::Error::Status(c, _) => c,
                e => panic!("{path}: {e}"),
            },
        }
    }

    fn traffic_post(addr: SocketAddr, action: &str) -> Result<crate::http::Response, Box<crate::http::Error>> {
        crate::http::post(&format!("http://{addr}/api/traffic"))
            .set("Authorization", &auth("pw"))
            .send_json(json!({"action": action}))
            .map_err(Box::new)
    }

    /// An agent whose capture reads `n` UDP packets with source ports 1000, 1001, ...
    fn up_traffic(tag: &str, n: u16) -> (SocketAddr, Arc<Shared>, Arc<M<Vec<String>>>) {
        let mut first = header();
        for i in 0..n {
            first.extend(record(100 + i as u32, &udp_frame(1000 + i)));
        }
        let log = Arc::new(M::new(Vec::new()));
        let source = FakeSource { first, ..Default::default() };
        let (a, s) = start(host(tag, Box::new(Rec(log.clone())), source), "pw".into(), "127.0.0.1:0").unwrap();
        (a, s, log)
    }

    #[test]
    fn capture_from_start_to_download() {
        let (addr, sh, log) = up_traffic("traffic", 5);
        let st = get_json(addr, "/api/traffic/status");
        assert_eq!((&st["running"], &st["iface"], &st["count"], &st["error"]), (&json!(false), &json!("br-lan"), &json!(0), &Value::Null));
        // a traffic command runs nothing on the router
        let commands = |log: &M<Vec<String>>| log.lock().unwrap().iter().filter(|l| l.starts_with("uci") || l.starts_with("docker")).count();
        let before = commands(&log);
        let ok: Value = traffic_post(addr, "start").unwrap().into_json().unwrap();
        assert_eq!(ok["ok"], true);
        assert_eq!(commands(&log), before);
        assert!(wait_for(|| sh.store().packets().len() == 5), "packets did not arrive");
        assert_eq!(get_json(addr, "/api/traffic/status")["running"], true);

        let all = get_json(addr, "/api/traffic/packets");
        let list = all["packets"].as_array().unwrap();
        assert_eq!(list.len(), 5);
        assert_eq!(all["next"], list[4]["seq"].as_u64().unwrap() + 1);
        for k in ["seq", "t_us", "len", "src", "dst", "proto", "info"] {
            assert!(!list[0][k].is_null(), "{k}");
        }
        assert_eq!(list[0]["src"], "10.0.0.10");
        // paging: no gaps, no repeats
        let mut seen = Vec::new();
        let mut since = 0;
        loop {
            let page = get_json(addr, &format!("/api/traffic/packets?since={since}&limit=2"));
            let got = page["packets"].as_array().unwrap();
            if got.is_empty() {
                break;
            }
            seen.extend(got.iter().map(|p| p["seq"].as_u64().unwrap()));
            since = page["next"].as_u64().unwrap();
        }
        assert_eq!(seen, list.iter().map(|p| p["seq"].as_u64().unwrap()).collect::<Vec<_>>());
        // a percent-encoded filter
        let f = get_json(addr, "/api/traffic/packets?filter=port%201002&limit=1");
        assert_eq!(f["packets"].as_array().unwrap().len(), 1, "{f}");

        let one = get_json(addr, &format!("/api/traffic/packet?seq={}", seen[0]));
        assert_eq!(one["hex"], hex(&udp_frame(1000)));
        assert!(!one["layers"].as_array().unwrap().is_empty());
        assert_eq!(get_code(addr, "/api/traffic/packet?seq=999999"), 404);

        let r = get(addr, "/api/traffic/pcap").unwrap();
        assert_eq!(r.header("X-Next-Seq").unwrap(), since.to_string());
        let mut bytes = Vec::new();
        r.into_reader().read_to_end(&mut bytes).unwrap();
        let back = pcap::from_bytes(&bytes, 100).unwrap();
        assert_eq!(back.len(), 5);
        assert_eq!(back[4].data, udp_frame(1004));
        let r = get(addr, &format!("/api/traffic/pcap?since={}&limit=2", seen[1])).unwrap();
        assert_eq!(r.header("X-Next-Seq").unwrap(), seen[3].to_string());

        let flows = get_json(addr, "/api/traffic/flows");
        assert_eq!(flows["source"], "capture");
        assert!(!flows["flows"].as_array().unwrap().is_empty());
        assert!(!flows["devices"].as_array().unwrap().is_empty());
        assert!(!flows["protocols"].as_array().unwrap().is_empty());

        traffic_post(addr, "stop").unwrap();
        assert_eq!(get_json(addr, "/api/traffic/status")["running"], false);
        traffic_post(addr, "clear").unwrap();
        assert_eq!(get_json(addr, "/api/traffic/status")["count"], 0);
    }

    #[test]
    fn connections_come_from_the_kernel_table_without_a_capture() {
        let (addr, sh, _) = up_traffic("conntrack", 0);
        std::fs::create_dir_all(sh.host.root.join("proc/net")).unwrap();
        std::fs::write(
            sh.host.root.join("proc/net/nf_conntrack"),
            "ipv4     2 tcp      6 431999 ESTABLISHED src=192.168.1.10 dst=192.0.2.7 sport=50000 dport=443 src=192.0.2.7 dst=203.0.113.9 sport=443 dport=50000 [ASSURED] mark=0 use=1\n",
        )
        .unwrap();
        let v = get_json(addr, "/api/traffic/flows");
        assert_eq!(v["source"], "conntrack");
        assert_eq!(v["flows"][0]["remote"], "192.0.2.7");
        assert!(v["flows"][0]["up"].is_null() && v["flows"][0]["down"].is_null(), "not measured is null, not zero: {v}");
    }

    #[test]
    fn public_ipv6_of_the_lan_counts_as_home() {
        let (addr, sh, _) = up_traffic("lan6", 0);
        assert_eq!(get_json(addr, "/api/traffic/status")["home6"], json!(["2001:db8:1:10::"]));
        std::fs::create_dir_all(sh.host.root.join("proc/net")).unwrap();
        std::fs::write(
            sh.host.root.join("proc/net/nf_conntrack"),
            "ipv6 10 tcp 6 10 ESTABLISHED src=2001:db8:1:10::20 dst=2001:db8:ffff::7 sport=50000 dport=443 src=2001:db8:ffff::7 dst=2001:db8:1:10::20 sport=443 dport=50000 use=1\n",
        )
        .unwrap();
        assert_eq!(get_json(addr, "/api/traffic/flows")["flows"][0]["local"], "2001:db8:1:10::20");
    }

    #[test]
    fn devices_are_named_from_the_dhcp_leases() {
        let (addr, sh, _) = up_traffic("names", 0);
        sh.status.lock().unwrap().leases = openwrt::parse_leases("1 02:4c:ab:00:00:0a 10.0.0.10 studio-mac *\n1 02:4c:ab:00:00:0b 192.0.2.53 * *\n");
        sh.store().push(traffic::RawPacket { ts_us: 1, orig_len: 46, data: udp_frame(1000) });
        let p = &get_json(addr, "/api/traffic/packets")["packets"][0];
        assert_eq!((&p["src_name"], &p["dst_name"]), (&json!("studio-mac"), &Value::Null));
        let v = get_json(addr, "/api/traffic/flows");
        assert_eq!(v["devices"][0]["hostname"], "studio-mac");
        assert_eq!(v["flows"][0]["hostname"], "studio-mac");
    }

    #[test]
    fn a_reader_that_fell_behind_is_told_how_much_it_missed() {
        let (addr, sh, _) = up_traffic("missed", 0);
        let push = |n| (0..n).for_each(|_| { sh.store().push(traffic::RawPacket { ts_us: 1, orig_len: 46, data: udp_frame(1) }); });
        let missed = |since: u64| get(addr, &format!("/api/traffic/pcap?since={since}")).unwrap().header("X-Missed").unwrap().to_string();
        *sh.store() = flows::Store::new(3, 1 << 20);
        push(2);
        assert_eq!((missed(0), missed(3)), ("0".into(), "0".into()));
        push(5); // 1..=7, of which 5, 6 and 7 are kept
        assert_eq!((missed(0), missed(3), missed(6)), ("0".into(), "2".into(), "0".into()));
        sh.traffic.clear();
        assert_eq!(missed(3), "0");
    }

    #[test]
    fn flow_offloading_is_reported_or_unknown() {
        let (addr, _, _) = up_traffic("offload", 0);
        assert_eq!(get_json(addr, "/api/traffic/status")["offload"], true);
        struct Broken;
        impl Runner for Broken {
            fn run(&self, _: &str, _: &[&str]) -> Result<String, String> {
                Err("no".into())
            }
        }
        let (addr, _) = start(host("offload-unknown", Box::new(Broken), Default::default()), "pw".into(), "127.0.0.1:0").unwrap();
        assert_eq!(get_json(addr, "/api/traffic/status")["offload"], Value::Null);
    }

    #[test]
    fn status_does_not_block_a_busy_capture() {
        let source = FakeSource { first: header(), ..Default::default() };
        let feed = source.feed.clone();
        let (addr, sh) = start(host("busy", Box::new(Rec(Default::default())), source), "pw".into(), "127.0.0.1:0").unwrap();
        traffic_post(addr, "start").unwrap();
        let tx = feed.lock().unwrap().clone().expect("running");
        let writer = std::thread::spawn(move || (0..20_000).for_each(|i| { let _ = tx.send(record(i, &udp_frame(1))); }));
        let shared = sh.clone();
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            while shared.store().next_seq() <= 20_000 {
                shared.traffic_status();
            }
            let _ = done.send(());
        });
        assert!(finished.recv_timeout(Duration::from_secs(30)).is_ok(), "status and the capture block each other");
        writer.join().unwrap();
    }

    #[test]
    fn traffic_needs_the_password() {
        let (addr, sh, _) = up_traffic("traffic-auth", 0);
        for p in ["status", "packets", "packet?seq=1", "pcap", "flows"] {
            let e = crate::http::get(&format!("http://{addr}/api/traffic/{p}")).call().unwrap_err();
            assert!(matches!(e, crate::http::Error::Status(401, _)), "{p}");
        }
        for pw in [None, Some("wrong")] {
            let mut r = crate::http::post(&format!("http://{addr}/api/traffic"));
            if let Some(pw) = pw {
                r = r.set("Authorization", &auth(pw));
            }
            assert!(matches!(r.send_json(json!({"action": "start"})).unwrap_err(), crate::http::Error::Status(401, _)));
        }
        assert!(!sh.traffic.running());
    }

    #[test]
    fn bad_traffic_input_is_refused_and_the_agent_lives_on() {
        let (addr, sh, _) = up_traffic("traffic-bad", 0);
        for p in [
            "packets?since=%",
            "packets?since=%2",
            "packets?filter=%é",
            "packets?filter=%ff",
            "packets?since=99999999999999999999999",
            "packets?since=-1",
            "packets?limit=many",
            "packet",
            "packet?seq=x",
            "pcap?since=x",
        ] {
            assert_eq!(get_code(addr, &format!("/api/traffic/{p}")), 400, "{p}");
        }
        assert_eq!(get_code(addr, &format!("/api/traffic/packets?filter={}", "a".repeat(600))), 400);
        assert_eq!(get_code(addr, "/api/traffic/nothing"), 404);
        // not JSON: refused
        let e = crate::http::post(&format!("http://{addr}/api/traffic"))
            .set("Authorization", &auth("pw"))
            .set("Content-Type", "text/plain")
            .send_string(r#"{"action":"start"}"#)
            .unwrap_err();
        assert!(matches!(e, crate::http::Error::Status(415, _)));
        assert!(matches!(*traffic_post(addr, "eval").unwrap_err(), crate::http::Error::Status(400, _)));
        assert!(!sh.traffic.running());
        assert_eq!(get_code(addr, "/api/traffic/status"), 200);
    }

    #[test]
    fn presets_reach_the_capture_and_bad_ones_start_nothing() {
        let source = FakeSource { first: header(), ..Default::default() };
        let presets = source.presets.clone();
        let (addr, sh) = start(host("preset", Box::new(Rec(Default::default())), source), "pw".into(), "127.0.0.1:0").unwrap();
        let post = |body: Value| crate::http::post(&format!("http://{addr}/api/traffic")).set("Authorization", &auth("pw")).send_json(body);
        for bad in [
            json!({"action": "start", "preset": "tcp"}),
            json!({"action": "start", "preset": 1}),
            json!({"action": "start", "preset": null}),
            json!({"action": "start", "presett": "dns"}),
            json!({"action": "start", "value": "80"}),
            json!({"action": "start", "preset": "port", "value": 80}),
            json!({"action": "start", "preset": "port", "value": addr.port().to_string()}),
            json!({"action": "start", "preset": "device", "value": "192.0.2.1 or port 22"}),
        ] {
            let e = post(bad.clone()).unwrap_err();
            assert!(matches!(e, crate::http::Error::Status(400, _)), "{bad}");
        }
        assert!(presets.lock().unwrap().is_empty() && !sh.traffic.running());
        assert!(post(json!({"action": "start", "preset": "port", "value": "53"})).is_ok());
        assert_eq!(*presets.lock().unwrap(), vec![capture::Preset::Port(53)]);
        assert_eq!(get_json(addr, "/api/traffic/status")["preset"], json!({"kind": "port", "value": "53"}));
        assert!(post(json!({"action": "start"})).is_err(), "running with another preset");
    }

    #[test]
    fn a_failed_start_says_why() {
        let mut h = host("traffic-fail", Box::new(Rec(Default::default())), Default::default());
        h.capture = Arc::new(capture::Tcpdump { program: "/nonexistent/tcpdump".into() });
        let (addr, _) = start(h, "pw".into(), "127.0.0.1:0").unwrap();
        let crate::http::Error::Status(400, r) = *traffic_post(addr, "start").unwrap_err() else { panic!("expected 400") };
        let v: Value = r.into_json().unwrap();
        assert!(v["error"].as_str().unwrap().contains("tcpdump"));
        let st = get_json(addr, "/api/traffic/status");
        assert_eq!(st["running"], false);
        assert!(st["error"].as_str().unwrap().contains("tcpdump"));
    }

    #[test]
    fn query_decoding() {
        assert_eq!(percent_decode("dns+or%20port%20443").as_deref(), Some("dns or port 443"));
        assert_eq!(percent_decode("%C3%A9").as_deref(), Some("é"));
        for bad in ["%", "%2", "%zz", "%ff"] {
            assert_eq!(percent_decode(bad), None, "{bad}");
        }
    }
}
