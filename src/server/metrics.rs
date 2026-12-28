//! What `/api/snapshot` says under `metrics`: processor, tracked connections, storage and the
//! round trip to a few hosts on the internet.

use super::host::Host;
use super::Shared;
use crate::openwrt::{self, Ping};
use serde_json::{json, Value};
use std::time::Duration;

/// Addresses, not names, so that a broken DNS does not look like a lost line.
pub(super) const PING_HOSTS: [&str; 3] = ["1.1.1.1", "8.8.8.8", "9.9.9.9"];
/// Storage and pings are asked about this often: both change slowly.
const SLOW_EVERY: Duration = Duration::from_secs(60);

/// (busy, all) ticks of the processors since boot, from `/proc/stat`. Waiting for the disk is
/// not work; `guest` is already counted in `user`.
pub(super) fn parse_cpu(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().find_map(|l| l.strip_prefix("cpu "))?;
    let f: Vec<u64> = line.split_whitespace().take(8).map(|n| n.parse().ok()).collect::<Option<_>>()?;
    let all = f.iter().try_fold(0u64, |a, n| a.checked_add(*n))?;
    let idle = f.get(3)?.checked_add(f.get(4).copied().unwrap_or(0))?;
    Some((all.checked_sub(idle)?, all))
}

/// Percent busy between two readings; `None` when nothing passed or a counter went back.
pub(super) fn cpu_percent(before: (u64, u64), now: (u64, u64)) -> Option<f32> {
    let (busy, all) = (now.0.checked_sub(before.0)?, now.1.checked_sub(before.1)?);
    (all > 0 && busy <= all).then(|| busy as f32 * 100.0 / all as f32)
}

/// Connections tracked now and the most there can be.
pub(super) fn connections(h: &Host) -> Option<(u64, u64)> {
    let number = |name: &str| h.read(&format!("/proc/sys/net/netfilter/nf_conntrack_{name}"))?.trim().parse::<u64>().ok();
    Some((number("count")?, number("max")?))
}

/// One host. `Err`: there is no `ping` to ask with, which is not the same as no answer.
fn ping(h: &Host, host: &str) -> Result<Option<f32>, ()> {
    match h.runner.run_limited("ping", &["-q", "-c", "3", host], Duration::from_secs(15), 1 << 16) {
        Ok(out) => Ok(openwrt::parse_ping(&out)),
        // how `SysRunner` says that a program cannot be started
        Err(e) if e.contains("(os error") => Err(()),
        Err(_) => Ok(None),
    }
}

impl Shared {
    /// Asks what takes a while. Runs in a thread of its own and holds no lock while asking.
    fn measure(&self) {
        let h = &self.host;
        let info = h.runner.run_limited("ubus", &["call", "system", "info"], Duration::from_secs(10), 1 << 20);
        let disk = info.ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| openwrt::parse_root_disk(&v));
        self.status.lock().unwrap().disk = disk;
        let pings: Result<Vec<Ping>, ()> = PING_HOSTS.iter().map(|host| Ok(Ping { host: host.to_string(), ms: ping(h, host)? })).collect();
        let pings = pings.unwrap_or_default();
        self.api.record_pings(&pings);
        self.status.lock().unwrap().pings = pings;
    }

    pub(super) fn measure_on(&self) -> ! {
        loop {
            self.measure();
            std::thread::sleep(SLOW_EVERY);
        }
    }
}

/// Read back by `webapp::api::snapshot`.
pub(super) fn json(cpu: Option<f32>, connections: Option<(u64, u64)>, disk: Option<(u64, u64)>, pings: &[Ping]) -> Value {
    json!({
        "cpu": cpu,
        "connections": connections.map(|(count, max)| json!({"count": count, "max": max})),
        "disk": disk.map(|(total, free)| json!({"total": total, "free": free})),
        "pings": pings.iter().map(|p| json!({"host": p.host, "ms": p.ms})).collect::<Vec<_>>(),
    })
}
