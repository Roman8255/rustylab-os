//! The state of the machine and the speed test: `/api/status`.

use super::host::*;
use super::{api, history, metrics};
use super::Shared;
use crate::openwrt::{self, ContainerInfo, Lease, Ping};
use crate::speedtest;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::net::Ipv6Addr;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Longest time and answer of the commands that are asked every few seconds.
const ASK_TIME: Duration = Duration::from_secs(10);
const ASK_BYTES: u64 = 1 << 20;
const MAX_HISTORY: usize = 1200;

/// `None` always means "not known", never zero.
#[derive(Default)]
pub struct Status {
    pub hostname: String,
    pub model: String,
    /// OpenWrt's name and version, `None` on other systems.
    pub release: Option<String>,
    pub uptime_s: Option<u64>,
    pub load1: Option<f32>,
    pub mem_total: Option<u64>,
    pub mem_free: Option<u64>,
    pub temp_c: Option<f32>,
    pub wan_ip: Option<String>,
    /// The LAN's public IPv6 /64s.
    pub lan6: Vec<Ipv6Addr>,
    pub leases: Option<Vec<Lease>>,
    pub paused: Option<Vec<String>>,
    /// `None` when the firewall could not be read.
    pub offload: Option<bool>,
    pub containers: Option<Vec<ContainerInfo>>,
    /// (upload, download) in Mbps, one entry per second; `None` is a gap.
    pub hist: VecDeque<Option<(f32, f32)>>,
    pub(super) last: Option<(u64, u64, Instant)>,
    /// Processor use since the reading before, and the ticks of the latest one.
    pub cpu: Option<f32>,
    ticks: Option<(u64, u64)>,
    connections: Option<(u64, u64)>,
    pub(super) disk: Option<(u64, u64)>,
    pub(super) pings: Vec<Ping>,
    /// Slow readings started so far, and the latest started one that is stored.
    asked: u64,
    stored: u64,
}

/// The latest internet speed test, measured on this device.
pub struct Speed {
    pub url: String,
    pub plan: speedtest::Plan,
    /// Set while a test runs: the part and its speed right now.
    pub(super) running: Option<(speedtest::Part, Option<f32>)>,
    pub(super) last: Option<Result<speedtest::Report, String>>,
}

fn containers_json(all: Option<&[ContainerInfo]>) -> Option<Vec<Value>> {
    let one = |c: &ContainerInfo| json!({"name": c.name, "image": c.image, "running": c.running, "port": c.port, "status": c.status});
    Some(all?.iter().map(one).collect())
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
        let test = std::thread::Builder::new().spawn(move || {
            let r = speedtest::run(&url, plan, &mut |e| {
                if let speedtest::Event::Progress(part, live) = e {
                    sh.speed.lock().unwrap().running = Some((part, live));
                }
            });
            let mut s = sh.speed.lock().unwrap();
            s.running = None;
            s.last = Some(r);
        });
        if let Err(e) = test {
            s.running = None;
            return Err(format!("cannot start the speed test: {e}"));
        }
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

    /// Seconds since the router started: the clock of the history.
    pub(super) fn uptime(&self) -> f64 {
        self.booted.0.unwrap_or(0.0) + self.began.elapsed().as_secs_f64()
    }

    pub(super) fn history_json(&self) -> Value {
        let now = self.uptime();
        self.history.lock().unwrap().json(now)
    }

    pub(super) fn wan_json(&self, query: &str) -> Value {
        let secs = query.split('&').find_map(|p| p.strip_prefix("secs=")?.parse().ok()).unwrap_or(3600);
        self.wan.lock().unwrap().json(self.uptime(), wall(), secs)
    }

    fn record(&self, counters: Option<(u64, u64)>) {
        let (link, now) = (history::link(&self.host), self.uptime());
        let mut log = self.history.lock().unwrap();
        log.add(now, counters, link);
        // without an uptime a later start could not tell how old the file is
        let text = self.booted.0.and_then(|_| log.due(now, &self.host.wan, &self.booted.1));
        drop(log);
        if let Some(text) = text {
            history::save(&self.host, &text);
        }
    }

    /// Adds one second to the speed history, measures the processor and feeds the day's history.
    /// Only the once-a-second sampler calls it: the chart shows one bar per second.
    pub(super) fn sample(&self) {
        let counters = self.host.counters();
        self.record(counters);
        let ticks = self.host.read("/proc/stat").and_then(|t| metrics::parse_cpu(&t));
        let now = Instant::now();
        let mut s = self.status.lock().unwrap();
        let rate = match (s.last, counters) {
            // a counter that went back was started anew: how much passed is not known
            (Some((rx0, tx0, t0)), Some((rx, tx))) if rx >= rx0 && tx >= tx0 => {
                let dt = now.duration_since(t0).as_secs_f32().max(0.05);
                Some(openwrt::rate_mbps(tx0, tx, dt, rx0, rx))
            }
            _ => None,
        };
        {
            let now = self.uptime();
            let mut wan = self.wan.lock().unwrap();
            wan.add(now, rate);
            wan.save(&self.host, now, wall(), self.booted.0.map(|_| self.booted.1.as_str()));
        }
        // a new start of the agent: the light page's chart goes on where it was
        if s.hist.is_empty() && s.last.is_none() {
            s.hist = self.wan.lock().unwrap().recent(self.uptime(), MAX_HISTORY as u64).into();
        }
        s.cpu = s.ticks.zip(ticks).and_then(|(before, now)| metrics::cpu_percent(before, now));
        s.ticks = ticks;
        let first = s.hist.is_empty() && s.last.is_none() && counters.is_some();
        s.last = counters.map(|(rx, tx)| (rx, tx, now));
        // a speed needs two readings: the very first one is a beginning, not a gap
        if !first {
            s.hist.push_back(rate);
            while s.hist.len() > MAX_HISTORY {
                s.hist.pop_front();
            }
        }
    }

    /// Reads the host once. `slow` also asks for things that are costly. Everything is read
    /// before the lock is taken, so a command that hangs holds up no request.
    pub fn refresh(&self, slow: bool) {
        let h = &self.host;
        let uptime_s = h.read("/proc/uptime").and_then(|t| parse_uptime(&t));
        let load1 = h.read("/proc/loadavg").and_then(|t| parse_loadavg(&t));
        let (mem_total, mem_free) = h.read("/proc/meminfo").map(|t| parse_meminfo(&t)).unwrap_or_default();
        let connections = metrics::connections(h);
        {
            let mut s = self.status.lock().unwrap();
            (s.uptime_s, s.load1, s.mem_total, s.mem_free, s.connections) = (uptime_s, load1, mem_total, mem_free, connections);
        }
        if slow {
            self.refresh_slow();
        }
    }

    fn refresh_slow(&self) {
        let h = &self.host;
        let ask = |cmd: &str, args: &[&str]| h.runner.run_limited(cmd, args, ASK_TIME, ASK_BYTES).ok();
        let ticket = {
            let mut s = self.status.lock().unwrap();
            s.asked += 1;
            s.asked
        };
        let word = |path: &str| h.read(path).map(|x| x.trim().to_string()).unwrap_or_default();
        let (hostname, model) = (word("/proc/sys/kernel/hostname"), word("/tmp/sysinfo/model"));
        let release = h.read("/etc/openwrt_release").and_then(|t| parse_release(&t));
        let temp_c = h.read("/sys/class/thermal/thermal_zone0/temp").and_then(|t| openwrt::parse_temp(&t));
        let leases = h.read("/tmp/dhcp.leases").map(|t| openwrt::parse_leases(&t));
        let wan_ip = ask("ip", &["-4", "-o", "addr", "show", "dev", &h.wan]).and_then(|t| parse_ip_addr(&t));
        let firewall = ask("uci", &["show", "firewall"]);
        let containers = ask("docker", &["ps", "-a", "--format", "{{.Names}}|{{.Image}}|{{.State}}|{{.Ports}}|{{.Status}}"]).map(|t| openwrt::parse_docker_ps(&t));
        let lan6 = ask("ip", &["-6", "-o", "addr", "show", "dev", &h.lan]).map(|t| openwrt::parse_ip6_prefixes(&t));

        let mut s = self.status.lock().unwrap();
        // Readings can overlap (the timer's and one after a change). One that began earlier
        // must not bring back what was true before the change.
        if ticket < s.stored {
            return;
        }
        s.stored = ticket;
        (s.hostname, s.model, s.release, s.temp_c) = (hostname, model, release, temp_c);
        (s.leases, s.wan_ip, s.containers) = (leases, wan_ip, containers);
        s.paused = firewall.as_deref().map(parse_uci_paused);
        s.offload = firewall.as_deref().map(openwrt::parse_uci_offload);
        if let Some(lan6) = lan6 {
            s.lan6 = lan6;
        }
        // never hold the status and the store locks together
        let lan6 = s.lan6.clone();
        drop(s);
        self.store().set_home_prefixes(&lan6);
    }

    /// What the window app needs in a browser (`openwrt::Snapshot`). The byte counters are read
    /// now: the sampler's are up to a second old, and speeds made from two clocks would jump
    /// between nothing and double.
    ///
    /// `table`: with the connection table, which is large; `?conntrack=0` leaves it out, as the
    /// window app asks for it only now and then.
    pub(super) fn snapshot_json(self: &Arc<Self>, table: bool) -> Value {
        // before the counters, so that waiting for the lock does not make them old
        let mut v = {
            let s = self.status.lock().unwrap();
            json!({
                "hostname": s.hostname, "model": s.model, "release": s.release, "uptime_s": s.uptime_s, "load1": s.load1,
                "mem_total": s.mem_total, "mem_free": s.mem_free, "temp_c": s.temp_c, "wan_ip": s.wan_ip, "wan_dev": self.host.wan,
                "leases": s.leases.as_ref().map(|all| all.iter().map(|l| json!({"hostname": l.hostname, "ip": l.ip, "mac": l.mac})).collect::<Vec<_>>()),
                "paused": s.paused, "offload": s.offload, "lan6": s.lan6.iter().map(Ipv6Addr::to_string).collect::<Vec<_>>(),
                "containers": containers_json(s.containers.as_deref()),
                "metrics": metrics::json(s.cpu, s.connections, s.disk, &s.pings),
            })
        };
        v["hw"] = api::hardware(self);
        if table {
            v["conntrack"] = json!(api::conntrack(self));
        }
        // our clock at this very moment: the answers arrive at uneven distances
        v["taken_ms"] = json!(self.began.elapsed().as_millis() as u64);
        let (rx, tx) = self.host.counters().unzip();
        v["rx_bytes"] = json!(rx);
        v["tx_bytes"] = json!(tx);
        v
    }

    pub fn status_json(&self) -> Value {
        let s = self.status.lock().unwrap();
        let (up, down) = s.hist.back().copied().flatten().unzip();
        let hist: Vec<Option<[f32; 2]>> = s.hist.iter().skip(s.hist.len().saturating_sub(600)).map(|r| r.map(|(u, d)| [u, d])).collect();
        let paused = |mac: &str| s.paused.as_ref().map(|p| p.iter().any(|m| m.eq_ignore_ascii_case(mac)));
        json!({
            "hostname": s.hostname, "model": s.model, "release": s.release, "agent_version": env!("CARGO_PKG_VERSION"), "uptime_s": s.uptime_s, "load1": s.load1,
            "mem_total": s.mem_total, "mem_free": s.mem_free, "temp_c": s.temp_c,
            "speedtest": self.speed_json(),
            "wan_ip": s.wan_ip, "wan_dev": self.host.wan,
            "rate": {"up": up, "down": down}, "history": hist,
            "leases": s.leases.as_ref().map(|all| all.iter().map(|l| json!({"hostname": l.hostname, "ip": l.ip, "mac": l.mac,
                "paused": paused(&l.mac)})).collect::<Vec<_>>()),
            "containers": containers_json(s.containers.as_deref()),
        })
    }
}

/// Seconds since 1970 by the router's clock, which may not be set yet.
fn wall() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
