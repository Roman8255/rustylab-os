//! The speed of the internet line as the once-a-second sampler saw it: `/api/history/wan?secs=N`.
//!
//! Each second of the last hour and a mean per minute of the last day, so that a chart is full
//! after a reload, in another browser and after nobody was looking. Within one start of the
//! router, time is its uptime, which does not jump when the clock is set. Both are kept in
//! `/tmp` (memory); the minutes go to `/etc/rustylab` once an hour, so that they survive a
//! restart of the router without wearing the flash.

use super::host::Host;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};

const FINE: u64 = 3600;
const MINUTE: u64 = 60;
const DAY: u64 = 24 * 3600;
const TMP: &str = "tmp/rustylab-wan.json";
const FLASH: &str = "etc/rustylab/wan-history.json";
const TMP_EVERY: f64 = 30.0;
const FLASH_EVERY: f64 = 3600.0;
const FILE_BYTES: u64 = 1 << 19;

/// Upload and download in Mbps.
type Speeds = (f32, f32);

#[derive(Default)]
pub(super) struct Wan {
    /// By second of uptime.
    fine: BTreeMap<u64, Speeds>,
    /// By minute of uptime: the sums of the seconds and how many there are.
    minutes: BTreeMap<u64, (f64, f64, u32)>,
    /// Minutes of earlier starts, by minute of the wall clock. Their age is worked out when asked,
    /// so it comes right once the clock is set.
    before: BTreeMap<u64, Speeds>,
    last: Option<f64>,
    saved_tmp: f64,
    saved_flash: f64,
}

impl Wan {
    /// One reading: `speeds` is the mean since the reading before.
    pub(super) fn add(&mut self, now: f64, speeds: Option<Speeds>) {
        let last = self.last.replace(now);
        if let Some((up, down)) = speeds {
            // the sampler is a little slower than a second: fill the second it stepped over
            let from = last.filter(|t| now - t < 3.0).map_or(now as u64, |t| t as u64 + 1);
            for s in from.min(now as u64)..=now as u64 {
                if self.fine.insert(s, (up, down)).is_none() {
                    let m = self.minutes.entry(s / MINUTE).or_default();
                    (m.0, m.1, m.2) = (m.0 + up as f64, m.1 + down as f64, m.2 + 1);
                }
            }
        }
        let oldest = (now as u64).saturating_sub(FINE);
        self.fine = self.fine.split_off(&oldest);
        self.minutes = self.minutes.split_off(&((now as u64).saturating_sub(DAY) / MINUTE));
    }

    /// The speeds of the last `n` seconds, oldest first; `None` where nothing was measured.
    pub(super) fn recent(&self, now: f64, n: u64) -> Vec<Option<Speeds>> {
        let now = now as u64;
        let first = self.fine.keys().next().copied().unwrap_or(now + 1).max(now.saturating_sub(n.min(FINE).saturating_sub(1)));
        (first..=now).map(|s| self.fine.get(&s).copied()).collect()
    }

    /// The minutes of this start and of earlier ones by their age in minutes.
    fn by_age(&self, now: f64, wall: u64) -> BTreeMap<u64, Speeds> {
        let mut all = BTreeMap::new();
        for (&m, &v) in &self.before {
            // from before this start, so older than it
            let age = wall.saturating_sub((m + 1) * MINUTE);
            if age as f64 >= now.max(MINUTE as f64) - MINUTE as f64 && age < DAY && (m + 1) * MINUTE <= wall {
                all.insert(age / MINUTE, v);
            }
        }
        for (&m, &(up, down, n)) in &self.minutes {
            let age = (now - ((m + 1) * MINUTE) as f64).max(0.0) as u64;
            if n > 0 && age < DAY {
                all.insert(age / MINUTE, ((up / n as f64) as f32, (down / n as f64) as f32));
            }
        }
        all
    }

    pub(super) fn json(&self, now: f64, wall: u64, secs: u64) -> Value {
        let secs = secs.clamp(1, DAY);
        let point = |age: u64, v: Option<Speeds>| json!([age, v.map(|v| v.0), v.map(|v| v.1)]);
        if secs <= FINE {
            let all = self.recent(now, secs);
            let n = all.len() as u64;
            let points: Vec<Value> = all.into_iter().zip(0..).map(|(v, i)| point(n - 1 - i, v)).collect();
            return json!({"step": 1, "points": points});
        }
        let all = self.by_age(now, wall);
        let oldest = all.keys().next_back().copied().map(|a| a.min(secs / MINUTE - 1));
        let points: Vec<Value> = oldest.map_or_else(Vec::new, |o| (0..=o).rev().map(|a| point(a * MINUTE, all.get(&a).copied())).collect());
        json!({"step": MINUTE, "points": points})
    }

    fn tmp_text(&self, device: &str, boot: &str) -> String {
        let fine: Vec<Value> = self.fine.iter().map(|(s, v)| json!([s, v.0, v.1])).collect();
        let minutes: Vec<Value> = self.minutes.iter().map(|(m, v)| json!([m, v.0, v.1, v.2])).collect();
        json!({"device": device, "boot": boot, "fine": fine, "minutes": minutes, "flash": self.saved_flash}).to_string()
    }

    /// Minutes by the wall clock, for the file that outlives a restart of the router.
    fn flash_text(&self, now: f64, wall: u64, device: &str) -> String {
        let mut all: BTreeMap<u64, Speeds> = self.before.range(wall.saturating_sub(DAY) / MINUTE..).map(|(m, v)| (*m, *v)).collect();
        for (&m, &(up, down, n)) in &self.minutes {
            let at = wall.saturating_sub((now as u64).saturating_sub(m * MINUTE)) / MINUTE;
            if n > 0 {
                all.insert(at, ((up / n as f64) as f32, (down / n as f64) as f32));
            }
        }
        let tenth = |v: f32| (v as f64 * 100.0).round() / 100.0;
        let skip = all.len().saturating_sub((DAY / MINUTE) as usize);
        let minutes: Vec<Value> = all.into_iter().skip(skip).map(|(m, v)| json!([m, tenth(v.0), tenth(v.1)])).collect();
        json!({"device": device, "minutes": minutes}).to_string()
    }

    /// Writes what is due. `boot`: `None` when the uptime is not known, then nothing is written.
    pub(super) fn save(&mut self, h: &Host, now: f64, wall: u64, boot: Option<&str>) {
        let Some(boot) = boot else { return };
        if now - self.saved_flash >= FLASH_EVERY && !self.minutes.is_empty() {
            self.saved_flash = now;
            let _ = std::fs::create_dir_all(h.root.join("etc/rustylab"));
            write(h, FLASH, &self.flash_text(now, wall, &h.wan));
        }
        if now - self.saved_tmp >= TMP_EVERY {
            self.saved_tmp = now;
            write(h, TMP, &self.tmp_text(&h.wan, boot));
        }
    }

    /// Reads back both files. What is not of this device, or cannot be understood, is left out.
    pub(super) fn load(h: &Host, now: f64, boot: &str) -> Wan {
        let mut wan = Wan::default();
        let read = |name: &str| {
            let mut text = String::new();
            let file = std::fs::File::open(h.root.join(name));
            file.and_then(|f| f.take(FILE_BYTES).read_to_string(&mut text)).ok()?;
            serde_json::from_str::<Value>(&text).ok().filter(|v| v["device"] == h.wan.as_str())
        };
        let speed = |v: &Value| v.as_f64().filter(|n| *n >= 0.0);
        let same = read(TMP).filter(|v| v["boot"] == boot);
        if let Some(v) = &same {
            for p in v["fine"].as_array().into_iter().flatten() {
                if let (Some(s), Some(up), Some(down)) = (p[0].as_u64().filter(|s| *s <= now as u64), speed(&p[1]), speed(&p[2])) {
                    wan.fine.insert(s, (up as f32, down as f32));
                }
            }
            for p in v["minutes"].as_array().into_iter().flatten() {
                if let (Some(m), Some(up), Some(down), Some(n)) = (p[0].as_u64().filter(|m| m * MINUTE <= now as u64), speed(&p[1]), speed(&p[2]), p[3].as_u64()) {
                    wan.minutes.insert(m, (up, down, n.min(MINUTE) as u32));
                }
            }
            wan.saved_flash = v["flash"].as_f64().unwrap_or(0.0);
        }
        // after a restart of the agent alone, the minutes of this start are in both
        if let Some(v) = read(FLASH) {
            for p in v["minutes"].as_array().into_iter().flatten() {
                if let (Some(m), Some(up), Some(down)) = (p[0].as_u64().filter(|m| *m < u32::MAX as u64), speed(&p[1]), speed(&p[2])) {
                    wan.before.insert(m, (up as f32, down as f32));
                }
            }
        }
        wan
    }
}

/// Written beside and then renamed; a link planted in its place is not written through.
fn write(h: &Host, name: &str, text: &str) {
    let (path, new) = (h.root.join(name), h.root.join(format!("{name}.new")));
    let _ = std::fs::remove_file(&new);
    let done = std::fs::OpenOptions::new().write(true).create_new(true).open(&new).and_then(|mut f| f.write_all(text.as_bytes()));
    if done.is_ok() {
        let _ = std::fs::rename(&new, &path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::testkit::{host, Rec};

    fn run(w: &mut Wan, from: u64, to: u64) {
        for t in from..=to {
            w.add(t as f64, Some((2.0, 8.0)));
        }
    }

    #[test]
    fn gaps_are_null_and_old_seconds_go() {
        let mut w = Wan::default();
        run(&mut w, 100, 102);
        w.add(103.0, None);
        run(&mut w, 110, 111);
        let v = w.json(111.0, 0, 600);
        assert_eq!(v["step"], 1);
        assert_eq!(v["points"][0], json!([11, 2.0, 8.0]));
        assert_eq!(v["points"][5], json!([6, null, null]));
        assert_eq!(v["points"].as_array().unwrap().len(), 12);
        run(&mut w, 8000, 8001);
        assert_eq!(w.fine.len(), 2);
        assert_eq!(w.json(8001.0, 0, DAY)["step"], 60);
    }

    #[test]
    fn a_restart_of_the_agent_and_of_the_router() {
        let h = host("wan", Box::new(Rec(Default::default())), Default::default());
        std::fs::create_dir_all(h.root.join("tmp")).unwrap();
        let mut w = Wan::default();
        run(&mut w, 0, 4000);
        w.save(&h, 4000.0, 1_000_000, Some("a"));
        // the agent only: every second is still there
        assert_eq!(Wan::load(&h, 4001.0, "a").recent(4001.0, 600).iter().flatten().count(), 599);
        // the router: the minutes, older than the new start, at their age by the clock
        let back = Wan::load(&h, 50.0, "b");
        assert!(back.fine.is_empty());
        let v = back.json(50.0, 1_000_600, DAY);
        let points = v["points"].as_array().unwrap();
        assert!(points.iter().any(|p| p[1] == 2.0 && p[0].as_u64().unwrap() >= 540));
        assert_eq!(points.last().unwrap()[1], Value::Null, "nothing was measured while it was off");
        // a clock that was not set yet shows nothing rather than the wrong thing
        assert!(back.json(50.0, 100, DAY)["points"].as_array().unwrap().is_empty());
    }
}
