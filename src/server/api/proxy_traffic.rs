//! What went through the proxy core, counted from its connection list: per hour for a day,
//!
//! Only what Mihomo carries is counted, and a connection's last bytes before it closes are
//! missed. The hours and the running day lie in `/tmp` (memory on OpenWrt); finished days go
//! to `/etc/rustylab`, one write a day.

use super::proxy_apps::category;
use super::proxy_direct::Delta;
use crate::server::Host;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::Write;

const TODAY: &str = "tmp/rustylab-proxy-traffic.jsonl";
const DAYS: &str = "etc/rustylab/proxy-days.jsonl";
const FILE_BYTES: u64 = 4 << 20;
const STORE_EVERY: u64 = 300;
/// Names per list and period; the rest is counted together.
const KEYS: usize = 200;
const TOP: usize = 12;
const DIMS: [&str; 8] = ["domains", "rules", "exits", "clients", "countries", "groups", "proxied", "places"];
/// Countries told to a page, and names told of each.
const COUNTRIES: usize = 60;
const PLACES: usize = 6;
/// Names per list kept of a finished day: ninety of them go to the router's flash.
const DAY_KEYS: usize = 50;
/// Looks kept for the live chart.
const HISTORY: usize = 160;
const TRACKED: usize = 4096;
/// Rates of a connection list older than this are not the current ones.
const RATE_GAP: u64 = 30;

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Count {
    up: u64,
    down: u64,
    conns: u64,
    proxied: bool,
}

#[derive(Clone, Default)]
struct Bucket {
    proxy: (u64, u64),
    direct: (u64, u64),
    dims: [HashMap<String, Count>; 8],
    /// Up and down past the core; `None`: not measured.
    past: Option<(u64, u64)>,
}

impl Bucket {
    fn add(&mut self, dim: usize, key: &str, c: Count) {
        let map = &mut self.dims[dim];
        let key = if map.contains_key(key) || map.len() < KEYS { key } else { "" };
        let e = map.entry(key.to_string()).or_default();
        e.up = e.up.saturating_add(c.up);
        e.down = e.down.saturating_add(c.down);
        e.conns = e.conns.saturating_add(c.conns);
        e.proxied |= c.proxied;
    }

    fn merge(&mut self, o: &Bucket) {
        self.proxy = (self.proxy.0 + o.proxy.0, self.proxy.1 + o.proxy.1);
        self.direct = (self.direct.0 + o.direct.0, self.direct.1 + o.direct.1);
        if let Some((u, d)) = o.past {
            let p = self.past.get_or_insert((0, 0));
            *p = (p.0 + u, p.1 + d);
        }
        for (dim, map) in o.dims.iter().enumerate() {
            for (k, c) in map {
                self.add(dim, k, *c);
            }
        }
    }

    fn line(&self, at: u64, keep: usize) -> String {
        let dims: Vec<Value> = self.dims.iter().map(|m| Value::Object(busiest(m, keep).into_iter().map(|(k, c)| (k.clone(), json!([c.up, c.down, c.conns, c.proxied]))).collect::<Map<_, _>>())).collect();
        let mut v = json!({"at": at, "p": [self.proxy.0, self.proxy.1], "d": [self.direct.0, self.direct.1], "dims": dims});
        if let Some(b) = self.past {
            v["b"] = json!([b.0, b.1]);
        }
        format!("{v}\n")
    }

    fn parse(line: &str) -> Option<(u64, Bucket)> {
        let v: Value = serde_json::from_str(line).ok()?;
        let pair = |v: &Value| Some((v[0].as_u64()?, v[1].as_u64()?));
        let mut b = Bucket { proxy: pair(&v["p"])?, direct: pair(&v["d"])?, ..Bucket::default() };
        b.past = pair(&v["b"]);
        for (dim, map) in v["dims"].as_array()?.iter().take(DIMS.len()).enumerate() {
            for (k, c) in map.as_object()?.iter().take(KEYS + 1) {
                b.add(dim, k, Count { up: c[0].as_u64()?, down: c[1].as_u64()?, conns: c[2].as_u64()?, proxied: c[3] == true });
            }
        }
        Some((v["at"].as_u64()?, b))
    }
}

/// The names with the most bytes, `keep` of them.
fn busiest(m: &HashMap<String, Count>, keep: usize) -> Vec<(&String, &Count)> {
    let mut all: Vec<(&String, &Count)> = m.iter().collect();
    all.sort_by(|a, b| (b.1.up + b.1.down).cmp(&(a.1.up + a.1.down)).then(a.0.cmp(b.0)));
    all.truncate(keep);
    all
}

#[derive(Default)]
pub struct Sampler {
    loaded: bool,
    stored: u64,
    /// Hours since 1970, the last day of them.
    hours: BTreeMap<u64, Bucket>,
    /// Days since 1970 (UTC).
    days: BTreeMap<u64, Bucket>,
    /// Bytes of each open connection at the last look.
    seen: HashMap<String, (u64, u64)>,
    at: u64,
    pub answering: bool,
    pub memory: Option<u64>,
    conns: Vec<Value>,
    /// The last look had one close before it, so speeds could be told.
    rated: bool,
    /// Proxy upload and download in bytes per second, one per look; `None`: not measured.
    history: VecDeque<Option<(u64, u64)>>,
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

/// The country the core knows for the destination, if any.
fn country(meta: &Value) -> Option<String> {
    let g = &meta["destinationGeoIP"];
    let code = g.as_str().or_else(|| g[0].as_str())?;
    (code.len() == 2 && code.bytes().all(|b| b.is_ascii_alphabetic())).then(|| code.to_ascii_uppercase())
}

pub fn blocked(node: &str) -> bool {
    node.to_ascii_uppercase().starts_with("REJECT")
}

pub fn proxied(node: &str) -> bool {
    !node.is_empty() && !node.eq_ignore_ascii_case("DIRECT") && !blocked(node)
}

impl Sampler {
    /// Takes in one answer of `/connections`; `None`: the core did not answer. The first look,
    /// also after a silence, only remembers the counters.
    pub fn take(&mut self, answer: Option<&Value>, now: u64) {
        let baseline = !self.answering;
        let Some(answer) = answer else {
            self.answering = false;
            self.conns.clear();
            self.seen.clear();
            self.memory = None;
            self.record(None);
            return;
        };
        let gap = now.saturating_sub(self.at);
        self.answering = true;
        self.at = now;
        self.rated = !baseline && (1..=RATE_GAP).contains(&gap);
        let rated = self.rated;
        self.memory = answer["memory"].as_u64().filter(|m| *m > 0);
        let hour = self.hours.entry(now / 3600).or_default();
        let day = self.days.entry(now / 86400).or_default();
        let mut open = HashSet::new();
        self.conns.clear();
        for c in answer["connections"].as_array().into_iter().flatten().take(TRACKED) {
            let id = text(c, "id");
            if id.is_empty() {
                continue;
            }
            let meta = &c["metadata"];
            let (up, down) = (c["upload"].as_u64().unwrap_or(0), c["download"].as_u64().unwrap_or(0));
            // Mihomo lists the chain from the node outwards
            let chain: Vec<&str> = c["chains"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let node = chain.first().copied().unwrap_or("");
            let host = Some(text(meta, "host")).filter(|h| !h.is_empty()).or_else(|| Some(text(meta, "sniffHost")).filter(|h| !h.is_empty())).unwrap_or(text(meta, "destinationIP"));
            let rule = [text(c, "rule"), text(c, "rulePayload")].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(",");
            let before = self.seen.get(id).copied();
            // a counter that went back starts over
            let delta = match before {
                Some((u, d)) if up >= u && down >= d => (up - u, down - d),
                Some(_) => (0, 0),
                None if baseline => (0, 0),
                None => (up, down),
            };
            let rate = |d: u64| (before.is_some() && rated).then(|| d / gap.max(1));
            self.seen.insert(id.to_string(), (up, down));
            open.insert(id.to_string());
            if !blocked(node) && (delta != (0, 0) || (before.is_none() && !baseline)) {
                let count = Count { up: delta.0, down: delta.1, conns: (before.is_none() && !baseline) as u64, proxied: proxied(node) };
                let land = country(meta);
                for b in [&mut *hour, &mut *day] {
                    let sum = if proxied(node) { &mut b.proxy } else { &mut b.direct };
                    *sum = (sum.0 + delta.0, sum.1 + delta.1);
                    let keys = [host, &rule, node, text(meta, "sourceIP"), land.as_deref().unwrap_or("?")];
                    for (dim, key) in keys.iter().enumerate().filter(|(_, k)| !k.is_empty()) {
                        b.add(dim, key, count);
                    }
                    let code = keys[4];
                    if proxied(node) {
                        b.add(6, code, count);
                    }
                    if !host.is_empty() {
                        b.add(7, &format!("{code} {host}"), count);
                    }
                    // the groups the connection went through, above its node
                    for group in chain.iter().skip(1).take(8) {
                        b.add(5, group, count);
                    }
                }
            }
            let cut = |s: &str| s.chars().take(200).collect::<String>();
            self.conns.push(json!({
                "id": cut(id), "client": cut(text(meta, "sourceIP")), "host": cut(host),
                "port": meta["destinationPort"].as_str().map(cut).unwrap_or_else(|| meta["destinationPort"].as_u64().map_or_else(String::new, |p| p.to_string())),
                "network": cut(text(meta, "network")), "type": cut(text(meta, "type")), "rule": cut(&rule),
                "chain": chain.iter().take(8).map(|s| cut(s)).collect::<Vec<_>>(),
                "up": up, "down": down, "up_rate": rate(delta.0), "down_rate": rate(delta.1),
                "proxy": proxied(node), "blocked": blocked(node),
            }));
        }
        self.seen.retain(|id, _| open.contains(id));
        self.hours.retain(|h, _| *h + 24 > now / 3600);
        self.days.retain(|d, _| *d + 90 > now / 86400);
        let through = |k: &str| self.conns.iter().filter(|c| c["proxy"] == true).filter_map(|c| c[k].as_u64()).sum::<u64>();
        let sums = rated.then(|| (through("up_rate"), through("down_rate")));
        self.record(sums);
    }

    /// What went past the core since the last look.
    pub fn past(&mut self, deltas: &[Delta], now: u64) {
        let hour = self.hours.entry(now / 3600).or_default();
        let day = self.days.entry(now / 86400).or_default();
        for b in [hour, day] {
            let sum = b.past.get_or_insert((0, 0));
            *sum = (sum.0 + deltas.iter().map(|d| d.up).sum::<u64>(), sum.1 + deltas.iter().map(|d| d.down).sum::<u64>());
            for d in deltas {
                b.add(3, &d.client.to_string(), Count { up: d.up, down: d.down, conns: d.new as u64, proxied: false });
            }
        }
        self.hours.retain(|h, _| *h + 24 > now / 3600);
        self.days.retain(|d, _| *d + 90 > now / 86400);
    }

    fn record(&mut self, rate: Option<(u64, u64)>) {
        self.history.push_back(rate);
        while self.history.len() > HISTORY {
            self.history.pop_front();
        }
    }

    /// The busiest connections, and the rates of all of them.
    pub fn flows(&self, limit: usize) -> Value {
        let n = |c: &Value, k: &str| c[k].as_u64().unwrap_or(0);
        let mut rates = [0u64; 4];
        for c in &self.conns {
            let i = if c["proxy"] == true { 0 } else { 2 };
            rates[i] += n(c, "up_rate");
            rates[i + 1] += n(c, "down_rate");
        }
        let mut all: Vec<&Value> = self.conns.iter().collect();
        all.sort_by_key(|c| std::cmp::Reverse((n(c, "up_rate") + n(c, "down_rate"), n(c, "up") + n(c, "down"))));
        all.truncate(limit);
        json!({"available": true, "total": self.conns.len(), "conns": all,
            "history": self.history,
            "proxy_up_rate": self.rated.then_some(rates[0]), "proxy_down_rate": self.rated.then_some(rates[1]),
            "direct_up_rate": self.rated.then_some(rates[2]), "direct_down_rate": self.rated.then_some(rates[3])})
    }

    pub fn report(&self, window: &str, now: u64) -> Value {
        let (window, days) = match window {
            "7d" => ("7d", 7),
            "30d" => ("30d", 30),
            "90d" => ("90d", 90),
            _ => ("24h", 0),
        };
        let mut sum = Bucket::default();
        let since = if days == 0 {
            let first = self.hours.range((now / 3600).saturating_sub(23)..).map(|(h, _)| h * 3600).next();
            self.hours.range((now / 3600).saturating_sub(23)..).for_each(|(_, b)| sum.merge(b));
            first
        } else {
            let from = (now / 86400).saturating_sub(days - 1);
            self.days.range(from..).for_each(|(_, b)| sum.merge(b));
            self.days.range(from..).map(|(d, _)| d * 86400).next()
        };
        let mut out = json!({"available": true, "window": window,
            // how long ago the oldest counted period began; without one nothing was counted
            "since_s": since.map(|s| now.saturating_sub(s)),
            "proxy_up": sum.proxy.0, "proxy_down": sum.proxy.1, "direct_up": sum.direct.0, "direct_down": sum.direct.1});
        out["past"] = sum.past.map_or(Value::Null, |(u, d)| json!({"up": u, "down": d}));
        let mut apps: HashMap<&str, u64> = HashMap::new();
        for (domain, c) in sum.dims[0].iter().filter(|(k, _)| !k.is_empty()) {
            *apps.entry(category(domain)).or_default() += c.up + c.down;
        }
        let mut apps: Vec<(&str, u64)> = apps.into_iter().filter(|a| a.1 > 0).collect();
        apps.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        out["apps"] = apps.iter().map(|(k, n)| json!({"key": k, "bytes": n})).collect();
        for (dim, name) in DIMS.iter().enumerate().take(6) {
            let mut all: Vec<(&String, &Count)> = sum.dims[dim].iter().filter(|(k, _)| !k.is_empty()).collect();
            all.sort_by(|a, b| (b.1.up + b.1.down).cmp(&(a.1.up + a.1.down)).then(a.0.cmp(b.0)));
            let keep = if dim == 4 { COUNTRIES } else { TOP };
            out[*name] = all.iter().take(keep).map(|(k, c)| json!({"key": k, "up": c.up, "down": c.down, "conns": c.conns, "proxy": c.proxied})).collect();
        }
        let places = busiest(&sum.dims[7], KEYS);
        for row in out["countries"].as_array_mut().into_iter().flatten() {
            let code = row["key"].as_str().unwrap_or("").to_string();
            row["proxied"] = json!(sum.dims[6].get(&code).map_or(0, |c| c.up + c.down));
            row["domains"] = places.iter()
                .filter_map(|(k, c)| Some((k.strip_prefix(&code)?.strip_prefix(' ')?, c)))
                .take(PLACES)
                .map(|(k, c)| json!({"key": k, "bytes": c.up + c.down}))
                .collect();
        }
        out
    }

    /// Reads what was stored, once.
    pub fn restore(&mut self, host: &Host, now: u64) {
        if std::mem::replace(&mut self.loaded, true) {
            return;
        }
        let read = |f: &str| host.try_read_bounded(&format!("/{f}"), FILE_BYTES).unwrap_or_default();
        for (at, b) in read(DAYS).lines().filter_map(Bucket::parse) {
            self.days.insert(at, b);
        }
        for line in read(TODAY).lines() {
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            if let Some((at, b)) = Bucket::parse(line) {
                if v["day"] == true { self.days.insert(at, b); } else { self.hours.insert(at, b); }
            }
        }
        self.hours.retain(|h, _| *h + 24 > now / 3600 && *h <= now / 3600);
        self.days.retain(|d, _| *d + 90 > now / 86400 && *d <= now / 86400);
    }

    pub fn store(&mut self, host: &Host, now: u64) {
        if now.saturating_sub(self.stored) < STORE_EVERY || self.days.is_empty() {
            return;
        }
        let new_day = self.stored / 86400 != now / 86400;
        self.stored = now;
        let today = now / 86400;
        let mut text: String = self.hours.iter().map(|(h, b)| b.line(*h, KEYS + 1)).collect();
        if let Some(b) = self.days.get(&today) {
            text.push_str(&b.line(today, KEYS + 1).replacen('{', "{\"day\":true,", 1));
        }
        write(host, TODAY, &text);
        // finished days survive a restart of the router
        if new_day {
            let done: String = self.days.range(..today).map(|(d, b)| b.line(*d, DAY_KEYS)).collect();
            if !done.is_empty() {
                write(host, DAYS, &done);
            }
        }
    }
}

/// Replaces a file of ours; a failure only costs history.
pub(super) fn write(host: &Host, file: &str, text: &str) {
    let path = host.root.join(file);
    let temp = path.with_extension("new");
    let done = path.parent().is_some_and(|p| std::fs::create_dir_all(p).is_ok())
        && std::fs::File::create(&temp).and_then(|mut f| f.write_all(text.as_bytes())).is_ok();
    if done {
        let _ = std::fs::rename(temp, path);
    }
}
