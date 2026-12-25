//! The window app's link to a router agent that captures for it. Plain HTTP, own thread.
use super::{pcap, RawPacket};
use serde_json::{json, Value};
use std::io::Read;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RemoteCmd { Start, Stop, Clear }

#[derive(Debug)]
pub enum RemoteMsg {
    /// New packets since the last message, oldest first.
    Packets(Vec<RawPacket>),
    /// Capture state on the router; `error` is why it stopped, if it failed.
    Status { running: bool, error: Option<String> },
    /// The agent could not be reached or refused.
    Error(String),
}

/// Dropping the handle ends the thread (capture on the router keeps its own limits).
pub struct Remote {
    pub rx: mpsc::Receiver<RemoteMsg>,
    tx: mpsc::Sender<RemoteCmd>,
}

const POLL: Duration = Duration::from_secs(1);
/// Packets asked for at once. With the agent's 1600-byte snap length the answer stays
/// well below `MAX_PCAP`.
const BATCH: usize = 2000;
const MAX_PCAP: u64 = 4 << 20;
const MAX_JSON: u64 = 64 << 10;

impl Remote {
    pub fn start(url: String, password: String, repaint: impl Fn() + Send + 'static) -> Remote {
        let (tx, cmd_rx) = mpsc::channel();
        // bounded: if nobody reads, the thread waits instead of piling up packets
        let (msg_tx, rx) = mpsc::sync_channel(16);
        std::thread::spawn(move || {
            let send = |m: RemoteMsg| {
                let ok = msg_tx.send(m).is_ok();
                repaint();
                ok
            };
            match base_url(&url) {
                Ok(base) => Link::new(base, &password).run(&cmd_rx, send),
                Err(e) => {
                    send(RemoteMsg::Error(e));
                }
            }
        });
        Remote { rx, tx }
    }

    pub fn send(&self, cmd: RemoteCmd) {
        let _ = self.tx.send(cmd);
    }
}

/// `192.168.1.1` -> `http://192.168.1.1:4180`; a written `http://` address is kept.
fn base_url(url: &str) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/');
    if url.starts_with("https://") {
        return Err("the agent speaks plain HTTP: use http://".into());
    }
    let (host, written) = match url.strip_prefix("http://") {
        Some(h) => (h, true),
        None => (url, false),
    };
    if host.is_empty() || host.contains("://") || host.contains(char::is_whitespace) {
        return Err("bad agent address".into());
    }
    let port = if !written && (!host.contains(':') || host.ends_with(']')) { ":4180" } else { "" };
    Ok(format!("http://{host}{port}"))
}

fn explain(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(401, _) => "the agent refused the password".into(),
        ureq::Error::Status(404, _) => "no traffic inspector at this address (is the agent up to date?)".into(),
        ureq::Error::Status(code, r) => read_json(r)
            .ok()
            .and_then(|v| v["error"].as_str().map(String::from))
            .unwrap_or_else(|| format!("the agent answered HTTP {code}")),
        e => format!("cannot reach the agent: {e}"),
    }
}

fn read_json(r: ureq::Response) -> Result<Value, String> {
    serde_json::from_reader(r.into_reader().take(MAX_JSON)).map_err(|e| format!("bad answer from the agent: {e}"))
}

struct Link {
    agent: ureq::Agent,
    base: String,
    auth: String,
    since: u64,
}

impl Link {
    fn new(base: String, password: &str) -> Link {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(3))
            .timeout(Duration::from_secs(10))
            .redirects(0)
            .build();
        let auth = format!("Basic {}", crate::server::b64_encode(format!("admin:{password}").as_bytes()));
        Link { agent, base, auth, since: 0 }
    }

    fn get(&self, path: &str) -> Result<ureq::Response, String> {
        self.agent.get(&format!("{}{path}", self.base)).set("Authorization", &self.auth).call().map_err(explain)
    }

    fn command(&self, cmd: RemoteCmd) -> Result<(), String> {
        let action = match cmd {
            RemoteCmd::Start => "start",
            RemoteCmd::Stop => "stop",
            RemoteCmd::Clear => "clear",
        };
        self.agent
            .post(&format!("{}/api/traffic", self.base))
            .set("Authorization", &self.auth)
            .send_json(json!({"action": action}))
            .map(|_| ())
            .map_err(explain)
    }

    /// Status, then new packets. The second value says that more are waiting.
    fn poll(&mut self, send: &impl Fn(RemoteMsg) -> bool) -> Result<bool, String> {
        let v = read_json(self.get("/api/traffic/status")?)?;
        let Some(running) = v["running"].as_bool() else { return Err("bad answer from the agent".into()) };
        let newest = v["next_seq"].as_u64().unwrap_or(0);
        if newest < self.since {
            self.since = 0; // the agent was restarted and counts from the start again
        }
        send(RemoteMsg::Status { running, error: v["error"].as_str().map(String::from) });

        let r = self.get(&format!("/api/traffic/pcap?since={}&limit={BATCH}", self.since))?;
        let next: u64 = r.header("X-Next-Seq").and_then(|h| h.parse().ok()).ok_or("bad answer from the agent")?;
        let mut data = Vec::new();
        r.into_reader().take(MAX_PCAP + 1).read_to_end(&mut data).map_err(|e| format!("cannot reach the agent: {e}"))?;
        if data.len() as u64 > MAX_PCAP {
            return Err("the agent's answer is too large".into());
        }
        let packets = pcap::from_bytes(&data, BATCH)?;
        let more = next > self.since && next < newest;
        self.since = next;
        if !packets.is_empty() {
            send(RemoteMsg::Packets(packets));
        }
        Ok(more)
    }

    fn run(mut self, cmds: &mpsc::Receiver<RemoteCmd>, send: impl Fn(RemoteMsg) -> bool) {
        let mut wait = Duration::ZERO;
        loop {
            match cmds.recv_timeout(wait) {
                Ok(cmd) => {
                    if let Err(e) = self.command(cmd) {
                        if !send(RemoteMsg::Error(e)) {
                            return;
                        }
                    }
                    wait = Duration::ZERO; // further commands first, then a fresh look
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            wait = match self.poll(&send) {
                Ok(true) => Duration::ZERO,
                Ok(false) => POLL,
                Err(e) => {
                    if !send(RemoteMsg::Error(e)) {
                        return;
                    }
                    POLL
                }
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{self, Host, Runner};
    use crate::traffic::capture::fake::{header, record, udp_frame, wait_for, FakeSource};
    use std::sync::Arc;

    struct Nothing;
    impl Runner for Nothing {
        fn run(&self, _: &str, _: &[&str]) -> Result<String, String> {
            Ok(String::new())
        }
    }

    fn agent() -> String {
        let mut first = header();
        for i in 0..3u16 {
            first.extend(record(10 + i as u32, &udp_frame(2000 + i)));
        }
        let host = Host {
            root: std::env::temp_dir().join("rustylab-test-remote-empty"),
            wan: "eth0".into(),
            lan: "br-lan".into(),
            runner: Box::new(Nothing),
            capture: Arc::new(FakeSource { first, ..Default::default() }),
        };
        server::start(host, "pw".into(), "127.0.0.1:0").unwrap().0.to_string()
    }

    /// Reads messages until `ok` accepts one.
    fn until(r: &Remote, mut ok: impl FnMut(RemoteMsg) -> bool) -> bool {
        wait_for(|| std::iter::from_fn(|| r.rx.try_recv().ok()).any(&mut ok))
    }

    #[test]
    fn addresses() {
        assert_eq!(base_url("192.168.1.1").unwrap(), "http://192.168.1.1:4180");
        assert_eq!(base_url(" router.lan:8000/ ").unwrap(), "http://router.lan:8000");
        assert_eq!(base_url("http://127.0.0.1:5000").unwrap(), "http://127.0.0.1:5000");
        assert_eq!(base_url("[fd00::1]").unwrap(), "http://[fd00::1]:4180");
        for bad in ["", "https://x", "ftp://x", "a b"] {
            assert!(base_url(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn starts_receives_each_packet_once_stops_and_ends() {
        let alive = Arc::new(());
        let held = alive.clone();
        // without http://
        let r = Remote::start(agent(), "pw".into(), move || {
            let _ = &held;
        });
        r.send(RemoteCmd::Start);
        let mut got = Vec::new();
        assert!(until(&r, |m| {
            match m {
                RemoteMsg::Packets(p) => got.extend(p),
                RemoteMsg::Error(e) => panic!("{e}"),
                RemoteMsg::Status { .. } => {}
            }
            got.len() >= 3
        }));
        assert_eq!(got.len(), 3);
        assert_eq!(got[2].data, udp_frame(2002));
        r.send(RemoteCmd::Stop);
        assert!(until(&r, |m| {
            assert!(!matches!(m, RemoteMsg::Packets(_)), "sent twice");
            matches!(m, RemoteMsg::Status { running: false, error: None })
        }));
        drop(r);
        assert!(wait_for(|| Arc::strong_count(&alive) == 1), "the thread is still running");
    }

    #[test]
    fn wrong_password_and_no_agent_are_reported() {
        let r = Remote::start(format!("http://{}", agent()), "wrong".into(), || {});
        assert!(until(&r, |m| matches!(m, RemoteMsg::Error(e) if e.contains("password"))));
        // a port nothing listens on
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let r = Remote::start(free.to_string(), "pw".into(), || {});
        assert!(until(&r, |m| matches!(m, RemoteMsg::Error(e) if e.contains("cannot reach"))));
    }
}
