//! The sample home's day for the Time machine: invented events and traffic of its own devices.

use super::{History, Step, DAY};
use crate::sim::Sim;
use serde_json::{json, Value};

/// Minutes ago of the invented outage of the line.
const DOWN_MIN: u64 = 444;

/// The answer the agent's `/api/timeline` would give.
pub(super) fn events(sim: &Sim) -> Value {
    let mut all = Vec::new();
    let mut add = |min: u64, category: &str, level: &str, text: &str, detail: String, mac: &str| {
        all.push(json!({"ts": 10_000_000 - min * 60, "category": category, "level": level, "text": text, "detail": detail, "mac": mac}));
    };
    // (minutes ago, device, what)
    let of_devices: [(u64, usize, u8); 30] = [
        (4, 4, 0), (19, 7, 1), (37, 1, 0), (58, 9, 2), (81, 3, 0), (96, 6, 0), (122, 8, 1), (151, 2, 0),
        (188, 5, 2), (214, 0, 0), (247, 4, 1), (266, 10, 0), (301, 11, 0), (338, 12, 1), (372, 1, 2), (409, 7, 0),
        (471, 13, 0), (512, 3, 1), (566, 14, 0), (623, 9, 1), (694, 2, 2), (747, 15, 0), (809, 6, 1), (873, 8, 0),
        (942, 5, 1), (1012, 16, 0), (1093, 4, 0), (1180, 17, 1), (1268, 1, 0), (1366, 10, 2),
    ];
    for (min, i, what) in of_devices {
        let d = &sim.devices[i % sim.devices.len()];
        match what {
            0 => add(min, "device", "ok", "Device got an address", format!("{} · {}", d.name, d.ip), &d.mac),
            1 => add(min, "device", "info", "Address lease ended", format!("{} · {}", d.name, d.ip), &d.mac),
            _ => add(min, "address", "notice", "Device changed its address", format!("{} · 10.0.0.{} → {}", d.name, 200 + i, d.ip), &d.mac),
        }
    }
    let kid = &sim.devices[4];
    add(65, "operation", "notice", "Device paused", format!("pause · {}", kid.ip), &kid.mac);
    add(130, "operation", "notice", "Device resumed", "resume · 10.0.0.20".into(), &kid.mac);
    add(233, "autopilot", "notice", "Auto routing switched a group", String::new(), "");
    add(DOWN_MIN + 4, "wan", "warn", "Internet link down", String::new(), "");
    add(DOWN_MIN, "wan", "notice", "Internet link back", String::new(), "");
    add(655, "operation", "warn", "Internet reconnect", "wan · 10.0.0.20".into(), "");
    add(905, "autopilot", "notice", "Auto routing switched a group", String::new(), "");
    add(1210, "operation", "info", "Restore point taken", "10.0.0.20".into(), "");
    add(1395, "system", "info", "Agent started", String::new(), "");
    all.sort_by_key(|e| std::cmp::Reverse(e["ts"].as_u64()));
    json!({"now": 10_000_000, "cut": false, "entries": all})
}

/// The sample home's traffic in the agent's five-minute steps, oldest first.
pub(super) fn history(sim: &Sim) -> History {
    let now = sim.start_clock as f64 + sim.time - crate::sim::T0;
    let bytes = |mbps: f32| Some((mbps * 1.0e6 / 8.0 * 300.0) as u64);
    let steps = (0..DAY / 300).rev().map(|i| {
        let age_s = i * 300;
        let down = age_s / 300 == DOWN_MIN / 5;
        let (u, d) = sim.wan((now - age_s as f64).rem_euclid(DAY as f64));
        Step { age_s, tx: bytes(if down { 0.0 } else { u }), rx: bytes(if down { 0.0 } else { d }), up: Some(!down) }
    });
    History { step_s: 300, steps: steps.collect() }
}
