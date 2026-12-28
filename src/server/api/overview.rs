//! `GET /api/overview`: what the overview page needs beyond the snapshot: the ping hosts with

use super::{lock, reason, unavailable, Answer, Cache};
use crate::openwrt::Ping;
use crate::server::http::Reply;
use crate::server::{Host, Shared};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Readings kept per host.
const RECENT: usize = 20;

#[derive(Default)]
pub(super) struct State {
    probes: Mutex<Vec<(String, VecDeque<Option<f32>>)>>,
    tailscale: Cache<Value>,
}

impl State {
    /// Takes one round of pings in. A host that is no longer asked is dropped; an empty round
    /// (there is no `ping` program) changes nothing.
    pub(super) fn record(&self, pings: &[Ping]) {
        if pings.is_empty() {
            return;
        }
        let mut all = lock(&self.probes);
        all.retain(|(host, _)| pings.iter().any(|p| p.host == *host));
        for p in pings {
            let i = all.iter().position(|(host, _)| *host == p.host).unwrap_or_else(|| {
                all.push((p.host.clone(), VecDeque::new()));
                all.len() - 1
            });
            let recent = &mut all[i].1;
            recent.push_back(p.ms);
            while recent.len() > RECENT {
                recent.pop_front();
            }
        }
    }

    fn probes(&self) -> Value {
        let all = lock(&self.probes);
        all.iter()
            .map(|(host, recent)| {
                let ms = recent.back().copied().flatten();
                let lost = recent.iter().filter(|r| r.is_none()).count();
                let state = match (ms, lost) {
                    (None, _) => "down",
                    (Some(_), 0) => "normal",
                    _ => "unstable",
                };
                json!({"host": host, "ms": ms, "lost": lost, "readings": recent.len(), "state": state})
            })
            .collect()
    }
}

/// Only named fields: the full answer lists every machine of the tailnet with its keys.
fn tailscale(h: &Host) -> Value {
    let out = match h.runner.run_limited("tailscale", &["status", "--json"], Duration::from_secs(10), 1 << 20) {
        Ok(out) => out,
        Err(e) => return unavailable(reason(&e, "Tailscale is not installed or not running.")),
    };
    let Ok(v) = serde_json::from_str::<Value>(&out) else { return unavailable("The router's answer could not be read.") };
    let texts = |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(Value::as_str).take(8).map(|s| s.chars().take(64).collect()).collect() };
    let peers: Vec<&Value> = v["Peer"].as_object().into_iter().flat_map(|p| p.values()).filter(|p| p["Online"] == true).collect();
    // a peer without traffic has neither a direct address nor a relay in use
    let used = |p: &&&Value| p["Active"] == true;
    let direct = |p: &Value| p["CurAddr"].as_str().is_some_and(|a| !a.is_empty());
    json!({
        "available": true,
        "online": v["BackendState"] == "Running",
        "version": v["Version"].as_str().map(|s| s.chars().take(32).collect::<String>()),
        "addresses": texts(&v["Self"]["TailscaleIPs"]),
        "routes": texts(&v["Self"]["PrimaryRoutes"]),
        "peers": peers.len(),
        "direct": peers.iter().filter(used).filter(|p| direct(p)).count(),
        "relay": peers.iter().filter(used).filter(|p| !direct(p)).count(),
    })
}

pub(super) fn get(sh: &Arc<Shared>, path: &str) -> Option<Answer> {
    (path == "/api/overview").then(|| {
        let kept = &sh.api.overview;
        Ok(Reply::json(json!({"probes": kept.probes(), "tailscale": kept.tailscale.get(|| tailscale(&sh.host))})))
    })
}

#[cfg(test)]
mod tests {
    use super::super::testing::Fake;
    use super::*;
    use crate::server::testkit::get_json;

    const STATUS: &str = r#"{"Version":"1.80.0","BackendState":"Running",
        "Self":{"TailscaleIPs":["100.64.0.1"],"PrimaryRoutes":["192.0.2.0/24"],"PublicKey":"nodekey:secret"},
        "Peer":{"a":{"Online":true,"Active":true,"CurAddr":"198.51.100.2:41641"},"b":{"Online":true,"Active":true,"CurAddr":"","Relay":"x"},
                "c":{"Online":true,"Active":false},"d":{"Online":false}}}"#;

    #[test]
    fn tailscale_is_told_without_keys() {
        let fake = Fake::default().on("tailscale status --json", STATUS);
        let (addr, sh) = fake.serve("overview-tailscale");
        sh.api.overview.record(&[Ping { host: "a.example".into(), ms: None }]);
        sh.api.overview.record(&[Ping { host: "a.example".into(), ms: Some(9.0) }]);
        let v = get_json(addr, "/api/overview");
        assert!(!v.to_string().contains("secret"));
        let t = &v["tailscale"];
        assert_eq!((t["online"].as_bool(), t["peers"].as_u64(), t["direct"].as_u64(), t["relay"].as_u64()), (Some(true), Some(3), Some(1), Some(1)));
        assert_eq!(v["probes"][0], json!({"host": "a.example", "ms": 9.0, "lost": 1, "readings": 2, "state": "unstable"}));
    }

    #[test]
    fn without_tailscale_nothing_is_made_up() {
        let (addr, _) = Fake::default().serve("overview-none");
        let v = get_json(addr, "/api/overview");
        assert_eq!(v["tailscale"]["available"], false);
    }
}
