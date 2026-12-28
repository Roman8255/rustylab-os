//! Internet traffic of the last day in steps of five minutes: `/api/history`.
//!
//! Time is the router's uptime, not the wall clock: a board without a battery clock does not
//! know the date after a start. The answer says how old each step is instead. The steps are
//! kept in `/tmp` (memory on OpenWrt, so no flash wear) and survive a restart of the agent,
//! not of the router.

use super::host::Host;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};

pub(super) const STEP_S: u64 = 300;
const STEPS: u64 = 24 * 3600 / STEP_S;
/// Longest time between two readings of the counters whose difference is still counted. They
/// count on by themselves, so a restart of the agent within it loses nothing.
const LONGEST_GAP: f64 = 150.0;
const SAVE_EVERY: f64 = 30.0;
const FILE: &str = "tmp/rustylab-history.json";
const FILE_BYTES: u64 = 1 << 17;

#[derive(Default)]
struct Slot {
    rx: f64,
    tx: f64,
    /// Seconds of the step for which the bytes are known.
    covered: f64,
    /// `Some(false)`: the link was down at some moment of the step.
    up: Option<bool>,
}

#[derive(Default)]
pub(super) struct Log {
    slots: BTreeMap<u64, Slot>,
    /// The latest reading of the counters and when it was made.
    last: Option<(f64, u64, u64)>,
    /// The WAN device had counters once: from then on, being gone means being down.
    seen: bool,
    saved: f64,
}

fn step_of(t: f64) -> u64 {
    (t.max(0.0) / STEP_S as f64) as u64
}

impl Log {
    /// Takes one reading in. `link`: what the system says about the WAN device.
    pub(super) fn add(&mut self, now: f64, counters: Option<(u64, u64)>, link: Option<bool>) {
        if let Some((rx, tx)) = counters {
            self.seen = true;
            // a counter that went back was started anew: how much passed is not known
            if let Some((t0, rx0, tx0)) = self.last.filter(|l| l.1 <= rx && l.2 <= tx) {
                let dt = now - t0;
                if dt > 0.0 && dt <= LONGEST_GAP {
                    for i in step_of(t0)..=step_of(now) {
                        let part = now.min((i + 1) as f64 * STEP_S as f64) - t0.max((i * STEP_S) as f64);
                        if part > 0.0 {
                            let s = self.slots.entry(i).or_default();
                            s.rx += (rx - rx0) as f64 * part / dt;
                            s.tx += (tx - tx0) as f64 * part / dt;
                            s.covered += part;
                        }
                    }
                }
            }
            self.last = Some((now, rx, tx));
        }
        let up = link.filter(|_| counters.is_some()).or_else(|| (counters.is_none() && self.seen && link == Some(false)).then_some(false));
        let s = self.slots.entry(step_of(now)).or_default();
        if up == Some(false) || (up == Some(true) && s.up.is_none()) {
            s.up = up;
        }
        let oldest = step_of(now).saturating_sub(STEPS);
        self.slots.retain(|i, _| *i >= oldest);
    }

    /// The finished steps, oldest first, with those of which nothing is known.
    pub(super) fn json(&self, now: f64) -> Value {
        let current = step_of(now);
        let first = self.slots.keys().next().copied().unwrap_or(current).max(current.saturating_sub(STEPS));
        let steps: Vec<Value> = (first..current)
            .map(|i| {
                let s = self.slots.get(&i);
                // part of a step would look like little traffic
                let whole = s.filter(|s| s.covered >= STEP_S as f64 - 0.5);
                let age = (now - ((i + 1) * STEP_S) as f64).max(0.0) as u64;
                json!({"age_s": age, "rx": whole.map(|s| s.rx.round() as u64), "tx": whole.map(|s| s.tx.round() as u64), "up": s.and_then(|s| s.up)})
            })
            .collect();
        json!({"step_s": STEP_S, "steps": steps})
    }

    /// What to write now, at most every `SAVE_EVERY` seconds.
    pub(super) fn due(&mut self, now: f64, device: &str, boot: &str) -> Option<String> {
        if now - self.saved < SAVE_EVERY {
            return None;
        }
        self.saved = now;
        let slots: Vec<Value> = self.slots.iter().map(|(i, s)| json!([i, s.rx, s.tx, s.covered, s.up])).collect();
        Some(json!({"device": device, "boot": boot, "time": now, "seen": self.seen, "last": self.last, "slots": slots}).to_string())
    }

    /// Reads back what `due` wrote. Empty when it is not of this start of the router, is of
    /// another device or cannot be understood.
    pub(super) fn from_saved(text: &str, now: f64, device: &str, boot: &str) -> Log {
        let mut log = Log::default();
        let Ok(v) = serde_json::from_str::<Value>(text) else { return log };
        if v["device"] != device || v["boot"] != boot || v["time"].as_f64().is_none_or(|t| t > now) {
            return log;
        }
        log.seen = v["seen"] == true;
        let last = |i: usize| v["last"][i].as_u64();
        log.last = v["last"][0].as_f64().filter(|t| *t <= now).zip(last(1)).zip(last(2)).map(|((t, rx), tx)| (t, rx, tx));
        let amount = |v: &Value| v.as_f64().filter(|n| *n >= 0.0);
        for s in v["slots"].as_array().into_iter().flatten() {
            let Some(i) = s[0].as_u64().filter(|i| *i <= step_of(now) && i + STEPS >= step_of(now)) else { continue };
            let (Some(rx), Some(tx), Some(covered)) = (amount(&s[1]), amount(&s[2]), amount(&s[3])) else { continue };
            log.slots.insert(i, Slot { rx, tx, covered, up: s[4].as_bool() });
        }
        log
    }
}

/// Whether the WAN device has a link. Not whether the internet answers: behind a modem a
/// dead line of the provider still looks up.
pub(super) fn link(h: &Host) -> Option<bool> {
    let devices = h.read("/proc/net/dev")?;
    if super::host::parse_net_dev(&devices, &h.wan).is_none() {
        return Some(false);
    }
    // the name is from the command line and is in the list above
    match h.read(&format!("/sys/class/net/{}/operstate", h.wan))?.trim() {
        // PPP and tunnels do not tell
        "up" | "unknown" => Some(true),
        "down" | "lowerlayerdown" | "dormant" | "notpresent" => Some(false),
        _ => None,
    }
}

pub(super) fn load(h: &Host, now: f64, boot: &str) -> Log {
    let mut text = String::new();
    let file = std::fs::File::open(h.root.join(FILE));
    if file.and_then(|f| f.take(FILE_BYTES).read_to_string(&mut text)).is_err() {
        return Log::default();
    }
    Log::from_saved(&text, now, &h.wan, boot)
}

/// Written beside and then renamed, so a stop in the middle leaves the old one. A file that is
/// already there, or a link planted in its place, is not written through.
pub(super) fn save(h: &Host, text: &str) {
    let (path, new) = (h.root.join(FILE), h.root.join(format!("{FILE}.new")));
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

    const S: f64 = STEP_S as f64;

    /// Readings every `every` seconds from `from` to `to`, at 100 bytes a second down, 10 up.
    fn run(log: &mut Log, from: u64, to: u64, every: usize) {
        for t in (from..=to).step_by(every) {
            log.add(t as f64, Some((t * 100, t * 10)), Some(true));
        }
    }

    fn steps(log: &Log, now: f64) -> Vec<(Option<u64>, Option<u64>, Option<bool>)> {
        let v = log.json(now);
        v["steps"].as_array().unwrap().iter().map(|s| (s["rx"].as_u64(), s["tx"].as_u64(), s["up"].as_bool())).collect()
    }

    const FULL: (Option<u64>, Option<u64>, Option<bool>) = (Some(30_000), Some(3_000), Some(true));

    #[test]
    fn only_whole_finished_steps_have_bytes() {
        let mut log = Log::default();
        run(&mut log, 100, 910, 1);
        // the step in which measuring began, two whole ones, and the running one is left out
        assert_eq!(steps(&log, 910.0), [(None, None, Some(true)), FULL, FULL]);
        let v = log.json(910.0);
        assert_eq!((v["step_s"].as_u64(), v["steps"][0]["age_s"].as_u64(), v["steps"][2]["age_s"].as_u64()), (Some(300), Some(610), Some(10)));
    }

    #[test]
    fn a_reset_and_a_long_gap_are_missing_and_not_zero() {
        let mut log = Log::default();
        run(&mut log, 0, 300, 1);
        // the counters start again
        log.add(400.0, Some((5, 5)), Some(true));
        run(&mut log, 401, 599, 1);
        // nothing read for a long time: two steps of which nothing is known at all
        run(&mut log, 1200, 1500, 1);
        assert_eq!(steps(&log, 1500.0), [FULL, (None, None, Some(true)), (None, None, None), (None, None, None), FULL]);
    }

    #[test]
    fn a_link_that_is_down_is_not_a_link_of_which_nothing_is_known() {
        let mut log = Log::default();
        log.add(10.0, None, Some(false));
        assert_eq!(log.slots[&0].up, None, "a device that was never there may be a wrong name");
        run(&mut log, 300, 599, 1);
        log.add(600.0, Some((60_000, 6_000)), Some(false));
        log.add(601.0, Some((60_100, 6_010)), Some(true));
        log.add(900.0, None, Some(false));
        log.add(1200.0, Some((1, 1)), None);
        let up: Vec<_> = steps(&log, 1500.0).iter().map(|s| s.2).collect();
        assert_eq!(up, [None, Some(true), Some(false), Some(false), None]);
    }

    #[test]
    fn a_day_is_kept_and_no_more() {
        let mut log = Log::default();
        run(&mut log, 0, 30 * 3600, 100);
        let all = steps(&log, 30.0 * 3600.0);
        assert_eq!((all.len() as u64, all[0]), (STEPS, FULL));
        assert!(log.slots.len() as u64 <= STEPS + 1);
    }

    #[test]
    fn what_was_saved_is_read_back_only_on_the_same_start_of_the_router() {
        let mut log = Log::default();
        run(&mut log, 0, 450, 1);
        let text = log.due(450.0, "eth0", "a").unwrap();
        assert!(log.due(460.0, "eth0", "a").is_none(), "not at every reading");
        // the agent was away for a short while: the counters went on, nothing is lost
        let mut back = Log::from_saved(&text, 540.0, "eth0", "a");
        run(&mut back, 540, 600, 1);
        assert_eq!(steps(&back, 600.0), [FULL, FULL]);
        // for a long while: a hole
        let mut late = Log::from_saved(&text, 800.0, "eth0", "a");
        run(&mut late, 800, 900, 1);
        assert_eq!(steps(&late, 900.0), [FULL, (None, None, Some(true)), (None, None, Some(true))]);
        for (text, now, device, boot) in [(text.as_str(), 540.0, "eth0", "b"), (&text, 540.0, "eth1", "a"), (&text, 100.0, "eth0", "a"), ("{", 540.0, "eth0", "a"), (r#"{"device":"eth0","boot":"a","time":1,"slots":[[99999,1,1,1],[1,-1,1,1],"x",[]]}"#, 540.0, "eth0", "a")] {
            assert!(Log::from_saved(text, now, device, boot).slots.is_empty(), "{text}");
        }
    }

    #[test]
    fn the_file_and_the_link_state_are_read_below_the_root() {
        let h = host("history", Box::new(Rec(Default::default())), Default::default());
        assert_eq!(link(&h), None, "no sysfs");
        std::fs::create_dir_all(h.root.join("sys/class/net/eth0")).unwrap();
        for (word, up) in [("up", Some(true)), ("unknown", Some(true)), ("down", Some(false)), ("?", None)] {
            std::fs::write(h.root.join("sys/class/net/eth0/operstate"), format!("{word}\n")).unwrap();
            assert_eq!(link(&h), up, "{word}");
        }
        let mut log = Log::default();
        run(&mut log, 0, 300, 1);
        save(&h, &log.due(S, "eth0", "a").unwrap());
        save(&h, &log.due(S + SAVE_EVERY, "eth0", "a").unwrap());
        assert_eq!(steps(&load(&h, 400.0, "a"), 400.0), [FULL]);
        assert_eq!(link(&Host { wan: "pppoe-wan".into(), ..h }), Some(false), "the device is gone");
    }
}
