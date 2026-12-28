//! The sample home as the agent would answer. Nothing here is measured.

use super::{Act, Ask, Data};
use crate::sim::{hash, Sim};
use serde_json::{json, Value};

/// What the user changed that the sample home itself does not hold.
#[derive(Default)]
pub struct Sample {
    mode: usize,
    locked: bool,
    closed: Vec<usize>,
}

const MODES: [&str; 3] = ["global", "rule", "direct"];
const PILOT: [&str; 3] = ["observe", "managed", "paused"];

impl Sample {
    pub(super) fn data(&self, sim: &Sim, window: &str) -> Data {
        let t = sim.time;
        let groups: Vec<Value> = sim.groups.iter().map(|g| json!({"name": g.name, "type": g.kind, "now": g.nodes.get(g.sel), "all": g.nodes})).collect();
        let mut delays = serde_json::Map::new();
        for g in &sim.groups {
            for (i, n) in g.nodes.iter().enumerate().filter(|(_, n)| !sim.groups.iter().any(|g| g.name == **n)) {
                let ms = g.latency.get(i).map_or(0.0, |l| *l as f32 * (0.9 + 0.2 * hash(t as u64 / 5 + i as u64)));
                delays.insert(n.to_string(), json!(ms as u64));
            }
        }
        let conns: Vec<Value> = sim.conns.iter().enumerate().filter(|(i, _)| !self.closed.contains(i))
            .map(|(i, c)| {
                let f = 0.6 + hash(t as u64 + c.host.len() as u64) * 0.8;
                let chain: Vec<&str> = c.chain.split(" > ").collect::<Vec<_>>().into_iter().rev().collect();
                let proxy = chain.first().is_some_and(|n| *n != "DIRECT");
                let rate = |mbps: f32| (mbps * f * 125_000.0) as u64;
                json!({"id": i.to_string(), "client": format!("192.0.2.{}", 10 + i), "name": c.device, "host": c.host, "port": "443", "network": "tcp",
                    "rule": c.rule, "chain": chain, "up": rate(c.up) * 600, "down": rate(c.down) * 600, "up_rate": rate(c.up), "down_rate": rate(c.down), "proxy": proxy, "blocked": false})
            })
            .collect();
        let rate = |proxy: bool, key: &str| conns.iter().filter(|c| (c["proxy"] == true) == proxy).filter_map(|c| c[key].as_u64()).sum::<u64>();
        let days = match window { "7d" => 7, "30d" => 30, "90d" => 90, _ => 1 };
        let row = |key: &str, gb: f64, proxy: bool| json!({"key": key, "up": (gb * 1e8) as u64 * days, "down": (gb * 9e8) as u64 * days, "proxy": proxy, "conns": (gb * 180.0) as u64 * days});
        let status = json!({"available": true, "version": "v1.19.0", "mode": MODES.get(sim.proxy_mode), "tun_stack": "mixed", "memory": 214_000_000u64,
            "groups": groups, "delays": delays, "rules": 3120,
            "providers": [{"name": "advertising", "behavior": "Domain", "count": 1840, "updated": "2026-01-02T06:00:00"}, {"name": "streaming", "behavior": "Classical", "count": 310, "updated": "2026-01-02T06:00:00"}]});
        // a made-up past for the chart
        let (up, down) = (rate(true, "up_rate"), rate(true, "down_rate"));
        let history: Vec<Value> = (0..160u64).map(|i| {
            let at = |k: u64| 0.6 + hash(t as u64 / 5 + i * 2 + k) * 0.8;
            json!([(up as f32 * at(1)) as u64, (down as f32 * at(2)) as u64])
        }).collect();
        let flows = json!({"history": history, "total": conns.len(), "proxy_up_rate": rate(true, "up_rate"), "proxy_down_rate": rate(true, "down_rate"), "conns": conns});
        let land = |key: &str, gb: f64, proxy: bool| {
            let mut r = row(key, gb, proxy);
            r["proxied"] = json!(if proxy { (gb * 1e9) as u64 * days } else { 0 });
            r["domains"] = json!([{"key": "cdn.example-video.net", "bytes": (gb * 6e8) as u64 * days}]);
            r
        };
        let traffic = json!({"window": window, "since_s": days * 86400, "proxy_up": 1_800_000_000u64 * days, "proxy_down": 16_200_000_000u64 * days,
            "direct_up": 2_700_000_000u64 * days, "direct_down": 24_300_000_000u64 * days,
            "countries": [land("?", 6.0, false), land("AT", 8.0, true), land("DE", 4.1, true), land("NL", 2.9, true)],
            "past": {"up": 90_000_000u64 * days, "down": 800_000_000u64 * days},
            "apps": [{"key": "Video", "bytes": 9_000_000_000u64 * days}, {"key": "Cloud", "bytes": 6_500_000_000u64 * days}, {"key": "Development", "bytes": 2_200_000_000u64 * days}],
            "domains": [row("cdn.example-video.net", 9.0, true), row("files.example-cloud.io", 6.5, false), row("git.example-code.org", 2.2, true),
                row("video.example-stream.tv", 1.9, true), row("backup.example-storage.com", 1.6, false), row("api.example-chat.app", 1.1, true),
                row("updates.example-os.org", 0.8, false), row("music.example-audio.fm", 0.6, true), row("www.example-news.net", 0.3, false)],
            "rules": [row("DOMAIN-SUFFIX", 11.0, true), row("GEOIP", 6.5, false)],
            "exits": [row("DIRECT", 24.0, false), row("Vienna 02", 12.0, true), row("Home relay", 1.0, true)],
            "groups": [row("Main", 13.0, true), row("Auto", 12.0, true), row("Streaming", 9.0, true)],
            "clients": [row("Living Room TV", 14.0, true), row("NAS Backup", 9.0, false), row("MacBook Pro 14", 5.0, true)]});
        let pilot = json!({"configured": true, "mode": PILOT.get(self.mode), "checked_s": 24,
            "lanes": [{"group": "Main", "now": sim.groups.first().and_then(|g| g.nodes.get(g.sel)), "delay": 38, "locked": self.locked}],
            "events": [{"age_s": 5400, "kind": "switch", "group": "Main", "from": "Fast nodes", "to": "Auto", "reason": "the node does not answer", "applied": true}]});
        let nikki = json!({"version": "sample", "synced": true, "rules": ["DOMAIN-SUFFIX,example.org,DIRECT", "DOMAIN,files.example-cloud.io,Main"],
            "names": [{"domain": "nas.home.arpa", "a": "192.0.2.5", "aaaa": ""}]});
        Data { status: Some(status), flows: Some(flows), traffic: Some(traffic), pilot: Some(pilot), nikki: Some(nikki), ..Data::default() }
    }

    pub(super) fn confirmed(&mut self, sim: &mut Sim, ask: &Ask) {
        match ask {
            Ask::Mode(m) => sim.proxy_mode = MODES.iter().position(|x| x == m).unwrap_or(1),
            Ask::CloseAll => self.closed = (0..sim.conns.len()).collect(),
            Ask::Managed => self.mode = 1,
            Ask::Nikki(_) | Ask::NameAdd(..) | Ask::NameDelete(_) => {}
        }
    }

    pub(super) fn press(&mut self, sim: &mut Sim, act: &Act) {
        match act {
            Act::Select(group, node) => {
                if let Some(g) = sim.groups.iter_mut().find(|g| g.name == group) {
                    g.sel = g.nodes.iter().position(|n| n == node).unwrap_or(g.sel);
                }
            }
            Act::Close(id) => self.closed.extend(id.parse::<usize>().ok()),
            Act::Pilot(mode) => self.mode = PILOT.iter().position(|x| x == mode).unwrap_or(0),
            Act::Lock(_, locked) => self.locked = *locked,
            _ => {}
        }
    }
}
