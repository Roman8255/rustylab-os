//! Live capture on the router: `tcpdump` writes pcap to a pipe, we keep the latest packets.
//!
//! Off until [`Capture::start`] is called, stops by itself after [`MAX_RUN`] or the time asked
//! for, and never
//! leaves a `tcpdump` behind: stop, the time limit and drop all end and reap it. It is asked
//! politely first, because only then it says how many packets the kernel dropped.
use super::flows::Store;
use super::pcap;
use std::io::Read;
use std::net::IpAddr;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A capture stops by itself after this long, unless another time is asked for.
pub const MAX_RUN: Duration = Duration::from_secs(600);
/// The longest time that can be asked for, in minutes.
pub const MAX_MINUTES: u32 = 240;
/// How much of `tcpdump`'s error output is kept.
const STDERR_LIMIT: usize = 2048;
/// How long `tcpdump` may take to end by itself before it is killed.
const POLITE: Duration = Duration::from_millis(1500);

/// What a capture is narrowed to. There are no free-form expressions: a preset is built
/// from parsed values only, and printed again from them for `tcpdump`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Preset {
    #[default]
    All,
    Ip(IpAddr),
    Mac([u8; 6]),
    Dns,
    Port(u16),
}

fn mac(s: &str) -> Option<[u8; 6]> {
    let mut parts = s.split(':');
    let mut out = [0u8; 6];
    for b in &mut out {
        let p = parts.next().filter(|p| p.len() == 2 && p.bytes().all(|c| c.is_ascii_hexdigit()))?;
        *b = u8::from_str_radix(p, 16).ok()?;
    }
    parts.next().is_none().then_some(out)
}

impl Preset {
    /// From the two words of a request: kind `all`, `device` (IP or MAC address), `dns` or
    /// `port`. Anything unexpected is an error, never "capture everything".
    pub fn parse(kind: &str, value: &str) -> Result<Preset, String> {
        let no_value = |p| if value.is_empty() { Ok(p) } else { Err("this preset takes no value".to_string()) };
        match kind {
            "all" => no_value(Preset::All),
            "dns" => no_value(Preset::Dns),
            "device" => value
                .parse()
                .ok()
                .map(Preset::Ip)
                .or_else(|| mac(value).map(Preset::Mac))
                .ok_or_else(|| "type an IP or MAC address".to_string()),
            "port" => value
                .bytes()
                .all(|c| c.is_ascii_digit())
                .then(|| value.parse::<u16>().ok())
                .flatten()
                .filter(|p| *p > 0)
                .map(Preset::Port)
                .ok_or_else(|| "type a port number from 1 to 65535".to_string()),
            _ => Err("unknown capture preset".into()),
        }
    }

    pub fn kind(self) -> &'static str {
        match self {
            Preset::All => "all",
            Preset::Ip(_) | Preset::Mac(_) => "device",
            Preset::Dns => "dns",
            Preset::Port(_) => "port",
        }
    }

    /// The value as `parse` takes it; empty when there is none.
    pub fn value(self) -> String {
        match self {
            Preset::All | Preset::Dns => String::new(),
            Preset::Ip(ip) => ip.to_string(),
            Preset::Mac(m) => m.map(|b| format!("{b:02x}")).join(":"),
            Preset::Port(p) => p.to_string(),
        }
    }

    /// The `tcpdump` filter, one word per argument. Our own port is always left out.
    pub fn filter(self, skip_port: u16) -> Vec<String> {
        let mut words = vec!["not".to_string(), "port".into(), skip_port.to_string()];
        let more: &[&str] = match self {
            Preset::All => &[],
            Preset::Ip(_) => &["and", "host"],
            Preset::Mac(_) => &["and", "ether", "host"],
            Preset::Dns => &["and", "port", "53"],
            Preset::Port(_) => &["and", "port"],
        };
        words.extend(more.iter().map(|w| w.to_string()));
        if matches!(self, Preset::Ip(_) | Preset::Mac(_) | Preset::Port(_)) {
            words.push(self.value());
        }
        words
    }
}

/// The running program (or a stand-in) behind a capture.
pub trait Proc: Send + Sync {
    /// Ends it and frees its resources. Makes the stream reach its end. Safe to repeat.
    fn stop(&self);
    /// What it complained about; asked only after `stop`.
    fn message(&self) -> String;
    /// Packets the kernel dropped because the program was too slow, if it said so; asked only
    /// after `stop`.
    fn kernel_dropped(&self) -> Option<u64> {
        None
    }
}

/// A started source: pcap bytes plus the handle that ends them.
pub struct Session {
    pub out: Box<dyn Read + Send>,
    pub proc: Arc<dyn Proc>,
}

/// Where pcap bytes come from. Replaced by a fake in tests.
pub trait Source: Send + Sync {
    /// Starts capturing on `iface`, leaving out traffic of `skip_port` (our own).
    fn open(&self, iface: &str, skip_port: u16, preset: Preset) -> Result<Session, String>;
}

/// The real source: the `tcpdump` program, started without a shell.
pub struct Tcpdump {
    pub program: PathBuf,
}

impl Default for Tcpdump {
    fn default() -> Self {
        Tcpdump { program: "tcpdump".into() }
    }
}

struct TcpdumpProc {
    child: Mutex<Child>,
    stderr: Arc<Mutex<Vec<u8>>>,
    stderr_done: Mutex<mpsc::Receiver<()>>,
}

impl Proc for TcpdumpProc {
    fn stop(&self) {
        let mut child = lock(&self.child);
        // Once it was waited for, its number may belong to another program.
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        let asked = Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let until = Instant::now() + POLITE;
        while asked && Instant::now() < until {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = child.kill();
        let _ = child.wait();
    }

    fn message(&self) -> String {
        // wait a moment for the last words, but never hang on them
        let _ = lock(&self.stderr_done).recv_timeout(Duration::from_millis(500));
        String::from_utf8_lossy(&lock(&self.stderr)).trim().to_string()
    }

    fn kernel_dropped(&self) -> Option<u64> {
        parse_kernel_dropped(&self.message())
    }
}

/// From the last words of `tcpdump`: `3 packets dropped by kernel`.
fn parse_kernel_dropped(text: &str) -> Option<u64> {
    text.lines().find_map(|l| {
        let (n, what) = l.trim().split_once(' ')?;
        matches!(what, "packets dropped by kernel" | "packet dropped by kernel").then(|| n.parse().ok())?
    })
}

impl Drop for TcpdumpProc {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Source for Tcpdump {
    fn open(&self, iface: &str, skip_port: u16, preset: Preset) -> Result<Session, String> {
        let mut child = Command::new(&self.program)
            .args(["-i", iface, "-U", "-n", "-w", "-", "-s", "1600"])
            .args(preset.filter(skip_port))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => "tcpdump is not installed (on OpenWrt: apk add tcpdump, or opkg install tcpdump on older versions)".to_string(),
                _ => format!("cannot start tcpdump: {e}"),
            })?;
        let (Some(out), Some(mut err)) = (child.stdout.take(), child.stderr.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cannot read from tcpdump".into());
        };
        let tail = Arc::new(Mutex::new(Vec::new()));
        let (done_tx, done_rx) = mpsc::channel();
        let keep = tail.clone();
        let drain = std::thread::Builder::new().spawn(move || {
            let mut buf = [0u8; 512];
            // keep draining after the limit, so tcpdump never blocks on a full pipe
            while let Ok(n @ 1..) = err.read(&mut buf) {
                let mut k = lock(&keep);
                let room = STDERR_LIMIT.saturating_sub(k.len()).min(n);
                k.extend_from_slice(buf.get(..room).unwrap_or_default());
            }
            let _ = done_tx.send(());
        });
        if drain.is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(NO_THREAD.into());
        }
        let proc = TcpdumpProc { child: Mutex::new(child), stderr: tail, stderr_done: Mutex::new(done_rx) };
        Ok(Session { out: Box::new(out), proc: Arc::new(proc) })
    }
}

const NO_THREAD: &str = "the router has no room for another thread";

/// An interface name, never something tcpdump could read as an option.
pub fn valid_iface(s: &str) -> bool {
    (1..=15).contains(&s.len()) && !s.starts_with(['-', '.']) && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct State {
    /// Which run this is; lets an old reader or timer notice it is out of date.
    gen: u64,
    running: Option<Arc<dyn Proc>>,
    error: Option<String>,
    /// What the latest run was started with.
    preset: Preset,
    /// What `tcpdump` said at the end of the latest run.
    kernel_dropped: Option<u64>,
}

#[derive(Default)]
struct Inner {
    state: Mutex<State>,
    changed: Condvar,
}

impl Inner {
    /// Ends the program of run `gen` and keeps its count. Call without the state's lock.
    fn end(&self, gen: u64, proc: &dyn Proc) {
        proc.stop();
        let dropped = proc.kernel_dropped();
        let mut st = lock(&self.state);
        if st.gen == gen {
            st.kernel_dropped = dropped;
        }
    }
}

pub struct Capture {
    pub store: Arc<Mutex<Store>>,
    pub iface: String,
    skip_port: u16,
    max_run: Duration,
    source: Arc<dyn Source>,
    inner: Arc<Inner>,
    shutting_down: AtomicBool,
}

impl Capture {
    pub fn new(source: Arc<dyn Source>, iface: &str, skip_port: u16, max_run: Duration) -> Capture {
        Capture {
            store: Arc::default(),
            iface: iface.to_string(),
            skip_port,
            max_run,
            source,
            inner: Arc::default(),
            shutting_down: AtomicBool::new(false),
        }
    }

    pub fn running(&self) -> bool {
        lock(&self.inner.state).running.is_some()
    }

    /// Why the last run failed, if it did.
    pub fn error(&self) -> Option<String> {
        lock(&self.inner.state).error.clone()
    }

    /// What the latest run was narrowed to.
    pub fn preset(&self) -> Preset {
        lock(&self.inner.state).preset
    }

    /// Packets the kernel dropped in the latest run; `None` while it runs or if unknown.
    pub fn kernel_dropped(&self) -> Option<u64> {
        lock(&self.inner.state).kernel_dropped
    }

    /// Starts capturing. Does nothing if it already runs with the same preset.
    pub fn start(&self, preset: Preset) -> Result<(), String> {
        self.start_for(preset, None)
    }

    /// The same, but the run ends after `time`; `None` means the usual one.
    pub fn start_for(&self, preset: Preset, time: Option<Duration>) -> Result<(), String> {
        let mut st = lock(&self.inner.state);
        if self.shutting_down.load(Ordering::Relaxed) || (st.running.is_some() && st.preset == preset) {
            return Ok(());
        }
        if st.running.is_some() {
            return Err("a capture is already running: stop it first".into());
        }
        if preset == Preset::Port(self.skip_port) {
            return Err("the agent's own port cannot be captured".into());
        }
        let opened = if valid_iface(&self.iface) {
            self.source.open(&self.iface, self.skip_port, preset)
        } else {
            Err("bad interface name (set --lan)".to_string())
        };
        let session = match opened {
            Ok(s) => s,
            Err(e) => {
                st.error = Some(e.clone());
                return Err(e);
            }
        };
        st.gen += 1;
        st.error = None;
        st.preset = preset;
        st.kernel_dropped = None;
        st.running = Some(session.proc.clone());
        let gen = st.gen;
        drop(st);

        let (inner, store, out, proc) = (self.inner.clone(), self.store.clone(), session.out, session.proc);
        let reader = std::thread::Builder::new().spawn(move || read_loop(&inner, &store, gen, out, proc.as_ref()));

        let (inner, max) = (self.inner.clone(), time.unwrap_or(self.max_run));
        // Without the timer nothing would end the run, so both threads are needed.
        let timer = std::thread::Builder::new().spawn(move || {
            let st = lock(&inner.state);
            let (mut st, wait) = inner
                .changed
                .wait_timeout_while(st, max, |s| s.gen == gen && s.running.is_some())
                .unwrap_or_else(|e| e.into_inner());
            if wait.timed_out() && st.gen == gen {
                let proc = st.running.take();
                drop(st);
                if let Some(p) = proc {
                    inner.end(gen, p.as_ref());
                }
            }
        });
        if reader.is_err() || timer.is_err() {
            self.stop();
            lock(&self.inner.state).error = Some(NO_THREAD.into());
            return Err(NO_THREAD.into());
        }
        Ok(())
    }

    /// Stops capturing; what was captured stays.
    pub fn stop(&self) {
        let (proc, gen) = {
            let mut st = lock(&self.inner.state);
            (st.running.take(), st.gen)
        };
        self.inner.changed.notify_all();
        if let Some(p) = proc {
            self.inner.end(gen, p.as_ref());
        }
    }

    /// Forgets the captured packets (and an old error). A running capture goes on.
    pub fn clear(&self) {
        {
            let mut st = lock(&self.inner.state);
            (st.error, st.kernel_dropped) = (None, None);
        }
        lock(&self.store).clear();
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.shutting_down.store(true, Ordering::Relaxed);
        self.stop();
    }
}

fn read_loop(inner: &Inner, store: &Mutex<Store>, gen: u64, out: Box<dyn Read + Send>, proc: &dyn Proc) {
    let current = |st: &State| st.gen == gen && st.running.is_some();
    // reading the header blocks until the program has written it, hence here and not in `start`
    let failed = match pcap::Reader::new(std::io::BufReader::with_capacity(64 << 10, out)) {
        Err(e) => Some(e),
        Ok(mut r) => loop {
            match r.next_packet() {
                Ok(Some(p)) => {
                    let st = lock(&inner.state);
                    if current(&st) {
                        lock(store).push(p);
                    }
                    // After a stop we read on to the end: a closed pipe would kill tcpdump
                    // before it has said how many packets were lost.
                }
                Ok(None) => break None,
                Err(e) => break Some(e),
            }
        },
    };
    if !current(&lock(&inner.state)) {
        return; // we asked for it
    }
    // It ended on its own: that is always an error. Its own words explain it best.
    inner.end(gen, proc);
    let said = proc.message();
    let text = match (said.is_empty(), failed) {
        (false, _) => format!("tcpdump: {said}"),
        (true, Some(e)) => e,
        (true, None) => "tcpdump ended unexpectedly".to_string(),
    };
    let mut st = lock(&inner.state);
    if current(&st) {
        st.running = None;
        st.error = Some(text);
        inner.changed.notify_all();
    }
}

/// A source fed by hand, for tests here and in the server.
#[cfg(test)]
pub mod fake {
    use super::*;

    pub type Feed = mpsc::Sender<Vec<u8>>;

    /// Bytes arrive when the test sends them; the reader blocks in between.
    #[derive(Default)]
    pub struct FakeSource {
        /// The feed of the latest run; `stop` takes it away, which ends the stream.
        pub feed: Arc<Mutex<Option<Feed>>>,
        pub opened: Arc<Mutex<Vec<(String, u16)>>>,
        pub presets: Arc<Mutex<Vec<Preset>>>,
        /// Sent at once after opening.
        pub first: Vec<u8>,
    }

    struct Pipe(mpsc::Receiver<Vec<u8>>, Vec<u8>);

    impl Read for Pipe {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            while self.1.is_empty() {
                match self.0.recv() {
                    Ok(v) => self.1 = v,
                    Err(_) => return Ok(0),
                }
            }
            let n = buf.len().min(self.1.len());
            buf[..n].copy_from_slice(&self.1[..n]);
            self.1.drain(..n);
            Ok(n)
        }
    }

    /// Ends run number `.2`, and only that one.
    struct FakeProc(Arc<Mutex<Option<Feed>>>, Arc<Mutex<Vec<(String, u16)>>>, usize);

    impl Proc for FakeProc {
        fn stop(&self) {
            if lock(&self.1).len() == self.2 {
                lock(&self.0).take();
            }
        }
        fn message(&self) -> String {
            String::new()
        }
    }

    impl Source for FakeSource {
        fn open(&self, iface: &str, skip_port: u16, preset: Preset) -> Result<Session, String> {
            lock(&self.presets).push(preset);
            let run = {
                let mut o = lock(&self.opened);
                o.push((iface.to_string(), skip_port));
                o.len()
            };
            let (tx, rx) = mpsc::channel();
            if !self.first.is_empty() {
                let _ = tx.send(self.first.clone());
            }
            *lock(&self.feed) = Some(tx);
            let proc = FakeProc(self.feed.clone(), self.opened.clone(), run);
            Ok(Session { out: Box::new(Pipe(rx, Vec::new())), proc: Arc::new(proc) })
        }
    }

    pub fn header() -> Vec<u8> {
        let mut v = Vec::new();
        v.extend(0xa1b2c3d4u32.to_le_bytes());
        v.extend(2u16.to_le_bytes());
        v.extend(4u16.to_le_bytes());
        for x in [0u32, 0, 1600, 1] {
            v.extend(x.to_le_bytes());
        }
        v
    }

    /// One record holding `frame`, stamped at second `sec`.
    pub fn record(sec: u32, frame: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        for x in [sec, 0, frame.len() as u32, frame.len() as u32] {
            v.extend(x.to_le_bytes());
        }
        v.extend_from_slice(frame);
        v
    }

    /// Ethernet + IPv4 + UDP from 10.0.0.10 to 192.0.2.53 port 53.
    pub fn udp_frame(src_port: u16) -> Vec<u8> {
        let mut f = vec![0x02, 0, 0, 0, 0, 1, 0x02, 0, 0, 0, 0, 2, 0x08, 0x00];
        f.extend([0x45, 0, 0, 32, 0, 0, 0, 0, 64, 17, 0, 0, 10, 0, 0, 10, 192, 0, 2, 53]);
        f.extend(src_port.to_be_bytes());
        f.extend([0, 53, 0, 12, 0, 0, 1, 2, 3, 4]);
        f
    }

    /// Waits until `ok` holds, for at most five seconds.
    pub fn wait_for(mut ok: impl FnMut() -> bool) -> bool {
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < end {
            if ok() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        ok()
    }
}

#[cfg(test)]
mod tests {
    use super::fake::*;
    use super::*;

    fn capture(first: Vec<u8>, max: Duration) -> (Capture, Arc<Mutex<Option<Feed>>>, Arc<Mutex<Vec<(String, u16)>>>) {
        let src = FakeSource { first, ..Default::default() };
        let (feed, opened) = (src.feed.clone(), src.opened.clone());
        (Capture::new(Arc::new(src), "br-lan", 4180, max), feed, opened)
    }

    fn send(feed: &Mutex<Option<Feed>>, bytes: Vec<u8>) {
        lock(feed).as_ref().expect("running").send(bytes).unwrap();
    }

    #[test]
    fn interface_names_are_checked() {
        assert!(valid_iface("br-lan") && valid_iface("eth0.2"));
        for bad in ["", "-w", "a b", "a;b", "../x", "abcdefghijklmnop", "é"] {
            assert!(!valid_iface(bad), "{bad:?}");
        }
        let c = Capture::new(Arc::new(FakeSource::default()), "-Z", 4180, MAX_RUN);
        assert!(c.start(Preset::All).is_err() && !c.running() && c.error().is_some());
    }

    #[test]
    fn off_until_started_then_reads_until_stopped() {
        let mut first = header();
        first.extend(record(1, &udp_frame(1000)));
        let (c, feed, opened) = capture(first, MAX_RUN);
        assert!(!c.running() && lock(&opened).is_empty());
        c.start(Preset::All).unwrap();
        c.start(Preset::All).unwrap(); // already running: nothing new
        assert_eq!(*lock(&opened), vec![("br-lan".to_string(), 4180)]);
        assert!(wait_for(|| lock(&c.store).packets().len() == 1), "first packet");
        send(&feed, record(2, &udp_frame(1001)));
        assert!(wait_for(|| lock(&c.store).packets().len() == 2), "second packet");
        c.stop(); // the reader is blocked here with nothing to read
        assert!(!c.running());
        assert!(lock(&feed).is_none(), "the source was told to stop");
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(c.error(), None, "a requested stop is not an error");
        assert_eq!(lock(&c.store).packets().len(), 2);
        c.clear();
        assert!(lock(&c.store).packets().is_empty());
    }

    #[test]
    fn stops_by_itself_even_without_packets() {
        let (c, feed, _) = capture(Vec::new(), Duration::from_millis(100));
        c.start(Preset::All).unwrap();
        assert!(c.running());
        assert!(wait_for(|| !c.running() && lock(&feed).is_none()));
        assert_eq!(c.error(), None);
    }

    #[test]
    fn an_old_run_does_not_touch_a_new_one() {
        let (c, feed, _) = capture(header(), MAX_RUN);
        for _ in 0..20 {
            c.start(Preset::All).unwrap();
            c.stop();
        }
        c.start(Preset::All).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(c.running() && c.error().is_none());
        send(&feed, record(1, &udp_frame(1)));
        assert!(wait_for(|| lock(&c.store).packets().len() == 1));
    }

    #[test]
    fn drop_stops_the_source() {
        let (c, feed, _) = capture(header(), MAX_RUN);
        c.start(Preset::All).unwrap();
        drop(c);
        assert!(lock(&feed).is_none());
    }

    #[test]
    fn a_stream_that_ends_by_itself_is_an_error() {
        let (c, feed, _) = capture(header(), MAX_RUN);
        c.start(Preset::All).unwrap();
        lock(&feed).take();
        assert!(wait_for(|| c.error().is_some()));
        assert!(!c.running());
    }

    #[test]
    fn presets_accept_only_well_formed_values() {
        let ok = |k, v| Preset::parse(k, v).unwrap();
        assert_eq!(ok("all", ""), Preset::All);
        assert_eq!(ok("dns", ""), Preset::Dns);
        assert_eq!(ok("port", "443"), Preset::Port(443));
        assert_eq!(ok("device", "192.0.2.7"), Preset::Ip("192.0.2.7".parse().unwrap()));
        assert_eq!(ok("device", "2001:DB8::7").value(), "2001:db8::7");
        assert_eq!(ok("device", "02:4C:AB:00:00:0A").value(), "02:4c:ab:00:00:0a");
        for p in [Preset::All, Preset::Dns, Preset::Port(1), ok("device", "fd00::1"), ok("device", "02:4c:ab:00:00:0a")] {
            assert_eq!(Preset::parse(p.kind(), &p.value()).unwrap(), p);
        }
        for (k, v) in [
            ("", ""), ("everything", ""), ("all", "x"), ("dns", "53"), ("port", ""), ("port", "0"), ("port", "65536"), ("port", "+80"),
            ("port", "80 or port 22"), ("device", ""), ("device", "host"), ("device", "192.0.2.7 or tcp"), ("device", "192.0.2.0/24"),
            ("device", "02:4c:ab:00:00"), ("device", "02:4c:ab:00:00:0a:0b"), ("device", "02:4c:ab:00:00:+a"), ("device", "-w"),
        ] {
            assert!(Preset::parse(k, v).is_err(), "{k} {v:?}");
        }
    }

    #[test]
    fn each_preset_is_a_fixed_list_of_arguments() {
        let words = |p: Preset| p.filter(4180).join("|");
        assert_eq!(words(Preset::All), "not|port|4180");
        assert_eq!(words(Preset::Dns), "not|port|4180|and|port|53");
        assert_eq!(words(Preset::Port(22)), "not|port|4180|and|port|22");
        assert_eq!(words(Preset::Ip("fd00::1".parse().unwrap())), "not|port|4180|and|host|fd00::1");
        assert_eq!(words(Preset::Mac([2, 0x4c, 0xab, 0, 0, 10])), "not|port|4180|and|ether|host|02:4c:ab:00:00:0a");
    }

    #[test]
    fn a_running_capture_is_not_silently_given_another_preset() {
        let src = FakeSource { first: header(), ..Default::default() };
        let presets = src.presets.clone();
        let c = Capture::new(Arc::new(src), "br-lan", 4180, MAX_RUN);
        assert!(c.start(Preset::Port(4180)).is_err() && !c.running());
        c.start(Preset::Dns).unwrap();
        c.start(Preset::Dns).unwrap();
        assert!(c.start(Preset::All).unwrap_err().contains("stop it first"));
        assert_eq!((c.preset(), c.running()), (Preset::Dns, true));
        c.stop();
        c.start(Preset::All).unwrap();
        assert_eq!(*lock(&presets), vec![Preset::Dns, Preset::All]);
    }

    #[test]
    fn the_count_of_the_kernel_is_read_from_the_last_words() {
        let text = "tcpdump: listening on br-lan\n5 packets captured\n7 packets received by filter\n1 packet dropped by kernel";
        assert_eq!(parse_kernel_dropped(text), Some(1));
        assert_eq!(parse_kernel_dropped("0 packets dropped by kernel\n"), Some(0));
        assert_eq!(parse_kernel_dropped("x packets dropped by kernel\npermission denied"), None);
    }

    #[cfg(unix)]
    mod process {
        use super::*;

        fn script(tag: &str, body: &str) -> PathBuf {
            let p = std::env::temp_dir().join(format!("rustylab-tcpdump-{}-{tag}", std::process::id()));
            // Written by another process: if this one held the file open for writing, a test starting a
            // program at that moment would hand the handle to its child, and Linux refuses to run the
            // script until it is closed ("Text file busy").
            let mut w = Command::new("sh").args(["-c", r#"cat > "$1" && chmod 755 "$1""#, "sh"]).arg(&p).stdin(Stdio::piped()).spawn().unwrap();
            std::io::Write::write_all(&mut w.stdin.take().unwrap(), format!("#!/bin/sh\n{body}\n").as_bytes()).unwrap();
            assert!(w.wait().unwrap().success());
            p
        }

        fn real(program: PathBuf, max: Duration) -> Capture {
            Capture::new(Arc::new(Tcpdump { program }), "br-lan", 4180, max)
        }

        #[test]
        fn a_stopped_program_may_say_what_the_kernel_dropped() {
            // like tcpdump: writes on, and reports only when asked to end. A closed pipe would end it silently.
            let chatter = r#"trap 'head -c 200000 /dev/zero; printf "9 packets captured\n12 packets received by filter\n3 packets dropped by kernel\n" >&2; exit 0' TERM
echo listening >&2
while :; do sleep 0.05; done"#;
            let ready = std::env::temp_dir().join(format!("rustylab-ready-{}", std::process::id()));
            let _ = std::fs::remove_file(&ready);
            let c = real(script("polite", &chatter.replace("echo listening >&2", &format!("echo listening >&2\n: > '{}'", ready.display()))), MAX_RUN);
            c.start(Preset::All).unwrap();
            assert!(wait_for(|| ready.exists()));
            assert_eq!(c.kernel_dropped(), None);
            c.stop();
            assert_eq!((c.kernel_dropped(), c.error()), (Some(3), None));
            c.clear();
            assert_eq!(c.kernel_dropped(), None);
            let _ = std::fs::remove_file(ready);
        }

        #[test]
        fn a_program_that_does_not_listen_is_killed() {
            let ready = std::env::temp_dir().join(format!("rustylab-deaf-{}", std::process::id()));
            let _ = std::fs::remove_file(&ready);
            let c = real(script("deaf", &format!("trap '' TERM\necho $$ > '{0}.tmp'\nmv '{0}.tmp' '{0}'\nexec sleep 60", ready.display())), MAX_RUN);
            c.start(Preset::All).unwrap();
            assert!(wait_for(|| ready.exists()));
            let pid = std::fs::read_to_string(&ready).unwrap().trim().to_string();
            let began = Instant::now();
            c.stop();
            assert!(began.elapsed() < POLITE + Duration::from_secs(3));
            assert!(!alive(&pid));
            assert_eq!(c.kernel_dropped(), None);
            let _ = std::fs::remove_file(ready);
        }

        fn alive(pid: &str) -> bool {
            Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().unwrap().success()
        }

        #[test]
        fn a_missing_program_is_named() {
            let c = real("/nonexistent/tcpdump".into(), MAX_RUN);
            assert!(c.start(Preset::All).unwrap_err().contains("not installed"));
            assert!(c.error().unwrap().contains("tcpdump") && !c.running());
        }

        #[test]
        fn the_program_gets_the_preset_as_separate_arguments() {
            let out = std::env::temp_dir().join(format!("rustylab-args-{}", std::process::id()));
            let body = format!("printf '%s\\n' \"$@\" > '{0}.tmp'\nmv '{0}.tmp' '{0}'\nexec sleep 60", out.display());
            let c = real(script("args", &body), MAX_RUN);
            c.start(Preset::Mac([2, 0, 0, 0, 0, 1])).unwrap();
            assert!(wait_for(|| out.exists()));
            let args = std::fs::read_to_string(&out).unwrap();
            assert_eq!(args.lines().collect::<Vec<_>>().join("|"), "-i|br-lan|-U|-n|-w|-|-s|1600|not|port|4180|and|ether|host|02:00:00:00:00:01");
            let _ = std::fs::remove_file(out);
        }

        #[test]
        fn its_error_output_reaches_the_status() {
            let c = real(script("denied", "echo 'br-lan: You don'\\''t have permission to capture' >&2\nhead -c 100000 /dev/zero >&2\nexit 1"), MAX_RUN);
            c.start(Preset::All).unwrap();
            assert!(wait_for(|| c.error().is_some()));
            let e = c.error().unwrap();
            assert!(e.contains("permission"), "{e}");
            assert!(e.len() < STDERR_LIMIT + 64 && !c.running());
        }

        #[test]
        fn stop_drop_and_the_time_limit_kill_and_reap_the_process() {
            for (tag, how) in [("stop", 0), ("drop", 1), ("limit", 2)] {
                let pidfile = std::env::temp_dir().join(format!("rustylab-pid-{}-{tag}", std::process::id()));
                let _ = std::fs::remove_file(&pidfile);
                let body = format!("echo $$ > '{0}.tmp'\nmv '{0}.tmp' '{0}'\nexec sleep 60", pidfile.display());
                let c = real(script(tag, &body), if how == 2 { Duration::from_secs(1) } else { MAX_RUN });
                c.start(Preset::All).unwrap();
                assert!(wait_for(|| pidfile.exists()), "{tag}: not started");
                let pid = std::fs::read_to_string(&pidfile).unwrap().trim().to_string();
                assert!(alive(&pid));
                match how {
                    0 => c.stop(),
                    1 => drop(c),
                    _ => assert!(wait_for(|| !c.running())),
                }
                // a zombie would still answer `kill -0`, so this also checks reaping
                assert!(wait_for(|| !alive(&pid)), "{tag}: still there");
            }
        }
    }

    #[test]
    fn a_run_may_ask_for_its_own_time() {
        let (c, _feed, _) = capture(header(), Duration::from_secs(600));
        c.start_for(Preset::All, Some(Duration::from_millis(50))).unwrap();
        assert!(wait_for(|| !c.running()));
    }

}
