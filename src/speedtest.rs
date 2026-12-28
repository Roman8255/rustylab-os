//! Internet speed test. No window code: the window app and the router agent both use it.
//!
//! Talks plain HTTP to a public test server and only runs when somebody asks for it.
//! Download and upload use several connections at once for a fixed time; the first moments
//! (TCP speeding up, buffers filling) are not counted. A value that could not be measured
//! stays `None`: it must never be shown as a real zero.
use serde_json::{json, Value};
use std::time::Duration;
native! {
    use std::io::Read;
    use std::net::{TcpStream, ToSocketAddrs};
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;
}

pub const DEFAULT_URL: &str = "http://speed.cloudflare.com";
/// The test server refuses much larger downloads; faster lines simply ask again.
pub const CHUNK: u64 = 25_000_000;

/// The test server, or another one with the same `__down` / `__up` pages.
pub fn base_url() -> String {
    std::env::var("RUSTYLAB_SPEED_URL").unwrap_or_else(|_| DEFAULT_URL.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part { Latency, Download, Upload }

impl Part {
    pub const ALL: [Part; 3] = [Part::Latency, Part::Download, Part::Upload];
    pub fn id(self) -> &'static str {
        match self { Part::Latency => "latency", Part::Download => "download", Part::Upload => "upload" }
    }
    pub fn parse(s: &str) -> Option<Part> {
        Part::ALL.into_iter().find(|p| p.id() == s)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub latency_ms: Option<f32>,
    pub down_mbps: Option<f32>,
    pub up_mbps: Option<f32>,
    /// Why a value is missing.
    pub problem: Option<String>,
}

impl Report {
    pub fn json(&self) -> Value {
        json!({"latency_ms": self.latency_ms, "down_mbps": self.down_mbps, "up_mbps": self.up_mbps, "problem": self.problem})
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The current part and, when known, its speed right now in Mbps.
    Progress(Part, Option<f32>),
    Done(Result<Report, String>),
}

#[derive(Clone, Copy)]
pub struct Plan {
    pub streams: usize,
    /// Not counted.
    pub warmup: Duration,
    pub measure: Duration,
}

impl Default for Plan {
    fn default() -> Self {
        Plan { streams: 4, warmup: Duration::from_millis(1500), measure: Duration::from_millis(5000) }
    }
}

pub fn mbps(bytes: u64, secs: f64) -> f32 {
    (bytes as f64 * 8.0 / 1.0e6 / secs.max(1e-6)) as f32
}

/// Runs the three parts in order. Without a download speed there is no result; a missing
/// latency or upload is reported as missing.
pub fn run_parts(mut measure: impl FnMut(Part, &mut dyn FnMut(Event)) -> Result<f32, String>, on: &mut dyn FnMut(Event)) -> Result<Report, String> {
    let mut r = Report::default();
    for part in Part::ALL {
        on(Event::Progress(part, None));
        match (part, measure(part, on)) {
            (Part::Latency, Ok(v)) => r.latency_ms = Some(v),
            (Part::Download, Ok(v)) => r.down_mbps = Some(v),
            (Part::Upload, Ok(v)) => r.up_mbps = Some(v),
            (Part::Download, Err(e)) => return Err(e),
            (_, Err(e)) => r.problem = Some(format!("{}: {e}", part.id())),
        }
    }
    Ok(r)
}

native! {
/// The whole test from the computer this program runs on.
pub fn run(url: &str, plan: Plan, on: &mut dyn FnMut(Event)) -> Result<Report, String> {
    run_parts(|part, on| measure(url, part, plan, on), on)
}

/// One part. The answer is in milliseconds for the latency, else in Mbps.
pub fn measure(url: &str, part: Part, plan: Plan, on: &mut dyn FnMut(Event)) -> Result<f32, String> {
    measure_via(url, part, plan, None, on)
}

/// `measure` with the transfers sent through an HTTP proxy. The latency is always direct.
pub fn measure_via(url: &str, part: Part, plan: Plan, proxy: Option<&str>, on: &mut dyn FnMut(Event)) -> Result<f32, String> {
    let url = url.trim_end_matches('/');
    match part {
        Part::Latency => latency(url),
        _ => transfer(url, part, plan, proxy, on),
    }
}

/// Median time to open a connection, which is one trip to the server and back.
fn latency(url: &str) -> Result<f32, String> {
    let host = url.strip_prefix("http://").ok_or("the test server address must start with http://")?.split('/').next().unwrap_or("");
    let target = if host.rsplit(':').next().is_some_and(|p| p.parse::<u16>().is_ok()) { host.to_string() } else { format!("{host}:80") };
    let addrs: Vec<_> = target.to_socket_addrs().map_err(|e| format!("cannot find {host}: {e}"))?.collect();
    let connect = |a| {
        let t = Instant::now();
        TcpStream::connect_timeout(a, Duration::from_secs(2)).map(|_| t.elapsed().as_secs_f32() * 1000.0)
    };
    // the first address may be IPv6 on a line without it
    let addr = addrs.iter().find(|a| connect(a).is_ok()).ok_or(format!("cannot reach {host}"))?;
    let mut ms: Vec<f32> = Vec::new();
    for _ in 0..7 {
        if let Ok(v) = connect(addr) { ms.push(v); }
        std::thread::sleep(Duration::from_millis(50));
    }
    ms.sort_by(f32::total_cmp);
    ms.get(ms.len() / 2).copied().ok_or(format!("cannot reach {host}"))
}

/// Upload body. Counts a piece once the next one is asked for, so after it was written out.
struct Zeros {
    left: u64,
    pending: u64,
    sent: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

impl Read for Zeros {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.sent.fetch_add(self.pending, Ordering::Relaxed);
        self.pending = if self.stop.load(Ordering::Relaxed) { 0 } else { self.left.min(buf.len() as u64) };
        self.left -= self.pending;
        let n = self.pending as usize;
        buf[..n].fill(0);
        Ok(n)
    }
}

fn request(agent: &crate::http::Agent, url: &str, part: Part, moved: &Arc<AtomicU64>, stop: &Arc<AtomicBool>) -> Result<(), String> {
    let explain = |e: crate::http::Error| match e {
        crate::http::Error::Status(429, _) => "the test server asks for a pause, try again later".to_string(),
        crate::http::Error::Status(c, _) => format!("the test server answered {c}"),
        e => format!("cannot reach the test server: {e}"),
    };
    if part == Part::Upload {
        let body = Zeros { left: CHUNK, pending: 0, sent: moved.clone(), stop: stop.clone() };
        agent.post(&format!("{url}/__up")).set("Content-Type", "application/octet-stream").send(body).map_err(explain)?;
        return Ok(());
    }
    let mut r = agent.get(&format!("{url}/__down?bytes={CHUNK}")).call().map_err(explain)?.into_reader();
    let mut buf = vec![0u8; 64 * 1024];
    while !stop.load(Ordering::Relaxed) {
        match r.read(&mut buf).map_err(|e| format!("the download broke off: {e}"))? {
            0 => break,
            n => { moved.fetch_add(n as u64, Ordering::Relaxed); }
        }
    }
    Ok(())
}

fn transfer(url: &str, part: Part, plan: Plan, proxy: Option<&str>, on: &mut dyn FnMut(Event)) -> Result<f32, String> {
    let mut builder = crate::http::AgentBuilder::new();
    if let Some(proxy) = proxy {
        builder = builder.proxy(proxy)?;
    }
    let agent = builder
        .timeout_connect(Duration::from_secs(5))
        .timeout_read(Duration::from_secs(8))
        .timeout_write(Duration::from_secs(8))
        .max_idle_connections(plan.streams)
        .build();
    let moved = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let alive = Arc::new(AtomicUsize::new(plan.streams));
    let error = Arc::new(Mutex::new(None));
    for _ in 0..plan.streams {
        let (agent, url, moved, stop, alive, error) = (agent.clone(), url.to_string(), moved.clone(), stop.clone(), alive.clone(), error.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if let Err(e) = request(&agent, &url, part, &moved, &stop) {
                    if let Ok(mut g) = error.lock() { g.get_or_insert(e); }
                    break;
                }
            }
            alive.fetch_sub(1, Ordering::Relaxed);
        });
    }
    let began = Instant::now();
    let tick = Duration::from_millis(200).min(plan.measure / 4);
    // (when, bytes so far): the last second for the live number, and where counting began
    let mut recent = std::collections::VecDeque::from([(began, 0u64)]);
    let mut mark: Option<(Instant, u64)> = None;
    let speed = |(t0, b0): (Instant, u64), (t1, b1): (Instant, u64)| mbps(b1 - b0, (t1 - t0).as_secs_f64());
    loop {
        std::thread::sleep(tick);
        let now = (Instant::now(), moved.load(Ordering::Relaxed));
        // a stream only ends early when a request failed
        let broken = alive.load(Ordering::Relaxed) < plan.streams;
        if !broken {
            recent.push_back(now);
            while recent.len() > 6 { recent.pop_front(); }
            on(Event::Progress(part, Some(speed(recent[0], now))));
        }
        match mark {
            None if now.0 - began >= plan.warmup => mark = Some(now),
            Some(m) if !broken && now.0 - m.0 >= plan.measure => {
                stop.store(true, Ordering::Relaxed);
                return if now.1 > m.1 { Ok(speed(m, now)) } else { Err("the test server sent no data".into()) };
            }
            _ => {}
        }
        if broken {
            stop.store(true, Ordering::Relaxed);
            return Err(error.lock().ok().and_then(|mut e| e.take()).unwrap_or_else(|| "the test broke off".into()));
        }
    }
}

/// `--speed-test [latency|download|upload]`: prints JSON. The window app starts this on a
/// router that has the agent. Returns the exit code.
pub fn cli(part: Option<&str>) -> i32 {
    let url = base_url();
    let out = match part.filter(|p| !p.starts_with("--")) {
        None => run(&url, Plan::default(), &mut |_| {}).map(|r| r.json()),
        Some(p) => match Part::parse(p) {
            Some(p) => measure(&url, p, Plan::default(), &mut |_| {}).map(|v| json!({"value": v})),
            None => Err(format!("unknown part {p} (latency, download or upload)")),
        },
    };
    match out {
        Ok(v) => { println!("{v}"); 0 }
        Err(e) => { eprintln!("{e}"); 1 }
    }
}

} // native

/// A test server on this computer, so no test needs the internet.
#[cfg(test)]
pub mod testing {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    // A busy CI runner can move nothing for a few hundred milliseconds, even on this computer
    // (seen on Windows), so the window is longer than the test server would need.
    pub const QUICK: Plan = Plan { streams: 2, warmup: Duration::from_millis(300), measure: Duration::from_millis(1500) };

    fn serve(s: TcpStream, refuse_upload: bool) -> Option<()> {
        let mut w = s.try_clone().ok()?;
        let mut r = BufReader::new(s);
        loop {
            let mut first = String::new();
            if r.read_line(&mut first).ok()? == 0 { return None; }
            let mut l = String::new();
            while r.read_line(&mut l).ok()? > 2 { l.clear(); }
            if let Some((_, n)) = first.split_once("bytes=") {
                let mut left: usize = n.split(' ').next()?.parse().ok()?;
                write!(w, "HTTP/1.1 200 OK\r\nContent-Length: {left}\r\n\r\n").ok()?;
                while left > 0 { let n = left.min(65536); w.write_all(&vec![0; n]).ok()?; left -= n; }
                continue;
            }
            if refuse_upload { write!(w, "HTTP/1.1 429 Slow Down\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").ok()?; return None; }
            loop {
                l.clear();
                r.read_line(&mut l).ok()?;
                let n = usize::from_str_radix(l.trim(), 16).ok()?;
                r.read_exact(&mut vec![0; n + 2]).ok()?;
                if n == 0 { break; }
            }
            write!(w, "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").ok()?;
        }
    }

    pub fn server(refuse_upload: bool) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || for c in l.incoming().flatten() { std::thread::spawn(move || serve(c, refuse_upload)); });
        url
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn measures_all_three_parts_and_reports_progress() {
        let mut seen = Vec::new();
        let r = run(&server(false), QUICK, &mut |e| seen.push(e)).unwrap();
        assert!(r.down_mbps.unwrap() > 1.0 && r.up_mbps.unwrap() > 1.0 && r.latency_ms.unwrap() > 0.0, "{r:?}");
        assert_eq!(r.problem, None);
        for p in Part::ALL { assert!(seen.contains(&Event::Progress(p, None))); }
        for p in [Part::Download, Part::Upload] {
            assert!(seen.iter().any(|e| matches!(e, Event::Progress(q, Some(v)) if *q == p && *v > 0.0)));
        }
    }

    #[test]
    fn a_failed_upload_is_missing_and_not_zero() {
        let r = run(&server(true), QUICK, &mut |_| {}).unwrap();
        assert!(r.down_mbps.is_some());
        assert_eq!(r.up_mbps, None);
        assert!(r.problem.as_deref().unwrap().starts_with("upload:"), "{r:?}");
        assert!(r.json()["up_mbps"].is_null());
    }

    #[test]
    fn no_server_is_a_clean_error() {
        // Windows tries a refused port for about two seconds; the test ends as soon as it gives up
        let plan = Plan { measure: Duration::from_secs(8), ..QUICK };
        assert!(run("http://127.0.0.1:9", plan, &mut |_| {}).unwrap_err().contains("cannot reach"));
    }

    #[test]
    fn speed_math_and_part_names() {
        assert_eq!(mbps(1_000_000, 1.0), 8.0);
        for p in Part::ALL { assert_eq!(Part::parse(p.id()), Some(p)); }
        assert_eq!(Part::parse("reboot"), None);
    }
}
