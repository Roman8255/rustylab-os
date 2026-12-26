//! The state of the machine and the speed test: `/api/status`.

use super::host::*;
use super::Shared;
use crate::openwrt::{self, ContainerInfo, Lease};
use crate::speedtest;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::net::Ipv6Addr;
use std::sync::Arc;
use std::time::Instant;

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
    pub(super) last: Option<(u64, u64, Instant)>,
}

/// The latest internet speed test, measured on this device.
pub struct Speed {
    pub url: String,
    pub plan: speedtest::Plan,
    /// Set while a test runs: the part and its speed right now.
    pub(super) running: Option<(speedtest::Part, Option<f32>)>,
    pub(super) last: Option<Result<speedtest::Report, String>>,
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

    pub(super) fn speed_json(&self) -> Value {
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
