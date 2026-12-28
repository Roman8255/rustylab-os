//! Polls one connector in the background and keeps the speed history. No window code here.
use super::Status;
use crate::clock::{Instant, SystemTime};
use std::collections::VecDeque;
native! {
    use super::{Config, Connector, Kind};
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::Duration;
}

/// Samples kept for the chart.
pub const HISTORY: usize = 240;

/// (upload, download) in Mbps. `None` means not measured, which is not the same as zero.
pub type Rate = (Option<f32>, Option<f32>);

#[derive(Default)]
pub struct Live {
    pub status: Option<Status>,
    /// One entry per poll, newest last.
    pub hist: VecDeque<Rate>,
    /// When each entry of `hist` was measured. Polls are uneven and can stop for a while, so the
    /// place in `hist` says nothing about the time.
    pub when: VecDeque<SystemTime>,
    pub error: Option<String>,
    last: Option<(Option<u64>, Option<u64>, Instant)>,
}

/// A counter that went down has wrapped or was reset, so the speed is unknown.
fn mbps(before: Option<u64>, now: Option<u64>, seconds: f32) -> Option<f32> {
    let bytes = now?.checked_sub(before?)?;
    // after a long silence an average would pass for the speed now
    (seconds > 0.2 && seconds <= 20.0).then(|| bytes as f32 * 8.0 / seconds / 1.0e6)
}

impl Live {
    pub fn update(&mut self, result: Result<Status, String>, at: Instant) {
        let rate = match result {
            Ok(s) => {
                let rate = match self.last {
                    Some((rx, tx, t0)) => {
                        let dt = at.duration_since(t0).as_secs_f32();
                        (mbps(tx, s.wan_tx_bytes, dt), mbps(rx, s.wan_rx_bytes, dt))
                    }
                    None => (None, None),
                };
                self.last = Some((s.wan_rx_bytes, s.wan_tx_bytes, at));
                self.status = Some(s);
                self.error = None;
                rate
            }
            Err(e) => {
                // the last reading stays on screen next to the error; the chart gets a gap
                self.last = None;
                self.error = Some(e);
                (None, None)
            }
        };
        self.hist.push_back(rate);
        // by the wall clock, which also runs while the computer sleeps
        self.when.push_back(SystemTime::now() - Instant::now().saturating_duration_since(at));
        while self.hist.len() > HISTORY {
            self.hist.pop_front();
            self.when.pop_front();
        }
    }

    /// Adds what was measured while we did not look (the agent's history) where no poll of ours
    /// is near, so that taking it in twice changes nothing.
    pub fn backfill(&mut self, past: &[(u64, Rate)], now: SystemTime) {
        const NEAR: std::time::Duration = std::time::Duration::from_secs(3);
        let mine: Vec<(SystemTime, Rate)> = self.when.iter().copied().zip(self.hist.iter().copied()).collect();
        let near = |t: SystemTime| mine.iter().any(|(m, _)| m.duration_since(t).unwrap_or_else(|e| e.duration()) < NEAR);
        let mut all = mine.clone();
        all.extend(past.iter().map(|(age, rate)| (now - std::time::Duration::from_secs(*age), *rate)).filter(|p| !near(p.0)));
        all.sort_by_key(|p| p.0);
        let skip = all.len().saturating_sub(HISTORY);
        (self.when, self.hist) = all.into_iter().skip(skip).unzip();
    }

    /// The speed measured by the newest poll.
    pub fn rate(&self) -> Rate {
        self.hist.back().copied().unwrap_or((None, None))
    }
}

/// The points of the agent's `/api/history/wan` in steps of a second, as (age, speeds).
pub fn past(v: &serde_json::Value) -> Vec<(u64, Rate)> {
    let speed = |v: &serde_json::Value| v.as_f64().map(|n| n as f32);
    let points = v["points"].as_array().filter(|_| v["step"] == 1);
    points.into_iter().flatten().filter_map(|p| Some((p[0].as_u64().filter(|a| *a < 86_400)?, (speed(&p[1]), speed(&p[2]))))).collect()
}

native! {
/// How often each kind is asked. The two that log in are asked less often.
pub fn interval(kind: Kind) -> Duration {
    Duration::from_secs(match kind {
        Kind::Upnp | Kind::Snmp => 2,
        Kind::Huawei => 5,
        Kind::TpLink => 15,
        Kind::HuaweiOnt => 10,
    })
}

/// Background poller. Dropping it ends the thread.
pub struct Worker {
    pub rx: mpsc::Receiver<Result<Status, String>>,
    stop: Arc<AtomicBool>,
}

impl Worker {
    pub fn start(kind: Kind, config: Config, repaint: impl Fn() + Send + 'static) -> Worker {
        Worker::start_with(move || super::connect(kind, &config), interval(kind), repaint)
    }

    fn start_with(
        open: impl Fn() -> Result<Box<dyn Connector>, String> + Send + 'static,
        every: Duration,
        repaint: impl Fn() + Send + 'static,
    ) -> Worker {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            // One connector for the whole connection: it remembers a refused password
            // (so the account is not locked) and facts such as the counter width.
            // Making one asks the router nothing, so it may be tried again, for example when its
            // name could not be looked up.
            let mut router: Option<Box<dyn Connector>> = None;
            while !flag.load(Ordering::Relaxed) {
                let result = catch_unwind(AssertUnwindSafe(|| match &mut router {
                    Some(r) => r.poll(),
                    none => none.insert(open()?).poll(),
                }))
                .unwrap_or_else(|_| Err("the reply from the router could not be read".into()));
                let wait = if result.is_ok() { every } else { (every * 5).min(Duration::from_secs(30)).max(every) };
                if tx.send(result).is_err() {
                    break;
                }
                repaint();
                let until = Instant::now() + wait;
                while Instant::now() < until && !flag.load(Ordering::Relaxed) {
                    std::thread::sleep(every.min(Duration::from_millis(100)));
                }
            }
        });
        Worker { rx, stop }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

} // native

#[cfg(test)]
mod tests {
    #[test]
    fn the_agents_history_fills_the_chart_once() {
        let mut live = Live::default();
        live.update(Err("x".into()), Instant::now());
        let v = serde_json::json!({"step": 1, "points": [[20, 1.0, 2.0], [19, null, null], [0, 5.0, 5.0]]});
        let now = SystemTime::now();
        live.backfill(&past(&v), now);
        live.backfill(&past(&v), now);
        assert_eq!(live.hist, [(Some(1.0), Some(2.0)), (None, None), (None, None)]);
        assert_eq!(live.when.len(), 3);
        assert!(past(&serde_json::json!({"step": 60, "points": [[0, 1, 1]]})).is_empty());
    }

    use super::*;

    fn counters(rx: Option<u64>, tx: Option<u64>) -> Status {
        Status { wan_rx_bytes: rx, wan_tx_bytes: tx, ..Default::default() }
    }

    #[test]
    fn speed_is_unknown_until_two_readings_and_after_a_drop() {
        let (mut live, t) = (Live::default(), Instant::now());
        let at = |s| t + Duration::from_secs(s);
        live.update(Ok(counters(Some(1000), Some(1000))), at(0));
        assert_eq!(live.rate(), (None, None));
        live.update(Ok(counters(Some(2_001_000), Some(1_001_000))), at(2));
        assert_eq!(live.rate(), (Some(4.0), Some(8.0)));
        live.update(Ok(counters(Some(5), None)), at(4));
        assert_eq!(live.rate(), (None, None));
        live.update(Err("gone".into()), at(6));
        live.update(Ok(counters(Some(9_000_000), Some(9_000_000))), at(8));
        assert_eq!(live.rate(), (None, None), "no speed across a gap");
        assert_eq!(live.hist.len(), 5);
    }

    #[test]
    fn every_sample_keeps_its_own_time() {
        let (mut live, t) = (Live::default(), Instant::now() - Duration::from_secs(1000));
        for s in [0, 2, 600] {
            live.update(Err("gone".into()), t + Duration::from_secs(s));
        }
        let gap = |a: usize, b: usize| live.when[b].duration_since(live.when[a]).unwrap().as_secs_f32().round();
        assert_eq!((live.when.len(), gap(0, 1), gap(1, 2)), (3, 2.0, 598.0));
        (0..HISTORY).for_each(|_| live.update(Err("gone".into()), t));
        assert_eq!((live.when.len(), live.hist.len()), (HISTORY, HISTORY));
    }

    struct Scripted(u32);

    impl Connector for Scripted {
        fn poll(&mut self) -> Result<Status, String> {
            self.0 += 1;
            match self.0 {
                1 => Ok(counters(Some(1), Some(1))),
                2 => panic!("bad reply"),
                n => Ok(counters(Some(n as u64), Some(n as u64))),
            }
        }
    }

    #[test]
    fn worker_keeps_one_connector_and_survives_a_panic() {
        let w = Worker::start_with(|| Ok(Box::new(Scripted(0))), Duration::from_millis(10), || {});
        let next = || w.rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(next().is_ok());
        assert!(next().is_err());
        assert_eq!(next().unwrap().wan_rx_bytes, Some(3));
    }

    #[test]
    fn worker_tries_again_when_the_first_connection_fails() {
        let tries = std::sync::atomic::AtomicU32::new(0);
        let open = move || -> Result<Box<dyn Connector>, String> {
            match tries.fetch_add(1, Ordering::Relaxed) {
                0 => Err("no such name".into()),
                _ => Ok(Box::new(Scripted(0))),
            }
        };
        let w = Worker::start_with(open, Duration::from_millis(10), || {});
        let next = || w.rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(next().unwrap_err(), "no such name");
        assert!(next().is_ok());
    }
}
