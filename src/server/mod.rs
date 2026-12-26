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
//!
//! `host` reads and changes the machine, `status` and `traffic_api` answer the main requests,
//! `api` holds one file per further group of requests, `web` the files of the page.

mod api;
mod cli;
mod host;
mod http;
mod status;
mod traffic_api;
mod web;

#[cfg(test)]
mod testkit;
#[cfg(test)]
mod tests;

pub use cli::{cli_main, wants_cli};
#[cfg(test)]
pub use host::Runner;
pub use host::{Host, SysRunner};
pub use http::b64_encode;

use crate::speedtest;
use crate::traffic::capture;
use http::{authorized, read_request, respond};
use serde_json::{json, Value};
use status::{Speed, Status};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Shared {
    pub speed: Mutex<Speed>,
    pub host: Host,
    pub password: String,
    pub status: Mutex<Status>,
    pub traffic: capture::Capture,
    api: api::State,
}

fn handle(stream: TcpStream, sh: Arc<Shared>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let Some(req) = read_request(&stream) else { return respond(&stream, 400, "text/plain", b"bad request", "") };
    if !authorized(req.auth.as_deref(), &sh.password) {
        return respond(&stream, 401, "text/plain", b"password required", "WWW-Authenticate: Basic realm=\"RustyLab OS\", charset=\"UTF-8\"\r\n");
    }
    let (path, query) = req.path.split_once('?').unwrap_or((&req.path, ""));
    match (req.method.as_str(), path) {
        ("GET", "/api/status") => respond(&stream, 200, "application/json", sh.status_json().to_string().as_bytes(), ""),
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
                p => api::post(&sh, p, &body).unwrap_or_else(|| Err("unknown request".into())),
            };
            let (code, out) = match result {
                Ok(()) => (200, json!({"ok": true})),
                Err(e) => (400, json!({"ok": false, "error": e})),
            };
            // also after a failure: part of it may have been done
            sh.api.changed();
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
    let sh = Arc::new(Shared { speed: Mutex::new(Speed { url: speedtest::base_url(), plan: speedtest::Plan::default(), running: None, last: None }), host, password, status: Mutex::new(Status::default()), traffic, api: Default::default() });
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
