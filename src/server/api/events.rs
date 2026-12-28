//! * `GET /api/gateway/wan-events`: the latest changes of the internet connection;
//! * `GET|POST /api/gateway/notify`, `POST /api/gateway/notify-test`: webhook and Telegram.
//!
//! Secrets are kept in a file of mode 600 and never leave the agent: they are not answered, not
//! put on a command line and not logged. The agent's own HTTP client has no TLS, so messages are
//! sent with the router's `curl`, which gets its settings from a private file.

use super::{lock, Answer};
use crate::server::http::Reply;
use crate::server::{Host, Shared};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::net::IpAddr;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const EVENTS: &str = "etc/rustylab/wan-events.jsonl";
const KEPT: usize = 200;
const CONFIG: &str = "etc/rustylab/notify.json";
pub(super) const KINDS: [&str; 3] = ["wan", "address", "device"];
const SILENCE: Duration = Duration::from_secs(300);
const EVERY: Duration = Duration::from_secs(30);
/// One writer of the two files at a time.
static FILES: Mutex<()> = Mutex::new(());

pub(super) fn get(sh: &Shared, path: &str) -> Option<Answer> {
    let v = match path {
        "/api/gateway/wan-events" => json!({"available": true, "events": events(&sh.host)}),
        "/api/gateway/notify" => status(&sh.host),
        _ => return None,
    };
    Some(Ok(Reply::json(v)))
}

pub(super) fn post(sh: &Shared, path: &str, body: &Value) -> Option<Result<(), String>> {
    match path {
        "/api/gateway/notify" => Some(save(&sh.host, body)),
        "/api/gateway/notify-test" => Some(send(&sh.host, &config(&sh.host), "Test notification")),
        _ => None,
    }
}

/// Newest first.
fn events(h: &Host) -> Vec<Value> {
    let text = h.try_read_bounded(&format!("/{EVENTS}"), 1 << 17).unwrap_or_default();
    text.lines().rev().filter_map(|l| serde_json::from_str(l).ok()).take(KEPT).collect()
}

fn private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let beside = path.with_extension("new");
    let _ = std::fs::remove_file(&beside);
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    open.open(&beside)?.write_all(bytes)?;
    std::fs::rename(beside, path)
}

fn record(h: &Host, kind: &str, detail: &str) {
    let _one = lock(&FILES);
    // a router without a clock says nothing rather than 1970
    let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs()).filter(|t| *t > 1_600_000_000);
    let mut lines: Vec<String> = h.try_read_bounded(&format!("/{EVENTS}"), 1 << 17).unwrap_or_default().lines().map(str::to_string).collect();
    lines.push(json!({"t": time, "kind": kind, "detail": detail}).to_string());
    let from = lines.len().saturating_sub(KEPT);
    let _ = private(&h.root.join(EVENTS), (lines[from..].join("\n") + "\n").as_bytes());
}

// ---- notifications

#[derive(Default, Clone)]
struct Config {
    enabled: bool,
    events: BTreeSet<String>,
    webhook: String,
    token: String,
    chat: String,
}

fn config(h: &Host) -> Config {
    let v: Value = h.read(&format!("/{CONFIG}")).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let events = match v["events"].as_array() {
        Some(a) => a.iter().filter_map(|e| e.as_str().map(str::to_string)).collect(),
        None => KINDS.map(String::from).into(),
    };
    Config { enabled: v["enabled"] == true, events, webhook: s("webhook"), token: s("token"), chat: s("chat") }
}

fn status(h: &Host) -> Value {
    let c = config(h);
    let curl = h.runner.run_limited("curl", &["--version"], Duration::from_secs(5), 1 << 14).is_ok();
    json!({"available": true, "enabled": c.enabled, "events": c.events, "webhookConfigured": !c.webhook.is_empty(), "telegramConfigured": !c.token.is_empty(), "sender": curl})
}

/// HTTPS to a host outside: no address of this machine or its networks.
pub(super) fn valid_webhook(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    if url.len() > 2048 || url.chars().any(|c| c.is_control() || c.is_whitespace() || c == '#') {
        return false;
    }
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    if authority.contains('@') {
        return false;
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.split(':').next().unwrap_or(""),
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if let Ok(ip) = host.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(a) => !(a.is_private() || a.is_loopback() || a.is_link_local() || a.is_unspecified() || a.is_multicast() || (a.octets()[0] == 100 && a.octets()[1] & 0xc0 == 64)),
            IpAddr::V6(a) => !(a.is_loopback() || a.is_unspecified() || a.is_multicast() || a.segments()[0] & 0xfe00 == 0xfc00 || a.segments()[0] & 0xffc0 == 0xfe80 || a.to_ipv4_mapped().is_some()),
        };
    }
    // a name of numbers only is an address written another way
    host.contains('.') && host.bytes().any(|b| b.is_ascii_alphabetic()) && !host.starts_with("0x") && ![".localhost", ".local", ".lan"].iter().any(|s| host.ends_with(s))
}

fn valid_token(s: &str) -> bool {
    s.len() <= 256 && s.split_once(':').is_some_and(|(a, b)| !a.is_empty() && a.bytes().all(|c| c.is_ascii_digit()) && !b.is_empty() && b.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'))
}

fn valid_chat(s: &str) -> bool {
    let number = s.strip_prefix('-').unwrap_or(s);
    s.len() <= 128 && (!number.is_empty() && number.bytes().all(|c| c.is_ascii_digit()) || s.strip_prefix('@').is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')))
}

/// A field that is left out keeps what was stored; an empty one removes it.
fn save(h: &Host, body: &Value) -> Result<(), String> {
    let _one = lock(&FILES);
    let mut c = config(h);
    if let Some(on) = body["enabled"].as_bool() {
        c.enabled = on;
    }
    if let Some(a) = body["events"].as_array() {
        c.events = a.iter().filter_map(Value::as_str).filter(|k| KINDS.contains(k)).map(str::to_string).collect();
    }
    for (key, field) in [("webhook", &mut c.webhook), ("token", &mut c.token), ("chat", &mut c.chat)] {
        if let Some(v) = body[key].as_str() {
            *field = v.trim().to_string();
        }
    }
    if !c.webhook.is_empty() && !valid_webhook(&c.webhook) {
        return Err("the webhook must be an https address outside your network".into());
    }
    if (!c.token.is_empty() || !c.chat.is_empty()) && !(valid_token(&c.token) && valid_chat(&c.chat)) {
        return Err("Telegram needs a bot token and a chat id".into());
    }
    let v = json!({"enabled": c.enabled, "events": c.events, "webhook": c.webhook, "token": c.token, "chat": c.chat});
    private(&h.root.join(CONFIG), v.to_string().as_bytes()).map_err(|_| "the settings could not be saved".into())
}

/// One POST with `curl`; the address and the text are in a private file, not on the command line.
fn curl(h: &Host, url: &str, body: &Value) -> Result<String, ()> {
    let quote = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let text = format!(
        "url = {}\nheader = \"Content-Type: application/json\"\ndata-raw = {}\nsilent\nfail\nmax-time = 8\nproto = \"=https\"\n",
        quote(url),
        quote(&body.to_string())
    );
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).map_err(|_| ())?;
    let file = h.root.join("tmp").join(format!("rustylab-send-{:x}", u64::from_le_bytes(b)));
    private(&file, text.as_bytes()).map_err(|_| ())?;
    let out = h.runner.run_limited("curl", &["-K", &file.to_string_lossy()], Duration::from_secs(10), 1 << 16);
    let _ = std::fs::remove_file(&file);
    out.map_err(|_| ())
}

fn send(h: &Host, c: &Config, message: &str) -> Result<(), String> {
    if c.webhook.is_empty() && c.token.is_empty() {
        return Err("set a webhook or Telegram first".into());
    }
    let mut failed = Vec::new();
    if !c.webhook.is_empty() && curl(h, &c.webhook, &json!({"event": message})).is_err() {
        failed.push("webhook");
    }
    if !c.token.is_empty() {
        let url = format!("https://api.telegram.org/bot{}/sendMessage", c.token);
        let ok = curl(h, &url, &json!({"chat_id": c.chat, "text": message})).is_ok_and(|a| serde_json::from_str::<Value>(&a).is_ok_and(|v| v["ok"] == true));
        if !ok {
            failed.push("Telegram");
        }
    }
    match failed.is_empty() {
        true => Ok(()),
        false => Err(format!("sending failed: {} (is curl installed on the router?)", failed.join(", "))),
    }
}

// ---- watching

#[derive(Default, Clone, PartialEq, Debug)]
struct Wan {
    up: bool,
    ipv4: String,
    prefix: String,
    uptime: u64,
}

fn read_wan(h: &Host) -> Option<Wan> {
    let out = h.runner.run_limited("ubus", &["call", "network.interface.wan", "status"], Duration::from_secs(5), 1 << 16).ok()?;
    let v: Value = serde_json::from_str(&out).ok()?;
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    Some(Wan { up: v["up"] == true, ipv4: s(&v["ipv4-address"][0]["address"]), prefix: s(&v["ipv6-prefix"][0]["address"]), uptime: v["uptime"].as_u64().unwrap_or(0) })
}

/// What changed between two readings: (kind of event, event, detail).
fn changes(a: &Wan, b: &Wan) -> Vec<(&'static str, &'static str, String)> {
    let mut out = Vec::new();
    if a.up != b.up {
        out.push(("wan", if b.up { "up" } else { "down" }, String::new()));
    } else if b.up && b.uptime < a.uptime {
        out.push(("wan", "redial", String::new()));
    }
    if !b.ipv4.is_empty() && !a.ipv4.is_empty() && a.ipv4 != b.ipv4 {
        out.push(("address", "ipv4", b.ipv4.clone()));
    }
    if !b.prefix.is_empty() && !a.prefix.is_empty() && a.prefix != b.prefix {
        out.push(("address", "prefix", b.prefix.clone()));
    }
    out
}

fn macs(h: &Host) -> BTreeSet<String> {
    let text = h.try_read_bounded("/tmp/dhcp.leases", 1 << 18).unwrap_or_default();
    text.lines().filter_map(|l| l.split_whitespace().nth(1)).map(str::to_ascii_uppercase).collect()
}

#[derive(Default)]
struct Watch {
    wan: Option<Wan>,
    seen: Option<BTreeSet<String>>,
    told: HashMap<String, Instant>,
}

impl Watch {
    fn tell(&mut self, h: &Host, kind: &str, key: String, message: &str) {
        let c = config(h);
        if !c.enabled || !c.events.contains(kind) || self.told.get(&key).is_some_and(|t| t.elapsed() < SILENCE) {
            return;
        }
        self.told.retain(|_, t| t.elapsed() < SILENCE);
        self.told.insert(key, Instant::now());
        if send(h, &c, message).is_err() {
            crate::server::host::log_line("a notification could not be sent");
        }
    }

    fn step(&mut self, h: &Host) {
        if let Some(wan) = read_wan(h) {
            if let Some(before) = self.wan.replace(wan.clone()) {
                for (kind, what, detail) in changes(&before, &wan) {
                    record(h, what, &detail);
                    let message = match what {
                        "up" => "Internet is back",
                        "down" => "Internet is down",
                        "redial" => "Internet connection was made anew",
                        "ipv4" => "Public address changed",
                        _ => "IPv6 prefix changed",
                    };
                    self.tell(h, kind, what.into(), message);
                }
            }
        }
        let now = macs(h);
        // an empty list right after a start is not the home
        if let Some(seen) = &mut self.seen {
            let new: Vec<String> = now.difference(seen).cloned().collect();
            seen.extend(new.iter().cloned());
            for m in new {
                self.tell(h, "device", m.clone(), &format!("New device joined the network: {m}"));
            }
        } else if !now.is_empty() {
            self.seen = Some(now);
        }
    }
}

/// Runs as long as the agent does.
pub(in crate::server) fn watch(sh: &Shared) {
    let mut w = Watch::default();
    loop {
        // not at once: the start of the agent is busy enough
        std::thread::sleep(EVERY);
        w.step(&sh.host);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_changed() {
        let a = Wan { up: true, ipv4: "198.51.100.1".into(), prefix: "2001:db8::".into(), uptime: 100 };
        assert!(changes(&a, &Wan { uptime: 130, ..a.clone() }).is_empty());
        assert_eq!(changes(&a, &Wan::default())[0].1, "down");
        let b = Wan { ipv4: "198.51.100.2".into(), uptime: 5, ..a.clone() };
        assert_eq!(changes(&a, &b).iter().map(|c| c.1).collect::<Vec<_>>(), ["redial", "ipv4"]);
    }

    #[test]
    fn only_addresses_outside() {
        assert!(valid_webhook("https://hooks.example.com/abc?x=1") && valid_webhook("https://198.51.100.7:8443/x"));
        for bad in ["http://example.com", "https://localhost/x", "https://192.168.1.1/", "https://127.1/", "https://0x7f.1/", "https://[::1]/", "https://[fd00::1]/", "https://a@example.com/", "https://nas.lan/", "https://exa mple.com"] {
            assert!(!valid_webhook(bad), "{bad}");
        }
        assert!(valid_token("12345:AbC_d-e") && !valid_token("12345:a/b") && valid_chat("-100123") && valid_chat("@home") && !valid_chat("a b"));
    }
}
