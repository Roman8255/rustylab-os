//! Warm bandwidth probes of the autopilot: what an exit really gives, not only that it answers.
//!
//! Off unless `/etc/rustylab/autopilot.json` names a file to fetch and a local listener of the
//! proxy core for each node (a listener bound to that node, so that nothing is switched to probe):
//!
//! ```json
//! "warm": {"url": "https://…", "ports": {"node": 7891}, "ttfb_ms": 1000, "mbps": 2,
//!          "budget_mb": 500, "every_s": 900}
//! ```
//!
//! One probe opens a connection with a first 64 KiB and measures the next 576 KiB over it.
//! Its bytes are reserved from a monthly budget before it starts. A probe that did not work
//! says nothing: it never makes a node bad.

use crate::http;
use crate::server::{Host, Shared};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::time::{Duration, Instant};

const FIRST: u64 = 64 << 10;
const MEASURED: u64 = 576 << 10;
/// Reserved for one probe.
pub const COST: u64 = FIRST + MEASURED;
/// Bad samples in a row before a node counts as too slow, good ones before it is well again.
const STREAK: u32 = 2;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub url: String,
    pub ports: HashMap<String, u16>,
    pub ttfb_ms: u32,
    pub mbps: f32,
    pub budget: u64,
    pub every_s: u64,
}

pub fn parse(v: &Value) -> Option<Config> {
    let url = v["url"].as_str().filter(|u| u.starts_with("https://") || u.starts_with("http://"))?.to_string();
    let ports: HashMap<String, u16> = v["ports"].as_object()?.iter().take(32)
        .filter_map(|(n, p)| Some((n.clone(), u16::try_from(p.as_u64()?).ok().filter(|p| *p > 0)?)))
        .collect();
    let number = |k: &str, usual: u64, low: u64, high: u64| v[k].as_u64().unwrap_or(usual).clamp(low, high);
    (!ports.is_empty()).then(|| Config {
        url,
        ports,
        ttfb_ms: number("ttfb_ms", 1000, 50, 10_000) as u32,
        mbps: v["mbps"].as_f64().unwrap_or(2.0).clamp(0.1, 10_000.0) as f32,
        budget: number("budget_mb", 500, 1, 100_000) << 20,
        every_s: number("every_s", 900, 120, 86_400),
    })
}

#[derive(Clone, Default, Debug)]
pub struct Node {
    /// Of the last valid sample.
    pub ttfb_ms: Option<u32>,
    pub mbps: Option<f32>,
    sampled: u64,
    tried: u64,
    bad_in_row: u32,
    good_in_row: u32,
    pub bad: bool,
}

#[derive(Default)]
pub struct Warm {
    pub nodes: HashMap<String, Node>,
    /// Calendar month the bytes were used in, and how many.
    month: u64,
    pub used: u64,
}

/// Months since year 0, from seconds since 1970 (UTC).
pub fn month(now: u64) -> u64 {
    let z = now / 86400 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (m, y) = if mp < 10 { (mp + 3, yoe + era * 400) } else { (mp - 9, yoe + era * 400 + 1) };
    y * 12 + m - 1
}

impl Warm {
    pub fn restore(&mut self, v: &Value) {
        self.month = v["month"].as_u64().unwrap_or(0);
        self.used = v["used"].as_u64().unwrap_or(0);
    }

    pub fn stored(&self) -> Value {
        json!({"month": self.month, "used": self.used})
    }

    /// Takes the bytes of one probe of `node` out of the budget, if it is due and they are there.
    pub fn reserve(&mut self, node: &str, cfg: &Config, now: u64) -> bool {
        if month(now) != self.month {
            self.month = month(now);
            self.used = 0;
        }
        let n = self.nodes.entry(node.to_string()).or_default();
        if now.saturating_sub(n.tried) < cfg.every_s || self.used + COST > cfg.budget {
            return false;
        }
        n.tried = now;
        self.used += COST;
        true
    }

    /// `used`: the bytes really read. `sample`: milliseconds to the first byte and Mbit/s.
    pub fn result(&mut self, node: &str, used: u64, sample: Option<(u32, f32)>, cfg: &Config, now: u64) {
        self.used = self.used.saturating_sub(COST) + used;
        let Some((ttfb, mbps)) = sample else { return };
        let n = self.nodes.entry(node.to_string()).or_default();
        (n.ttfb_ms, n.mbps, n.sampled) = (Some(ttfb), Some(mbps), now);
        // a bad node has to be clearly better than the limits before it is well again
        let (most, least) = if n.bad { (cfg.ttfb_ms as f32 * 0.8, cfg.mbps * 1.2) } else { (cfg.ttfb_ms as f32, cfg.mbps) };
        if ttfb as f32 <= most && mbps >= least {
            (n.good_in_row, n.bad_in_row) = (n.good_in_row + 1, 0);
            n.bad &= n.good_in_row < STREAK;
        } else {
            (n.bad_in_row, n.good_in_row) = (n.bad_in_row + 1, 0);
            n.bad |= n.bad_in_row >= STREAK;
        }
    }

    /// Too slow by samples that are still recent.
    pub fn slow(&self, node: &str, cfg: &Config, now: u64) -> bool {
        self.nodes.get(node).is_some_and(|n| n.bad && now.saturating_sub(n.sampled) <= cfg.every_s * 3)
    }
}

/// `user:password@` of the core's local listeners, when Nikki asks for one.
fn login(host: &Host) -> String {
    let get = |k: &str| host.runner.run_limited("uci", &["-q", "get", k], Duration::from_secs(5), 256).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let safe = |s: &str| s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    match (get("nikki.@authentication[0].username"), get("nikki.@authentication[0].password")) {
        (Some(u), Some(p)) => format!("{}:{}@", safe(&u), safe(&p)),
        _ => String::new(),
    }
}

/// One probe through the listener. Gives the bytes read and, if it worked, the sample.
pub fn probe(sh: &Shared, url: &str, port: u16) -> (u64, Option<(u32, f32)>) {
    let mut used = 0;
    let proxy = format!("http://{}127.0.0.1:{port}", login(&sh.host));
    let sample = (|| {
        let agent = http::AgentBuilder::new().proxy(&proxy).ok()?.timeout(Duration::from_secs(12)).redirects(0).build();
        let mut part = |from: u64, length: u64| {
            let started = Instant::now();
            let r = agent.get(url).set("Range", &format!("bytes={from}-{}", from + length - 1)).call().ok()?;
            if r.status() != 206 {
                return None;
            }
            let first = started.elapsed();
            let body = Instant::now();
            let got = std::io::copy(&mut r.into_reader().take(length), &mut std::io::sink()).ok()?;
            used += got;
            (got == length).then(|| (first, body.elapsed()))
        };
        part(0, FIRST)?;
        let (first, body) = part(FIRST, MEASURED)?;
        let seconds = body.as_secs_f32().max(0.001);
        Some((first.as_millis().min(u32::MAX as u128) as u32, MEASURED as f32 * 8.0 / 1e6 / seconds))
    })();
    (used, sample)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        parse(&json!({"url": "https://files.example/x", "ports": {"a": 7891}, "ttfb_ms": 500, "mbps": 4, "budget_mb": 2, "every_s": 120})).unwrap()
    }

    #[test]
    fn the_budget_is_reserved_and_the_month_starts_over() {
        let (cfg, mut w) = (cfg(), Warm::default());
        let now = 1_800_000_000;
        assert!(w.reserve("a", &cfg, now));
        assert!(!w.reserve("a", &cfg, now + 10), "not due");
        w.result("a", 1000, None, &cfg, now);
        assert_eq!(w.used, 1000);
        assert!(w.reserve("a", &cfg, now + 120) && w.reserve("b", &cfg, now) && w.reserve("c", &cfg, now));
        assert!(!w.reserve("d", &cfg, now), "no room for another");
        assert!(w.reserve("d", &cfg, now + 40 * 86400));
        assert_eq!(w.used, COST);
        assert_eq!(month(0), 1970 * 12);
        assert_eq!(month(31 * 86400), 1970 * 12 + 1);
    }

    #[test]
    fn two_slow_samples_make_a_node_slow_and_a_failed_probe_does_not() {
        let (cfg, mut w) = (cfg(), Warm::default());
        w.result("a", 0, Some((900, 9.0)), &cfg, 1000);
        w.result("a", 0, None, &cfg, 1001);
        assert!(!w.slow("a", &cfg, 1001));
        w.result("a", 0, Some((100, 1.0)), &cfg, 1002);
        assert!(w.slow("a", &cfg, 1002) && !w.slow("a", &cfg, 5000));
        // within the limits but not clearly: still slow
        w.result("a", 0, Some((480, 4.1)), &cfg, 1003);
        assert!(w.slow("a", &cfg, 1003));
        w.result("a", 0, Some((100, 9.0)), &cfg, 1004);
        w.result("a", 0, Some((100, 9.0)), &cfg, 1005);
        assert!(!w.slow("a", &cfg, 1005));
    }

    /// A listener that serves ranges stands in for the core's.
    #[test]
    fn a_probe_measures_through_the_listener() {
        use std::io::{BufRead, BufReader, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                loop {
                    let (mut length, mut line) = (0u64, String::new());
                    while r.read_line(&mut line).unwrap_or(0) > 0 && !line.ends_with("\r\n\r\n") {}
                    if line.is_empty() {
                        break;
                    }
                    // the core is asked for a tunnel first
                    if line.starts_with("CONNECT ") {
                        let _ = write!(s, "HTTP/1.1 200 Connection Established\r\n\r\n");
                        continue;
                    }
                    if let Some((a, b)) = line.to_ascii_lowercase().split_once("range: bytes=").and_then(|(_, v)| v.split("\r\n").next()?.split_once('-').map(|(a, b)| (a.to_string(), b.to_string()))) {
                        length = b.parse::<u64>().unwrap() - a.parse::<u64>().unwrap() + 1;
                    }
                    let _ = write!(s, "HTTP/1.1 206 Partial Content\r\nContent-Length: {length}\r\n\r\n");
                    let _ = s.write_all(&vec![0; length as usize]);
                }
            }
        });
        let (_, sh) = crate::server::api::testing::Fake::default().serve("warm");
        let (used, sample) = probe(&sh, "http://files.example/x", port);
        assert_eq!(used, COST);
        assert!(sample.is_some_and(|s| s.1 > 0.0));
    }
}
