//! groups and their nodes come from `/etc/rustylab/autopilot.json`:
//!
//! ```json
//! {"lanes": [{"group": "Proxy", "nodes": ["first choice", "second choice"]}],
//!  "max_ms": 1500, "every_s": 60, "cooldown_s": 900, "test_url": "https://..."}
//! ```
//!
//! `"hosts": [{"group", "protocols": [...]}]` is the same for one exit with several protocols:
//! its selector is switched between them, before the lanes that choose between exits are looked
//! at. Bandwidth probes are opt-in, see `autopilot_warm.rs`.
//!
//! Without that file nothing is probed or switched. It starts by only watching.
//!
//! * `GET /api/autopilot`
//! * `POST /api/autopilot/mode` `{"mode": "observe|managed|paused", "token"}` (token for
//!   `managed`), `/probe` `{}`, `/lock` `{"group","locked"}`

use super::autopilot_warm::{self as warm, Warm};
use super::proxy::{self, Mihomo, TEST_URL};
use super::{lock, proxy_traffic, Answer};
use crate::server::http::Reply;
use crate::server::{Host, Shared};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Arc;

const CONFIG: &str = "etc/rustylab/autopilot.json";
const STATE: &str = "etc/rustylab/autopilot-state.json";
const FILE_BYTES: u64 = 64 << 10;
const EVENTS: usize = 80;
const LANES: usize = 8;
const NODES: usize = 16;
/// Failed checks before a node counts as bad, good ones before a better one is taken back.
const FAILS: u32 = 2;
const PASSES: u32 = 3;
const NOT_SET_UP: &str = "The autopilot is not set up.";

#[derive(Clone, Debug)]
pub struct Config {
    pub lanes: Vec<(String, Vec<String>)>,
    pub max_ms: u32,
    pub every_s: u64,
    pub cooldown_s: u64,
    pub test_url: String,
    pub warm: Option<warm::Config>,
}

pub fn parse_config(text: &str) -> Option<Config> {
    let v: Value = serde_json::from_str(text).ok()?;
    let list = |k: &str, of: &'static str| v[k].as_array().into_iter().flatten().map(move |l| (l, of));
    let lanes: Vec<(String, Vec<String>)> = list("hosts", "protocols").chain(list("lanes", "nodes")).take(LANES)
        .filter_map(|(l, of)| {
            let group = l["group"].as_str().filter(|g| !g.is_empty())?.to_string();
            let nodes = l[of].as_array().into_iter().flatten().filter_map(Value::as_str).take(NODES).map(String::from).collect();
            Some((group, nodes))
        })
        .collect();
    let number = |k: &str, usual: u64, low: u64, high: u64| v[k].as_u64().unwrap_or(usual).clamp(low, high);
    let test_url = v["test_url"].as_str().filter(|u| u.starts_with("https://") || u.starts_with("http://")).unwrap_or(TEST_URL).to_string();
    (!lanes.is_empty()).then(|| Config {
        lanes,
        max_ms: number("max_ms", 1500, 100, 10_000) as u32,
        every_s: number("every_s", 60, 15, 3600),
        cooldown_s: number("cooldown_s", 900, 0, 86_400),
        test_url,
        warm: warm::parse(&v["warm"]),
    })
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum Mode {
    #[default]
    Observe,
    Managed,
    Paused,
}

impl Mode {
    fn word(self) -> &'static str {
        match self {
            Mode::Observe => "observe",
            Mode::Managed => "managed",
            Mode::Paused => "paused",
        }
    }

    fn of(word: &str) -> Option<Mode> {
        [Mode::Observe, Mode::Managed, Mode::Paused].into_iter().find(|m| m.word() == word)
    }
}

#[derive(Default, Clone, Debug)]
pub struct Lane {
    pub locked: bool,
    /// Someone else chose a node: left alone until unlocked.
    pub overridden: bool,
    /// The node the group had when last looked at or set by us.
    pub managed: Option<String>,
    fails: u32,
    better: u32,
    switched: u64,
    pub now: String,
    pub recommended: Option<String>,
    pub delay: Option<u32>,
}

/// What a check says should happen. `delays`: a node without one did not answer.
pub fn decide(lane: &mut Lane, nodes: &[String], delays: &HashMap<String, u32>, current: &str, cfg: &Config, now: u64) -> Option<(String, &'static str)> {
    let good = |n: &str| delays.get(n).is_some_and(|d| *d <= cfg.max_ms);
    let cooled = now.saturating_sub(lane.switched) >= cfg.cooldown_s;
    let rank = nodes.iter().position(|n| n == current);
    lane.delay = delays.get(current).copied();
    if good(current) {
        lane.fails = 0;
        // a node earlier in the list is taken back only after it answered several times
        let earlier = nodes.iter().take(rank.unwrap_or(0)).find(|n| good(n));
        lane.better = if earlier.is_some() { lane.better.saturating_add(1) } else { 0 };
        return earlier.filter(|_| lane.better >= PASSES && cooled).map(|n| (n.clone(), "a preferred node is well again"));
    }
    lane.better = 0;
    lane.fails = lane.fails.saturating_add(1);
    // a silent node is left at once, a slow one not soon after the last switch
    if lane.fails < FAILS || (delays.contains_key(current) && !cooled) {
        return None;
    }
    let reason = if delays.contains_key(current) { "the node is too slow" } else { "the node does not answer" };
    nodes.iter().find(|n| *n != current && good(n)).map(|n| (n.clone(), reason))
}

#[derive(Default)]
pub struct Engine {
    loaded: bool,
    pub mode: Mode,
    pub lanes: HashMap<String, Lane>,
    events: VecDeque<Value>,
    checked: u64,
    probe_now: bool,
    /// Grows with every change by the user; a check that started before it switches nothing.
    round: u64,
    pub warm: Warm,
}

impl Engine {
    fn event(&mut self, now: u64, kind: &str, group: &str, from: &str, to: &str, reason: &str, applied: bool) {
        self.events.push_front(json!({"at": now, "kind": kind, "group": group, "from": from, "to": to, "reason": reason, "applied": applied}));
        self.events.truncate(EVENTS);
    }

    /// The user chose a node by hand.
    pub fn chosen(&mut self, host: &Host, group: &str, name: &str, now: u64) {
        self.load(host);
        self.round += 1;
        // also before the first check
        if config(host).is_some_and(|c| c.lanes.iter().any(|(g, _)| g == group)) {
            let lane = self.lanes.entry(group.to_string()).or_default();
            let from = std::mem::replace(&mut lane.now, name.to_string());
            lane.overridden = true;
            lane.managed = Some(name.to_string());
            self.event(now, "override", group, &from, name, "chosen by hand", false);
            self.save(host);
        }
    }

    pub fn set_mode(&mut self, mode: Mode, now: u64) {
        self.round += 1;
        if mode != self.mode {
            self.mode = mode;
            // what the groups use now is where managing starts
            self.lanes.values_mut().for_each(|l| l.managed = None);
            self.event(now, "mode", "", "", mode.word(), "set by hand", true);
        }
    }

    pub fn set_lock(&mut self, group: &str, locked: bool, now: u64) {
        self.round += 1;
        let lane = self.lanes.entry(group.to_string()).or_default();
        lane.locked = locked;
        lane.overridden = false;
        lane.managed = None;
        self.event(now, "lock", group, "", "", if locked { "locked" } else { "unlocked" }, true);
    }

    /// One group after its probes. Gives the node to switch to.
    pub fn check(&mut self, group: &str, nodes: &[String], delays: &HashMap<String, u32>, current: &str, cfg: &Config, now: u64) -> Option<String> {
        let managed = self.mode == Mode::Managed;
        let lane = self.lanes.entry(group.to_string()).or_default();
        lane.now = current.to_string();
        // nothing answers: the line is down, not this node
        if delays.is_empty() {
            lane.delay = None;
            return None;
        }
        let mut seen = None;
        if managed && lane.managed.as_deref().is_some_and(|m| m != current) && !lane.locked && !lane.overridden {
            lane.overridden = true;
            seen = lane.managed.clone();
        }
        lane.managed = Some(current.to_string());
        let before = lane.recommended.take();
        let advice = decide(lane, nodes, delays, current, cfg, now);
        lane.recommended = advice.as_ref().map(|a| a.0.clone());
        let may = managed && !lane.locked && !lane.overridden;
        if let Some(from) = seen {
            self.event(now, "override", group, &from, current, "changed elsewhere", false);
        }
        let (to, reason) = advice?;
        if may {
            return Some(to);
        }
        if before.as_deref() != Some(to.as_str()) {
            self.event(now, "advice", group, current, &to, reason, false);
        }
        None
    }

    fn switched(&mut self, group: &str, from: &str, to: &str, ok: bool, now: u64) {
        let Some(lane) = self.lanes.get_mut(group) else { return };
        let reason = if lane.fails >= FAILS { "the node was bad" } else { "a preferred node is well again" };
        if ok {
            lane.now = to.to_string();
            lane.managed = Some(to.to_string());
            lane.recommended = None;
            lane.switched = now;
            lane.fails = 0;
            lane.better = 0;
        }
        self.event(now, "switch", group, from, to, reason, ok);
    }

    fn load(&mut self, host: &Host) {
        if std::mem::replace(&mut self.loaded, true) {
            return;
        }
        let Ok(text) = host.try_read_bounded(&format!("/{STATE}"), FILE_BYTES) else { return };
        let Ok(v) = serde_json::from_str::<Value>(&text) else { return };
        self.mode = v["mode"].as_str().and_then(Mode::of).unwrap_or_default();
        self.warm.restore(&v["warm"]);
        for (group, l) in v["lanes"].as_object().into_iter().flatten().take(LANES) {
            let lane = self.lanes.entry(group.clone()).or_default();
            lane.locked = l["locked"] == true;
            lane.overridden = l["overridden"] == true;
        }
        self.events = v["events"].as_array().into_iter().flatten().take(EVENTS).cloned().collect();
    }

    fn save(&self, host: &Host) {
        let lanes: serde_json::Map<String, Value> = self.lanes.iter().map(|(g, l)| (g.clone(), json!({"locked": l.locked, "overridden": l.overridden}))).collect();
        proxy_traffic::write(host, STATE, &json!({"mode": self.mode.word(), "lanes": lanes, "events": self.events, "warm": self.warm.stored()}).to_string());
    }
}

fn config(host: &Host) -> Option<Config> {
    parse_config(&host.try_read_bounded(&format!("/{CONFIG}"), FILE_BYTES).ok()?)
}

/// Beside the traffic counting: slow tests must not leave holes there.
pub(in crate::server) fn watch(sh: &Arc<Shared>) {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(5));
        tick(sh, proxy::now());
    }
}

/// Checks the configured groups when it is time to.
pub(super) fn tick(sh: &Arc<Shared>, now: u64) {
    let Some(cfg) = config(&sh.host) else { return };
    let mut round = {
        let mut e = lock(&sh.api.proxy.autopilot);
        e.load(&sh.host);
        let forced = std::mem::take(&mut e.probe_now);
        if !forced && (e.mode == Mode::Paused || now.saturating_sub(e.checked) < cfg.every_s) {
            return;
        }
        e.checked = now;
        e.round
    };
    let Some(core) = Mihomo::find(sh) else { return };
    let Ok(proxies) = core.get("/proxies") else { return };
    let (groups, _) = proxy::groups(&proxies);
    for (group, wanted) in &cfg.lanes {
        // only a group switched by hand can be switched
        let Some(g) = groups.iter().find(|g| g["name"] == group.as_str() && g["type"] == "Selector") else { continue };
        let offered: Vec<&str> = g["all"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let nodes: Vec<String> = if wanted.is_empty() {
            offered.iter().filter(|n| proxy_traffic::proxied(n)).take(NODES).map(|n| n.to_string()).collect()
        } else {
            wanted.iter().filter(|n| offered.contains(&n.as_str())).cloned().collect()
        };
        let current = g["now"].as_str().unwrap_or("").to_string();
        if current.is_empty() || nodes.is_empty() {
            continue;
        }
        let mut delays = HashMap::new();
        // without an answer about the node in use, nothing is concluded
        match core.delay(&current, &cfg.test_url) {
            Ok(Some(d)) => {
                delays.insert(current.clone(), d);
            }
            Ok(None) => {}
            Err(_) => continue,
        }
        for n in &nodes {
            if *n != current {
                if let Ok(Some(d)) = core.delay(n, &cfg.test_url) {
                    delays.insert(n.clone(), d);
                }
            }
        }
        measure(sh, &cfg, &nodes, now);
        let mut e = lock(&sh.api.proxy.autopilot);
        if let Some(w) = &cfg.warm {
            // what answers but gives too little counts as too slow
            for (n, d) in delays.iter_mut() {
                if e.warm.slow(n, w, now) {
                    *d = (*d).max(cfg.max_ms.saturating_add(1));
                }
            }
        }
        // the user, or another check, changed something while the probes ran
        if e.round != round {
            return;
        }
        let before = e.events.front().cloned();
        if let Some(to) = e.check(group, &nodes, &delays, &current, &cfg, now) {
            // asked while holding the lock, so that a change by the user cannot slip in between
            let ok = core.select(group, &to).is_ok();
            e.switched(group, &current, &to, ok, now);
            // a check running beside this one has read the group before the switch
            e.round += 1;
            round = e.round;
            sh.api.proxy.changed();
        }
        if e.events.front() != before.as_ref() {
            e.save(&sh.host);
        }
    }
}

/// Bandwidth probes of the nodes that are due, while no speed test runs.
fn measure(sh: &Shared, cfg: &Config, nodes: &[String], now: u64) {
    let Some(w) = &cfg.warm else { return };
    for node in nodes {
        let Some(port) = w.ports.get(node) else { continue };
        if sh.speed.lock().unwrap_or_else(|e| e.into_inner()).running.is_some() {
            return;
        }
        {
            let mut e = lock(&sh.api.proxy.autopilot);
            if !e.warm.reserve(node, w, now) {
                continue;
            }
            // on disk before the bytes are used
            e.save(&sh.host);
        }
        let (used, sample) = warm::probe(sh, &w.url, *port);
        let mut e = lock(&sh.api.proxy.autopilot);
        e.warm.result(node, used, sample, w, now);
        e.save(&sh.host);
    }
}

fn snapshot(sh: &Shared) -> Value {
    let cfg = config(&sh.host);
    let mut e = lock(&sh.api.proxy.autopilot);
    e.load(&sh.host);
    let lanes: Vec<Value> = cfg.iter().flat_map(|c| &c.lanes)
        .map(|(group, nodes)| {
            let l = e.lanes.get(group).cloned().unwrap_or_default();
            json!({"group": group, "nodes": nodes, "now": l.now, "recommended": l.recommended, "delay": l.delay, "locked": l.locked, "overridden": l.overridden})
        })
        .collect();
    let now = proxy::now();
    let events: Vec<Value> = e.events.iter().map(|ev| {
        let mut ev = ev.clone();
        ev["age_s"] = json!(now.saturating_sub(ev["at"].as_u64().unwrap_or(now)));
        ev
    }).collect();
    json!({"available": true, "configured": cfg.is_some(), "mode": e.mode.word(), "lanes": lanes, "events": events,
        "checked_s": (e.checked > 0).then(|| now.saturating_sub(e.checked)),
        "warm": cfg.as_ref().and_then(|c| c.warm.as_ref()).map(|w| json!({"used": e.warm.used, "budget": w.budget,
            "nodes": w.ports.keys().map(|n| { let s = e.warm.nodes.get(n).cloned().unwrap_or_default();
                json!({"name": n, "ttfb_ms": s.ttfb_ms, "mbps": s.mbps, "slow": e.warm.slow(n, w, now)}) }).collect::<Vec<_>>()}))})
}

pub(super) fn get(sh: &Shared, path: &str) -> Option<Answer> {
    (path == "/api/autopilot").then(|| Ok(Reply::json(snapshot(sh))))
}

pub(super) fn post(sh: &Arc<Shared>, path: &str, body: &Value, from: IpAddr) -> Option<Result<(), String>> {
    let rest = path.strip_prefix("/api/autopilot/")?;
    if !["mode", "probe", "lock"].contains(&rest) {
        return None;
    }
    Some(act(sh, rest, body, from))
}

fn act(sh: &Arc<Shared>, what: &str, body: &Value, from: IpAddr) -> Result<(), String> {
    let cfg = config(&sh.host).ok_or(NOT_SET_UP)?;
    let now = proxy::now();
    match what {
        "mode" => {
            let mode = body["mode"].as_str().and_then(Mode::of).ok_or("unknown request")?;
            if mode == Mode::Managed {
                super::safety::confirmed(sh, body, "nikki-op", "autopilot-managed", from)?;
            }
            let mut e = lock(&sh.api.proxy.autopilot);
            e.load(&sh.host);
            e.set_mode(mode, now);
            e.save(&sh.host);
        }
        "lock" => {
            let group = body["group"].as_str().unwrap_or("");
            if !cfg.lanes.iter().any(|(g, _)| g == group) {
                return Err("unknown request".into());
            }
            let mut e = lock(&sh.api.proxy.autopilot);
            e.load(&sh.host);
            e.set_lock(group, body["locked"] == true, now);
            e.save(&sh.host);
        }
        _ => {
            lock(&sh.api.proxy.autopilot).probe_now = true;
            let other = sh.clone();
            crate::server::background(move || tick(&other, proxy::now()))?;
        }
    }
    Ok(())
}
