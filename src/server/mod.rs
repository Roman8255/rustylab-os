//! Router agent: `rustylab-os --serve`.
//!
//! Runs on the OpenWrt router itself (or any Linux box, or a Mac for a try-out), reads the
//! system's own files and commands, and serves a small web console plus a JSON API.
//! No window code is needed, so it builds small and static (see `docker/router.Dockerfile`).
//!
//! Safety: it only listens on the loopback address unless you give it a password; the
//! password is checked on every request; commands only accept strictly validated input and
//! are started without a shell; POSTs must be JSON, which browsers will not send
//! cross-site without a permission check that this server never grants, and a POST from
//! another Origin is refused. Without a password only requests to this machine's own loopback
//! names are answered. Packet capture is off until someone starts it, and its interface comes
//! from the command line only.
//!
//! The router build ends when any thread panics: no `println!`, no `std::thread::spawn` here
//! (both panic when the system says no), see `host::log_line` and `thread::Builder`.
//!
//! `host` reads and changes the machine, `status` and `traffic_api` answer the main requests,
//! `api` holds one file per further group of requests, `web` the files of the light page and
//! `console` those of the window app for the browser.

mod api;
mod cli;
mod console;
mod history;
mod host;
mod http;
mod metrics;
pub(crate) mod safety;
mod status;
mod wan;
mod traffic_api;
mod web;

#[cfg(test)]
pub(crate) mod testkit;
#[cfg(test)]
mod tests;

pub use cli::{cli_main, wants_cli};
#[cfg(test)]
pub use host::Runner;
pub use host::{Host, SysRunner};
pub use http::b64_encode;

use crate::speedtest;
use crate::traffic::capture;
use http::{is_loopback_name, read_request, respond, same_origin, turn_away, Guard, Slots, Verdict};
use serde_json::{json, Value};
use status::{Speed, Status};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct Shared {
    pub speed: Mutex<Speed>,
    pub host: Host,
    pub password: String,
    pub status: Mutex<Status>,
    pub traffic: capture::Capture,
    api: api::State,
    history: Mutex<history::Log>,
    wan: Mutex<wan::Wan>,
    /// Uptime at our start and the id of this start of the router, for the history.
    booted: (Option<f64>, String),
    guard: Mutex<Guard>,
    began: Instant,
}

impl Shared {
    /// `port` is our own: capture leaves it out.
    fn new(host: Host, password: String, port: u16) -> Shared {
        let traffic = capture::Capture::new(host.capture.clone(), &host.lan, port, capture::MAX_RUN);
        // A router's memory is small: its buffer is bounded, a sixteenth of what is free.
        let budget = capture_budget(host.read("/proc/meminfo").as_deref().unwrap_or(""));
        *traffic.store.lock().unwrap_or_else(|e| e.into_inner()) = crate::traffic::flows::Store::new(budget / 1024, budget);
        let speed = Mutex::new(Speed { url: speedtest::base_url(), plan: speedtest::Plan::default(), running: None, last: None });
        let uptime = host.read("/proc/uptime").and_then(|t| t.split_whitespace().next()?.parse::<f64>().ok()).filter(|u| *u >= 0.0);
        let boot = host.read("/proc/sys/kernel/random/boot_id").unwrap_or_default().trim().to_string();
        let history = uptime.map(|now| history::load(&host, now, &boot)).unwrap_or_default();
        let wan = uptime.map(|now| wan::Wan::load(&host, now, &boot)).unwrap_or_default();
        Shared { wan: Mutex::new(wan), speed, host, password, status: Mutex::default(), traffic, guard: Mutex::default(), api: Default::default(), history: Mutex::new(history), booted: (uptime, boot), began: Instant::now() }
    }
}

/// Bytes of captured packets the agent keeps until they are fetched.
fn capture_budget(meminfo: &str) -> usize {
    (host::parse_meminfo(meminfo).1.unwrap_or(128 << 20) / 16).clamp(8 << 20, 64 << 20) as usize
}

fn refuse(stream: &TcpStream, code: u16, error: &str, extra: &str) {
    respond(stream, code, "application/json", json!({"ok": false, "error": error}).to_string().as_bytes(), extra);
}

fn handle(stream: TcpStream, from: IpAddr, sh: Arc<Shared>) {
    let Some((mut req, mut rest)) = read_request(&stream, http::READ_TIME) else { return respond(&stream, 400, "text/plain", b"bad request", "") };
    if sh.password.is_empty() && !is_loopback_name(req.host.as_deref()) {
        return refuse(&stream, 403, "without a password only http://localhost and http://127.0.0.1 are answered", "");
    }
    // assistants come with a token of their own, which opens nothing else
    if req.method == "POST" && req.path == "/mcp" {
        return api::ai::mcp(&stream, &req, &sh, from);
    }
    let (verdict, slowed) = sh.guard.lock().unwrap().check(from, req.auth.as_deref(), &sh.password, Instant::now());
    if slowed {
        host::log_line(&format!("several wrong passwords from {from}, slowing it down"));
    }
    match verdict {
        Verdict::Right => {}
        Verdict::Wrong => {
            respond(&stream, 401, "text/plain", b"password required", "WWW-Authenticate: Basic realm=\"RustyLab OS\", charset=\"UTF-8\"\r\n");
            // a long body that was not read would take the answer with it
            if req.binary || req.len > 8192 {
                http::swallow(&stream);
            }
            return;
        }
        Verdict::Wait(s) => return refuse(&stream, 429, &format!("too many wrong passwords, try again in {s} s"), &format!("Retry-After: {s}\r\n")),
    }
    // long bodies only now, and only for the requests that have lists of names
    let sink = req.method == "POST" && req.path.split('?').next() == Some(http::LAN_UP) && req.len > 8192 && req.len <= http::LAN_UP_MAX;
    let read = if sink { req.binary || rest.discard(req.len) } else { req.binary || ((req.len <= 8192 || req.path.starts_with("/api/files/")) && rest.body(&mut req)) };
    if !read {
        refuse(&stream, 400, "bad request", "");
        return http::swallow(&stream);
    }
    let (path, query) = req.path.split_once('?').unwrap_or((&req.path, ""));
    match (req.method.as_str(), path) {
        ("GET" | "HEAD", "/api/files/raw") => api::download(&sh, &stream, query, req.range.as_deref(), req.method == "HEAD"),
        ("POST", "/api/files/upload") => {
            if !same_origin(req.origin.as_deref(), req.host.as_deref()) || !req.binary {
                refuse(&stream, 403, "this request comes from another web page", "");
                return http::swallow(&stream);
            }
            match api::upload(&sh, query, &mut rest.upload(req.len), req.len) {
                Ok(()) => respond(&stream, 200, "application/json", br#"{"ok":true}"#, ""),
                Err((code, e)) => {
                    refuse(&stream, code, &e, "");
                    http::swallow(&stream);
                }
            }
        }
        ("GET", p) if console::file(&sh.host, p).is_some_and(|f| f.send(&stream, query)) => {}
        ("GET", "/api/snapshot") => respond(&stream, 200, "application/json", sh.snapshot_json(query != "conntrack=0").to_string().as_bytes(), ""),
        ("GET", "/api/status") => respond(&stream, 200, "application/json", sh.status_json().to_string().as_bytes(), ""),
        ("GET", "/api/history/wan") => respond(&stream, 200, "application/json", sh.wan_json(query).to_string().as_bytes(), ""),
        ("GET", "/api/history") => respond(&stream, 200, "application/json", sh.history_json().to_string().as_bytes(), ""),
        ("GET", p) if p.starts_with("/api/traffic/") => match sh.traffic_get(p, query) {
            Ok(r) => respond(&stream, 200, r.ctype, &r.body, &r.extra),
            Err((code, e)) => respond(&stream, code, "application/json", json!({"error": e}).to_string().as_bytes(), ""),
        },
        ("GET", p) => match (web::asset(p), api::get(&sh, p, query)) {
            (Some((ctype, text)), _) => respond(&stream, 200, ctype, text.as_bytes(), ""),
            (_, Some(Ok(r))) => respond(&stream, 200, r.ctype, &r.body, &r.extra),
            (_, Some(Err((code, e)))) => respond(&stream, code, "application/json", json!({"error": e}).to_string().as_bytes(), ""),
            (None, None) => respond(&stream, 404, "text/plain", b"not found", ""),
        },
        ("POST", p) if p.starts_with("/api/") => {
            if !same_origin(req.origin.as_deref(), req.host.as_deref()) {
                return refuse(&stream, 403, "this request comes from another web page", "");
            }
            if !req.json {
                return respond(&stream, 415, "application/json", br#"{"error":"send application/json"}"#, "");
            }
            let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            let s = |k: &str| body.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            // counted nowhere and nothing to read again: many of these come during one test
            if p == http::LAN_UP {
                return respond(&stream, 200, "application/json", br#"{"ok":true}"#, "");
            }
            // changes nothing on the router, and its answer is not just "ok"
            if p == "/api/confirm" {
                return match sh.api.tokens.issue(&s("op"), &s("target"), from, Instant::now()) {
                    Ok(v) => respond(&stream, 200, "application/json", v.to_string().as_bytes(), ""),
                    Err(e) => refuse(&stream, 400, &e, ""),
                };
            }
            let result = match p {
                "/api/pause" => sh.host.set_paused(&s("mac"), body.get("pause").and_then(|v| v.as_bool()).unwrap_or(true)),
                "/api/docker" => sh.host.docker(&s("name"), &s("action")).map(|()| None),
                "/api/speedtest" => sh.start_speed_test().map(|()| None),
                "/api/action" => sh.host.action(&s("name")).map(|()| None),
                "/api/traffic" => sh.traffic_action(&body).map(|()| None),
                "/api/tokens" => api::ai::change(&sh, &body),
                p => api::post(&sh, p, &body, from).unwrap_or_else(|| Err("unknown request".into())).map(|()| None),
            };
            let (code, mut out) = match result {
                Ok(None) => (200, json!({"ok": true})),
                Ok(Some(note)) => (200, json!({"ok": true, "note": note})),
                Err(e) => (400, json!({"ok": false, "error": e})),
            };
            // a change that waits to be kept is told with the answer of the request that made it
            if let Some(pending) = safety::status(&sh.host).filter(|_| code == 200) {
                out["pending"] = pending.json();
            }
            api::journal::audit(&sh, p, &body, from, code == 200);
            // also after a failure: part of it may have been done
            sh.api.changed();
            // Capture changes nothing on the router, so no costly re-read for it. A pause that
            // failed may still have been saved.
            if p != "/api/traffic" && (code == 200 || p == "/api/pause") {
                sh.refresh(true);
            }
            respond(&stream, code, "application/json", out.to_string().as_bytes(), "");
        }
        _ => respond(&stream, 404, "text/plain", b"not found", ""),
    }
}

fn background(work: impl FnOnce() + Send + 'static) -> Result<(), String> {
    std::thread::Builder::new().spawn(work).map(|_| ()).map_err(|e| format!("cannot start a thread: {e}"))
}

fn accept(listener: &TcpListener, sh: &Arc<Shared>) {
    let slots = Slots::default();
    loop {
        let Ok((stream, peer)) = listener.accept() else {
            // most likely out of file descriptors: asking again at once would only burn the CPU
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let Some(slot) = slots.take(peer.ip()) else {
            turn_away(stream);
            continue;
        };
        let sh = sh.clone();
        // when there is no room for a thread, the connection and its slot are simply dropped
        let _ = background(move || {
            let _slot = slot;
            handle(stream, peer.ip(), sh);
        });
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
    let sh = Arc::new(Shared::new(host, password, bound.port()));
    api::hardware::load(&sh);
    sh.sample();
    sh.refresh(true);
    let sampler = sh.clone();
    background(move || loop {
        std::thread::sleep(Duration::from_secs(1));
        sampler.sample();
        sampler.refresh(false);
    })?;
    // apart from the sampler, so that a slow command leaves no hole in the speed chart
    let slow = sh.clone();
    let recovering = sh.clone();
    // apart from the others: a reload takes long. A second line behind the guard.
    background(move || {
        safety::resume(&recovering.host);
        let mut said = String::new();
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let problem = match safety::recover(&recovering.host) {
                Err(e) if !matches!(e, safety::Error::Busy | safety::Error::Manual | safety::Error::Drift) => e.to_string(),
                _ => String::new(),
            };
            if problem != said && !problem.is_empty() {
                host::log_line(&format!("network recovery: {problem}"));
            }
            said = problem;
        }
    })?;
    background(move || loop {
        std::thread::sleep(Duration::from_secs(5));
        slow.refresh(true);
    })?;
    let disks = sh.clone();
    background(move || api::watch_disks(&disks))?;
    let containers = sh.clone();
    background(move || api::docker::watch(&containers))?;
    let ported = sh.clone();
    background(move || api::hardware::watch(&ported))?;
    let proxied = sh.clone();
    background(move || api::proxy::watch(&proxied))?;
    let piloted = sh.clone();
    background(move || api::autopilot::watch(&piloted))?;
    let devices = sh.clone();
    background(move || api::watch_devices(&devices))?;
    let blocking = sh.clone();
    background(move || api::watch_adblock(&blocking))?;
    let journal = sh.clone();
    background(move || api::journal::watch(&journal))?;
    let events = sh.clone();
    background(move || api::events::watch(&events))?;
    let measuring = sh.clone();
    background(move || measuring.measure_on())?;
    let shared = sh.clone();
    background(move || accept(&listener, &shared))?;
    Ok((bound, sh))
}

#[cfg(test)]
mod budget_tests {
    #[test]
    fn the_capture_buffer_follows_the_free_memory_within_bounds() {
        let b = |kb: u64| super::capture_budget(&format!("MemAvailable: {kb} kB"));
        assert_eq!((b(16 << 10), b(512 << 10), b(8 << 20)), (8 << 20, 32 << 20, 64 << 20));
        assert_eq!(super::capture_budget(""), 8 << 20);
    }
}
