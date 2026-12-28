//! The window app's link to a router agent that captures for it. Plain HTTP, own thread; in a
//! browser `fetch` to the agent the page came from (`webapp/traffic.rs`). What is asked and how
//! the answers are read is the same, and here.
use super::capture::Preset;
use super::{pcap, Flow, Proto, RawPacket, Transport};
use serde_json::{json, Value};
use std::net::Ipv6Addr;
use std::sync::mpsc;
use std::time::Duration;
native! {
    use std::io::Read;
    use std::sync::mpsc::RecvTimeoutError;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RemoteCmd {
    Start(Preset),
    Stop,
    Clear,
    /// The router's connection table, for when nothing is captured. Only the browser asks:
    /// the window app reads it over ubus.
    Table,
}

#[derive(Debug)]
pub enum RemoteMsg {
    /// Packets the agent dropped before we could fetch them.
    Missed(u64),
    /// New packets since the last message, oldest first.
    Packets(Vec<RawPacket>),
    /// Capture state on the router; `error` is why it stopped, if it failed. `preset` is
    /// what the latest run was narrowed to, `None` if the agent does not say.
    /// `home6` are the LAN's public IPv6 prefixes; `offload` says that flow offloading is on.
    Status { running: bool, error: Option<String>, preset: Option<Preset>, home6: Vec<Ipv6Addr>, offload: bool },
    /// The agent did not do what was asked; stays true after the next status.
    Refused(String),
    /// The agent could not be reached or refused.
    Error(String),
    /// The router's connection table, or why it cannot be read.
    Table(Result<Vec<Flow>, String>),
}

/// Dropping the handle ends the thread (capture on the router keeps its own limits).
pub struct Remote {
    pub rx: mpsc::Receiver<RemoteMsg>,
    tx: mpsc::Sender<RemoteCmd>,
}

/// Pause between two polls.
pub(crate) const POLL: Duration = Duration::from_secs(1);
/// Packets asked for at once. With the agent's 1600-byte snap length the answer stays
/// well below `MAX_PCAP`.
pub(crate) const BATCH: usize = 2000;
pub(crate) const MAX_PCAP: u64 = 4 << 20;
const MAX_JSON: u64 = 64 << 10;

/// What a start with a preset says, when the agent would ignore the preset.
pub(crate) const TOO_OLD: &str = "the agent is too old for capture presets";
pub(crate) const BAD_ANSWER: &str = "bad answer from the agent";

/// The body of `POST /api/traffic`. `None` for `Table`, which changes nothing on the router.
pub(crate) fn command_body(cmd: RemoteCmd) -> Option<Value> {
    Some(match cmd {
        RemoteCmd::Start(Preset::All) => json!({"action": "start"}),
        RemoteCmd::Start(p) => json!({"action": "start", "preset": p.kind(), "value": p.value()}),
        RemoteCmd::Stop => json!({"action": "stop"}),
        RemoteCmd::Clear => json!({"action": "clear"}),
        RemoteCmd::Table => return None,
    })
}

/// Why the agent did not answer with what was asked.
pub(crate) fn refusal(code: u16, body: &str) -> String {
    match code {
        401 => "the agent refused the password".into(),
        404 => "no traffic inspector at this address (is the agent up to date?)".into(),
        _ => serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|v| v["error"].as_str().map(String::from))
            .unwrap_or_else(|| format!("the agent answered HTTP {code}")),
    }
}

/// `/api/traffic/status`, and the number the agent's next packet will get. `since` is the
/// number this reader goes on from.
pub(crate) fn status(v: &Value, since: &mut u64) -> Result<(RemoteMsg, u64), String> {
    let Some(running) = v["running"].as_bool() else { return Err(BAD_ANSWER.into()) };
    let newest = v["next_seq"].as_u64().unwrap_or(0);
    if newest < *since {
        *since = 0; // the agent was restarted and counts from the start again
    }
    let word = |k: &str| v["preset"][k].as_str().unwrap_or("");
    let preset = Preset::parse(word("kind"), word("value")).ok();
    let home6 = v["home6"].as_array().into_iter().flatten().filter_map(|a| a.as_str()?.parse().ok()).take(16).collect();
    Ok((RemoteMsg::Status { running, error: v["error"].as_str().map(String::from), preset, home6, offload: v["offload"] == true }, newest))
}

/// What `/api/traffic/pcap` is asked next.
pub(crate) fn pcap_path(since: u64) -> String {
    format!("/api/traffic/pcap?since={since}&limit={BATCH}")
}

/// An answer of `/api/traffic/pcap` with its headers `X-Next-Seq` and `X-Missed`: the messages
/// it makes, and whether more packets are waiting.
pub(crate) fn batch(data: &[u8], next: Option<&str>, missed: Option<&str>, newest: u64, since: &mut u64) -> Result<(Vec<RemoteMsg>, bool), String> {
    let next: u64 = next.and_then(|h| h.parse().ok()).ok_or(BAD_ANSWER)?;
    let missed: u64 = missed.and_then(|h| h.parse().ok()).unwrap_or(0);
    if data.len() as u64 > MAX_PCAP {
        return Err("the agent's answer is too large".into());
    }
    let packets = pcap::from_bytes(data, BATCH)?;
    let more = next > *since && next < newest;
    *since = next;
    let mut out = Vec::new();
    if missed > 0 {
        out.push(RemoteMsg::Missed(missed));
    }
    if !packets.is_empty() {
        out.push(RemoteMsg::Packets(packets));
    }
    Ok((out, more))
}

/// `/api/traffic/flows`, as far as it is the router's connection table. `None`: the agent
/// answers from captured packets, which this reader gets by itself.
pub(crate) fn table(v: &Value) -> Option<Result<Vec<Flow>, String>> {
    if let Some(e) = v["error"].as_str() {
        return Some(Err(e.into()));
    }
    let Some(list) = v["flows"].as_array() else { return Some(Err(BAD_ANSWER.into())) };
    (v["source"] == "conntrack").then(|| Ok(list.iter().filter_map(flow).collect()))
}

/// One connection of the agent's answer; a count that is not there stays unknown.
fn flow(v: &Value) -> Option<Flow> {
    let ip = |k: &str| v[k].as_str()?.parse().ok();
    let port = |k: &str| v[k].as_u64().and_then(|p| u16::try_from(p).ok()).unwrap_or(0);
    let text = |k: &str| v[k].as_str().unwrap_or("");
    let transport = [Transport::Tcp, Transport::Udp, Transport::Icmp].into_iter().find(|t| t.label() == text("transport"));
    Some(Flow {
        local: ip("local")?,
        local_port: port("local_port"),
        remote: ip("remote")?,
        remote_port: port("remote_port"),
        transport: transport.unwrap_or_default(),
        proto: Proto::ALL.into_iter().find(|p| p.label() == text("proto")).unwrap_or_default(),
        name: v["name"].as_str().map(String::from),
        up: v["up"].as_u64(),
        down: v["down"].as_u64(),
        packets: v["packets"].as_u64(),
        state: text("state").into(),
    })
}

impl Remote {
    /// In a browser: the agent the page came from, which the browser signs in to by itself.
    #[cfg(target_arch = "wasm32")]
    pub fn start(_url: String, _password: String, repaint: impl Fn() + 'static) -> Remote {
        let (tx, cmd_rx) = mpsc::channel();
        let (msg_tx, rx) = mpsc::sync_channel(16);
        crate::webapp::traffic::run(cmd_rx, msg_tx, repaint);
        Remote { rx, tx }
    }

    #[cfg(not(target_arch = "wasm32"))]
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

native! {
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

fn explain(e: crate::http::Error) -> String {
    match e {
        crate::http::Error::Status(code, r) => {
            let mut body = Vec::new();
            let _ = r.into_reader().take(MAX_JSON).read_to_end(&mut body);
            refusal(code, &String::from_utf8_lossy(&body))
        }
        e => format!("cannot reach the agent: {e}"),
    }
}

fn read_json(r: crate::http::Response) -> Result<Value, String> {
    serde_json::from_reader(r.into_reader().take(MAX_JSON)).map_err(|e| format!("bad answer from the agent: {e}"))
}

struct Link {
    agent: crate::http::Agent,
    base: String,
    auth: String,
    since: u64,
}

impl Link {
    fn new(base: String, password: &str) -> Link {
        let agent = crate::http::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(3))
            .timeout(Duration::from_secs(10))
            .redirects(0)
            .build();
        let auth = format!("Basic {}", crate::server::b64_encode(format!("admin:{password}").as_bytes()));
        Link { agent, base, auth, since: 0 }
    }

    fn get(&self, path: &str) -> Result<crate::http::Response, String> {
        self.agent.get(&format!("{}{path}", self.base)).set("Authorization", &self.auth).call().map_err(explain)
    }

    fn command(&self, cmd: RemoteCmd) -> Result<(), String> {
        let Some(body) = command_body(cmd) else { return Ok(()) };
        match cmd {
            // an agent without presets would ignore them and capture everything
            RemoteCmd::Start(p) if p != Preset::All => {
                if read_json(self.get("/api/traffic/status")?)?["preset"].is_null() {
                    return Err(TOO_OLD.into());
                }
            }
            _ => {}
        }
        self.agent
            .post(&format!("{}/api/traffic", self.base))
            .set("Authorization", &self.auth)
            .send_json(body)
            .map(|_| ())
            .map_err(explain)
    }

    /// Status, then new packets. The second value says that more are waiting.
    fn poll(&mut self, send: &impl Fn(RemoteMsg) -> bool) -> Result<bool, String> {
        let (msg, newest) = status(&read_json(self.get("/api/traffic/status")?)?, &mut self.since)?;
        send(msg);

        let r = self.get(&pcap_path(self.since))?;
        let next = r.header("X-Next-Seq").map(String::from);
        let missed = r.header("X-Missed").map(String::from);
        let mut data = Vec::new();
        r.into_reader().take(MAX_PCAP + 1).read_to_end(&mut data).map_err(|e| format!("cannot reach the agent: {e}"))?;
        let (messages, more) = batch(&data, next.as_deref(), missed.as_deref(), newest, &mut self.since)?;
        for m in messages {
            send(m);
        }
        Ok(more)
    }

    fn run(mut self, cmds: &mpsc::Receiver<RemoteCmd>, send: impl Fn(RemoteMsg) -> bool) {
        let mut wait = Duration::ZERO;
        loop {
            match cmds.recv_timeout(wait) {
                Ok(cmd) => {
                    if let Err(e) = self.command(cmd) {
                        if !send(RemoteMsg::Refused(e)) {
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

} // native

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
    fn the_connection_table_is_read_as_the_agent_wrote_it() {
        let flow = json!({"local": "192.0.2.10", "local_port": 5000, "remote": "198.51.100.20", "remote_port": 443, "transport": "TCP",
            "proto": "TLS", "name": null, "up": 1200, "down": null, "packets": null, "state": "ESTABLISHED", "hostname": "x"});
        let got = table(&json!({"source": "conntrack", "error": null, "flows": [flow, {"local": "nonsense"}]})).unwrap().unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].transport, got[0].proto, got[0].remote_port), (Transport::Tcp, Proto::Tls, 443));
        assert_eq!((got[0].up, got[0].down, got[0].packets, got[0].name.as_deref()), (Some(1200), None, None, None));
        assert!(table(&json!({"source": "capture", "error": null, "flows": []})).is_none());
        assert_eq!(table(&json!({"source": "conntrack", "error": "no table", "flows": []})), Some(Err("no table".into())));
        assert_eq!(table(&Value::Null), Some(Err(BAD_ANSWER.into())));
    }

    #[test]
    fn answers_that_are_not_the_agents_are_refused() {
        let mut since = 7;
        assert!(status(&json!({"error": "x"}), &mut since).is_err());
        let (_, newest) = status(&json!({"running": true, "next_seq": 3}), &mut since).unwrap();
        assert_eq!((newest, since), (3, 0), "the agent started again");
        let empty = crate::traffic::pcap::to_bytes([]);
        assert!(batch(&empty, None, None, 3, &mut since).is_err());
        let (messages, more) = batch(&empty, Some("2"), Some("4"), 3, &mut since).unwrap();
        assert!(matches!(messages.as_slice(), [RemoteMsg::Missed(4)]) && more && since == 2);
        assert!(batch(&vec![0; MAX_PCAP as usize + 1], Some("3"), None, 3, &mut since).is_err());
        assert_eq!(refusal(401, ""), "the agent refused the password");
        assert_eq!(refusal(400, r#"{"error":"stop it first"}"#), "stop it first");
        assert_eq!(refusal(500, "<html>"), "the agent answered HTTP 500");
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
        r.send(RemoteCmd::Start(Preset::All));
        let mut got = Vec::new();
        assert!(until(&r, |m| {
            match m {
                RemoteMsg::Packets(p) => got.extend(p),
                RemoteMsg::Error(e) | RemoteMsg::Refused(e) => panic!("{e}"),
                RemoteMsg::Status { .. } | RemoteMsg::Table(_) => {}
                RemoteMsg::Missed(n) => panic!("missed {n}"),
            }
            got.len() >= 3
        }));
        assert_eq!(got.len(), 3);
        assert_eq!(got[2].data, udp_frame(2002));
        r.send(RemoteCmd::Stop);
        assert!(until(&r, |m| {
            assert!(!matches!(m, RemoteMsg::Packets(_)), "sent twice");
            matches!(m, RemoteMsg::Status { running: false, error: None, .. })
        }));
        drop(r);
        assert!(wait_for(|| Arc::strong_count(&alive) == 1), "the thread is still running");
    }

    #[test]
    fn a_preset_is_sent_and_a_refusal_is_reported() {
        let addr = agent();
        let r = Remote::start(addr.clone(), "pw".into(), || {});
        r.send(RemoteCmd::Start(Preset::Dns));
        assert!(until(&r, |m| matches!(m, RemoteMsg::Status { running: true, preset: Some(Preset::Dns), .. })));
        r.send(RemoteCmd::Start(Preset::Port(80)));
        assert!(until(&r, |m| matches!(m, RemoteMsg::Refused(e) if e.contains("stop it first"))));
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
