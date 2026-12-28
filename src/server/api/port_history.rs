//! for six hours, kept like that of the WAN
//! (`server::wan`), as JSON lines: `{"b": boot, "s": slot, "w": wall, "p": {port: [rx, tx]}}`.
//!
//! Every sample goes to `/tmp` (memory), so it survives a restart of the agent. Once an hour
//! the new lines are appended to `/etc/rustylab`, rotated into one older file, so it survives a
//! restart of the router without wearing the flash. Within one start of the router a slot
//! counts the uptime, which does not jump when the clock is set; lines of an earlier start are
//! placed by the wall clock.

use super::journal::CLOCK_SET;
use crate::server::Host;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::Path;

pub(super) const STEP_S: u64 = 30;
/// Six hours of samples.
const KEPT: u64 = 720;
pub(super) const MAX_PORTS: usize = 32;
const TMP: &str = "tmp/rustylab-ports.jsonl";
const FLASH: &str = "etc/rustylab/port-history.jsonl";
const FLASH_EVERY: u64 = 3600 / STEP_S;
/// Of each of the two files on flash and of the one in memory: one of them holds six hours of
/// about nine ports.
const FILE_BYTES: u64 = 192 * 1024;

/// What a port received and sent in Mbps.
type Speed = (Option<f32>, Option<f32>);
type Row = BTreeMap<String, Speed>;

#[derive(Default)]
pub(super) struct History {
    /// Uptime of the reading before, and its byte counters.
    at: Option<f64>,
    counted: HashMap<String, (Option<u64>, Option<u64>)>,
    /// This start of the router, by slot of uptime.
    rows: BTreeMap<u64, Row>,
    /// Earlier starts, by slot of the wall clock. Their age is worked out when asked, so it
    /// comes right once the clock is set.
    before: BTreeMap<u64, Row>,
    /// The first slot of this start that is not on flash yet.
    unsaved: u64,
    /// The first slot that is not in the file in memory yet.
    kept: u64,
}

pub(super) fn valid_port(s: &str) -> bool {
    !s.is_empty() && s.len() <= 15 && !s.starts_with('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

fn short(boot: &str) -> &str {
    boot.get(..8).unwrap_or(boot)
}

fn line(boot: &str, slot: u64, wall: Option<u64>, row: &Row) -> String {
    let hundredth = |v: Option<f32>| v.map(|v| (v as f64 * 100.0).round() / 100.0);
    let ports: Map<String, Value> = row.iter().map(|(name, s)| (name.clone(), json!([hundredth(s.0), hundredth(s.1)]))).collect();
    let mut v = json!({"b": short(boot), "s": slot, "p": ports});
    if let Some(wall) = wall {
        v["w"] = wall.into();
    }
    format!("{v}\n")
}

impl History {
    /// One reading of the counters of `names`, `now` seconds after the router started.
    pub(super) fn sample(&mut self, h: &Host, names: &[String], now: f64) {
        let last = self.at.replace(now);
        let secs = last.map(|t| now - t).filter(|s| (1.0..120.0).contains(s));
        let mut row = Row::new();
        for name in names.iter().take(MAX_PORTS) {
            let count = |k: &str| h.read(&format!("sys/class/net/{name}/statistics/{k}")).and_then(|t| t.trim().parse::<u64>().ok());
            let read = (count("rx_bytes"), count("tx_bytes"));
            let old = self.counted.insert(name.clone(), read);
            let speed = |new: Option<u64>, old: Option<u64>| Some((new?.checked_sub(old?)? as f64 * 8.0 / 1e6 / secs?) as f32);
            if let Some(old) = old.filter(|_| secs.is_some()) {
                row.insert(name.clone(), (speed(read.0, old.0), speed(read.1, old.1)));
            }
        }
        let slot = now as u64 / STEP_S;
        if row.values().any(|s| s.0.is_some() || s.1.is_some()) {
            // the reading is a little later each time: fill the slot it stepped over
            if last.is_some_and(|t| t as u64 / STEP_S + 2 == slot) {
                self.rows.insert(slot - 1, row.clone());
            }
            self.rows.insert(slot, row);
        }
        self.rows = self.rows.split_off(&slot.saturating_sub(KEPT - 1));
    }

    /// The samples of one port, oldest first, up to now; `null` where nothing was measured.
    pub(super) fn json(&self, now: f64, wall: u64, port: &str) -> Value {
        let current = now as u64 / STEP_S;
        // by age in steps
        let mut all: BTreeMap<u64, &Row> = BTreeMap::new();
        for (&slot, row) in &self.before {
            let at = slot * STEP_S;
            // from before this start, so older than it
            if at <= wall && (wall - at) as f64 >= now - STEP_S as f64 && (wall - at) / STEP_S < KEPT {
                all.insert((wall - at) / STEP_S, row);
            }
        }
        all.extend(self.rows.range(current.saturating_sub(KEPT - 1)..=current).map(|(slot, row)| (current - slot, row)));
        let oldest = all.keys().next_back().copied();
        // the running step may not have been read yet
        let newest = u64::from(!all.contains_key(&0));
        let samples: Vec<Value> = oldest.map_or_else(Vec::new, |oldest| {
            (newest..=oldest).rev().map(|age| all.get(&age).and_then(|r| r.get(port)).map_or(Value::Null, |s| json!([s.0, s.1]))).collect()
        });
        json!({"port": port, "step_s": STEP_S, "samples": samples})
    }

    /// Called after `sample`. `boot`: `None` when the uptime is not known, then nothing is written.
    pub(super) fn save(&mut self, h: &Host, now: f64, wall: u64, boot: Option<&str>) {
        let Some(boot) = boot else { return };
        let slot = now as u64 / STEP_S;
        // a slot filled afterwards goes in too
        let new: String = self.rows.range(self.kept..).map(|(s, r)| line(boot, *s, None, r)).collect();
        if !new.is_empty() {
            keep(&h.root.join(TMP), &new, || self.rows.iter().map(|(s, r)| line(boot, *s, None, r)).collect());
            self.kept = slot + 1;
        }
        let Some((&first, _)) = self.rows.range(self.unsaved..).next() else { return };
        // lines on flash are not corrected later: wait for the clock to be set
        if slot < first + FLASH_EVERY || wall < CLOCK_SET {
            return;
        }
        let mut text: Vec<String> = self.rows.range(first..).map(|(&s, r)| line(boot, s, Some(wall.saturating_sub((now as u64).saturating_sub(s * STEP_S))), r)).collect();
        // more than a file holds: the newest
        let mut size = 0;
        let fits = text.iter().rev().take_while(|l| {
            size += l.len() as u64;
            size < FILE_BYTES
        });
        let skip = text.len() - fits.count();
        text.drain(..skip);
        append(h, &text.concat());
        // also when it failed: not again every 30 s
        self.unsaved = slot + 1;
    }

    /// Reads back both places. Lines that cannot be understood are left out.
    pub(super) fn load(&mut self, h: &Host, now: f64, boot: &str) {
        let current = now as u64 / STEP_S;
        for (name, flash) in [(format!("{FLASH}.1"), true), (FLASH.to_string(), true), (TMP.to_string(), false)] {
            let mut text = Vec::new();
            let Ok(file) = std::fs::File::open(h.root.join(name)) else { continue };
            if file.take(2 * FILE_BYTES).read_to_end(&mut text).is_err() {
                continue;
            }
            for v in text.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice::<Value>(l).ok()) {
                let row: Row = v["p"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(name, _)| valid_port(name))
                    .take(MAX_PORTS)
                    .map(|(name, s)| {
                        let speed = |v: &Value| v.as_f64().filter(|n| *n >= 0.0).map(|n| n as f32);
                        (name.clone(), (speed(&s[0]), speed(&s[1])))
                    })
                    .collect();
                if row.is_empty() {
                    continue;
                }
                if v["b"] == short(boot) {
                    let Some(slot) = v["s"].as_u64().filter(|s| *s <= current) else { continue };
                    if flash {
                        self.unsaved = self.unsaved.max(slot + 1);
                    } else {
                        self.kept = self.kept.max(slot + 1);
                    }
                    if slot + KEPT > current {
                        self.rows.insert(slot, row);
                    }
                } else if let Some(wall) = v["w"].as_u64().filter(|w| flash && *w < u32::MAX as u64 * STEP_S) {
                    self.before.insert(wall / STEP_S, row);
                }
            }
        }
        while self.before.len() as u64 > KEPT {
            self.before.pop_first();
        }
    }
}

/// The file in memory: more lines, or written anew when it has grown too large. A link
/// planted in its place is not written through.
fn keep(path: &Path, lines: &str, all: impl FnOnce() -> String) {
    let usable = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() + lines.len() as u64 <= FILE_BYTES);
    if usable {
        let _ = std::fs::OpenOptions::new().append(true).open(path).and_then(|mut f| f.write_all(lines.as_bytes()));
        return;
    }
    let mut text = all();
    // three quarters full at most, so that it is not written anew at every line
    while text.len() as u64 > FILE_BYTES * 3 / 4 {
        let cut = text.len() / 4;
        let Some(end) = text.as_bytes()[cut..].iter().position(|b| *b == b'\n') else { break };
        text.drain(..cut + end + 1);
    }
    let _ = std::fs::remove_file(path);
    let _ = std::fs::OpenOptions::new().write(true).create_new(true).open(path).and_then(|mut f| f.write_all(text.as_bytes()));
}

/// Appends to the file on flash; a full one becomes the older one.
fn append(h: &Host, text: &str) {
    let path = h.root.join(FLASH);
    let _ = std::fs::create_dir_all(h.root.join("etc/rustylab"));
    if std::fs::metadata(&path).is_ok_and(|m| m.len() + text.len() as u64 > FILE_BYTES) {
        let _ = std::fs::rename(&path, h.root.join(format!("{FLASH}.1")));
    }
    // a line torn by a power cut would take the next one with it
    let torn = std::fs::read(&path).is_ok_and(|t| t.last().is_some_and(|b| *b != b'\n'));
    let _ = std::fs::OpenOptions::new().append(true).create(true).open(&path).and_then(|mut f| f.write_all(format!("{}{text}", if torn { "\n" } else { "" }).as_bytes()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::testkit::{auth, host, Rec};

    const WALL: u64 = 1_800_000_000;

    fn machine(tag: &str) -> Host {
        let h = host(tag, Box::new(Rec(Default::default())), Default::default());
        for dir in [TMP, FLASH] {
            let _ = std::fs::remove_file(h.root.join(dir));
        }
        let _ = std::fs::remove_file(h.root.join(format!("{FLASH}.1")));
        std::fs::create_dir_all(h.root.join("tmp")).unwrap();
        std::fs::create_dir_all(h.root.join("sys/class/net/lan1/statistics")).unwrap();
        h
    }

    /// The agent reading every 30 s from `from` to `to`: 1 Mbps received, nothing sent.
    fn run(history: &mut History, h: &Host, from: u64, to: u64, boot: &str) {
        for t in (from..=to).step_by(STEP_S as usize) {
            for (file, n) in [("rx_bytes", t * 125_000), ("tx_bytes", 0)] {
                std::fs::write(h.root.join(format!("sys/class/net/lan1/statistics/{file}")), n.to_string()).unwrap();
            }
            history.sample(h, &["lan1".to_string()], t as f64);
            history.save(h, t as f64, WALL + t, Some(boot));
        }
    }

    fn loaded(h: &Host, now: f64, boot: &str) -> History {
        let mut history = History::default();
        history.load(h, now, boot);
        history
    }

    fn samples(history: &History, now: f64, wall: u64) -> Vec<Value> {
        history.json(now, wall, "lan1")["samples"].as_array().unwrap().clone()
    }

    fn flash_lines(h: &Host) -> usize {
        std::fs::read_to_string(h.root.join(FLASH)).map_or(0, |t| t.lines().count())
    }

    #[test]
    fn a_restart_of_the_agent_leaves_a_gap_and_no_second_flash_write() {
        let h = machine("ports-agent");
        let mut first = History::default();
        run(&mut first, &h, 0, 1800, "a");
        assert_eq!(flash_lines(&h), 0, "not before an hour");
        let mut second = loaded(&h, 1900.0, "a");
        assert_eq!(samples(&second, 1800.0, WALL).iter().filter(|s| !s.is_null()).count(), 60);
        run(&mut second, &h, 1920, 3660, "a");
        assert_eq!(flash_lines(&h), 117, "an hour after the first sample");
        // the first reading after the start has no speed, and it was away before that
        let all = samples(&second, 3660.0, WALL);
        assert_eq!((all.len(), all.iter().filter(|s| s.is_null()).count()), (122, 4));
        assert_eq!(all.last(), Some(&json!([1.0, 0.0])));
        // another restart does not write them again
        let mut third = loaded(&h, 3700.0, "a");
        run(&mut third, &h, 3720, 5400, "a");
        assert_eq!(flash_lines(&h), 117);
    }

    #[test]
    fn a_restart_of_the_router_places_the_samples_by_the_clock() {
        let h = machine("ports-router");
        run(&mut History::default(), &h, 0, 3660, "a");
        std::fs::remove_file(h.root.join(TMP)).unwrap();
        let back = loaded(&h, 60.0, "b");
        let all = samples(&back, 60.0, WALL + 4260);
        // ten minutes between the last sample and now, the oldest at its age
        assert_eq!(all.len() as u64, (4260 - 30) / STEP_S);
        assert_eq!((&all[0], all.last()), (&json!([1.0, 0.0]), Some(&Value::Null)));
        assert!(samples(&back, 60.0, 100).is_empty(), "a clock that was not set shows nothing");
        assert!(samples(&back, 60.0, WALL + 90_000).is_empty(), "too old");
    }

    #[test]
    fn a_skipped_slot_is_filled_and_a_long_stop_is_not() {
        let h = machine("ports-gap");
        let mut history = History::default();
        run(&mut history, &h, 0, 60, "a");
        run(&mut history, &h, 120, 120, "a");
        run(&mut history, &h, 600, 630, "a");
        let all = samples(&history, 630.0, WALL);
        assert_eq!((all.len(), all.iter().filter(|s| !s.is_null()).count()), (21, 5));
        // the filled slot is there after a restart of the agent too
        assert_eq!(samples(&loaded(&h, 630.0, "a"), 630.0, WALL), all);
    }

    #[test]
    fn the_files_stay_small_and_hold_six_hours_and_survive_a_torn_line() {
        let h = machine("ports-size");
        let mut history = History::default();
        run(&mut history, &h, 0, 40 * 3600, "a");
        for name in [TMP.to_string(), FLASH.to_string(), format!("{FLASH}.1")] {
            let size = std::fs::metadata(h.root.join(&name)).unwrap().len();
            assert!(size <= FILE_BYTES, "{name}: {size}");
        }
        std::fs::remove_file(h.root.join(TMP)).unwrap();
        let last = WALL + 40 * 3600;
        let kept = |wall| samples(&loaded(&h, 30.0, "b"), 30.0, wall).iter().filter(|s| !s.is_null()).count();
        assert!(kept(last) >= 600, "all but the last hour: {}", kept(last));
        let torn = std::fs::OpenOptions::new().append(true).open(h.root.join(FLASH)).and_then(|mut f| f.write_all(br#"{"b":"a","s":9"#));
        torn.unwrap();
        append(&h, &line("c", 1, Some(last + 300), &Row::from([("lan1".to_string(), (Some(7.0), None))])));
        assert!(samples(&loaded(&h, 30.0, "b"), 30.0, last + 330).contains(&json!([7.0, null])));
    }

    #[test]
    fn an_unset_clock_writes_nothing_to_flash() {
        let h = machine("ports-clock");
        let mut history = History::default();
        run(&mut history, &h, 0, 3660, "a");
        std::fs::remove_file(h.root.join(FLASH)).unwrap();
        history.unsaved = 0;
        history.save(&h, 3660.0, 100, Some("a"));
        history.save(&h, 3660.0, WALL, None);
        assert_eq!(flash_lines(&h), 0);
    }

    #[test]
    fn an_agent_started_again_answers_with_what_was_there() {
        let h = machine("ports-http");
        run(&mut History::default(), &h, 3000, 3600, "");
        let (addr, _) = crate::server::start(h, "pw".into(), "127.0.0.1:0").unwrap();
        let url = format!("http://{addr}/api/hardware/history?port=lan1");
        let v: Value = crate::http::get(&url).set("Authorization", &auth("pw")).call().unwrap().into_json().unwrap();
        assert_eq!(v["samples"].as_array().unwrap().iter().filter(|s| !s.is_null()).count(), 20);
    }
}
