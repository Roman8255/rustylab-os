//! The proxy requests against a stand-in Mihomo on localhost.
use super::super::testing::{post, put, Fake};
use super::super::autopilot::{decide, parse_config, Engine, Lane, Mode};
use super::super::proxy_traffic::Sampler;
use super::*;
use crate::server::testkit::auth;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener};

type Log = Arc<Mutex<Vec<String>>>;

/// Answers like Mihomo and writes down every request. Node `dead` does not answer delay tests.
fn mihomo() -> (SocketAddr, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let log: Log = Default::default();
    let seen = log.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let (mut length, mut key) = (0, String::new());
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                if lower.starts_with("authorization:") {
                    key = line.trim().to_string();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let line = first.trim().trim_end_matches(" HTTP/1.1").to_string();
            seen.lock().unwrap().push(format!("{line} {} [{key}]", String::from_utf8_lossy(&body)));
            let path = line.split_once(' ').unwrap().1;
            let (code, answer) = if !key.ends_with("Bearer s3cret") {
                (401, "{}".to_string())
            } else if path == "/configs" {
                (200, r#"{"mode":"Rule","tun":{"stack":"mixed"}}"#.into())
            } else if path == "/version" {
                (200, r#"{"version":"v1.19"}"#.into())
            } else if path == "/proxies" {
                (200, r#"{"proxies":{"GLOBAL":{"type":"Selector","all":["Proxy /1","Auto","DIRECT"],"now":"DIRECT"},"Auto":{"type":"URLTest","all":["a"],"now":"a"},"Proxy /1":{"type":"Selector","all":["dead","b c","DIRECT"],"now":"dead"},"b c":{"type":"ss","history":[{"delay":80}]}}}"#.into())
            } else if path == "/providers/rules" {
                (200, r#"{"providers":{"ads":{"behavior":"domain","ruleCount":3,"updatedAt":"2026-01-02"}}}"#.into())
            } else if path == "/rules" {
                (200, r#"{"rules":[{},{}]}"#.into())
            } else if path.starts_with("/proxies/gone/delay") {
                (404, "{}".into())
            } else if path == "/providers/proxies" {
                (200, r#"{"providers":{"sub":{"vehicleType":"HTTP"},"default":{"vehicleType":"Compatible"}}}"#.into())
            } else if path.starts_with("/providers/proxies/sub/gone/healthcheck") {
                (200, r#"{"delay":70}"#.into())
            } else if path.starts_with("/proxies/dead/delay") {
                (503, "{}".into())
            } else if path.contains("/delay") {
                (200, r#"{"delay":90}"#.into())
            } else {
                (200, "{}".into())
            };
            let _ = write!(stream, "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
        }
    });
    (addr, log)
}

fn agent(tag: &str) -> (SocketAddr, Arc<Shared>, Log) {
    let (core, log) = mihomo();
    let fake = Fake::default().on("uci -q get nikki.mixin.api_listen", &format!("[::]:{}\n", core.port())).on("uci -q get nikki.mixin.api_secret", "s3cret\n");
    // `[::]` means this machine
    let (addr, sh) = fake.serve(tag);
    (addr, sh, log)
}

fn read(addr: SocketAddr, path: &str) -> (Value, String) {
    let text = crate::http::get(&format!("http://{addr}{path}")).set("Authorization", &auth("pw")).call().unwrap().into_string().unwrap();
    (serde_json::from_str(&text).unwrap(), text)
}

fn token(addr: SocketAddr, op: &str, target: &str) -> String {
    let (_, v) = post(addr, "/api/confirm", json!({"op": op, "target": target}));
    std::thread::sleep(Duration::from_millis(500));
    v["token"].as_str().unwrap().into()
}

fn sent(log: &Log, start: &str) -> Vec<String> {
    log.lock().unwrap().iter().filter(|l| l.starts_with(start)).cloned().collect()
}

#[test]
fn status_is_read_with_the_secret_and_never_tells_it() {
    let (addr, _, _) = agent("proxy-status");
    let (v, text) = read(addr, "/api/proxy/status");
    assert_eq!(v["available"], true, "{v}");
    assert_eq!((v["mode"].as_str(), v["rules"].as_u64(), v["delays"]["b c"].as_u64()), (Some("rule"), Some(2), Some(80)));
    let names: Vec<&str> = v["groups"].as_array().unwrap().iter().map(|g| g["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Proxy /1", "Auto"]);
    assert_eq!(v["providers"][0]["count"], 3);
    assert!(!text.contains("s3cret"), "{text}");
}

#[test]
fn a_silent_core_is_said_to_be_unavailable() {
    let (addr, sh) = Fake::default().on("uci -q get nikki.mixin.api_listen", "127.0.0.1:1").serve("proxy-none");
    assert_eq!(read(addr, "/api/proxy/status").0["available"], false);
    assert!(!sample(&sh));
    assert_eq!(read(addr, "/api/proxy/flows").0["available"], false);
    assert_eq!(post(addr, "/api/proxy/delay", json!({})).0, 400);
}

#[test]
fn changes_reach_the_core_and_the_mode_wants_a_token() {
    let (addr, _, log) = agent("proxy-act");
    assert_eq!(post(addr, "/api/proxy/mode", json!({"mode": "global"})).0, 400);
    assert!(sent(&log, "PATCH").is_empty());
    let t = token(addr, "proxy-mode", "global");
    assert_eq!(post(addr, "/api/proxy/mode", json!({"mode": "global", "token": t})).0, 200);
    assert!(sent(&log, "PATCH /configs")[0].contains(r#""mode":"global""#));
    // names go as one path segment; only what the group offers can be chosen
    assert_eq!(post(addr, "/api/proxy/select", json!({"group": "Proxy /1", "name": "nobody"})).0, 400);
    assert_eq!(post(addr, "/api/proxy/select", json!({"group": "Auto", "name": "a"})).0, 400);
    assert_eq!(post(addr, "/api/proxy/select", json!({"group": "Proxy /1", "name": "b c"})).0, 200);
    assert!(sent(&log, "PUT /proxies/Proxy%20%2F1 ")[0].contains(r#""name":"b c""#));
    assert_eq!(post(addr, "/api/proxy/close", json!({"all": true})).0, 400);
    assert!(sent(&log, "DELETE").is_empty());
    assert_eq!(post(addr, "/api/proxy/close", json!({"id": "x/y"})).0, 200);
    assert_eq!(sent(&log, "DELETE /connections/x%2Fy").len(), 1);
    assert_eq!(post(addr, "/api/proxy/rules", json!({})).0, 200);
    for _ in 0..500 {
        if read(addr, "/api/proxy/status").0["job"]["running"] == false {
            assert_eq!(sent(&log, "PUT /providers/rules/ads").len(), 1);
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the update did not end");
}

fn conn(id: &str, up: u64, down: u64, node: &str) -> Value {
    json!({"id": id, "upload": up, "download": down, "chains": [node, "Proxy"], "rule": "DomainSuffix", "rulePayload": "example.org",
        "metadata": {"host": "www.example.org", "sourceIP": "192.0.2.10", "destinationPort": "443", "network": "tcp", "destinationGeoIP": ["at"]}})
}

#[test]
fn only_the_growth_between_two_looks_is_counted() {
    let mut s = Sampler::default();
    let answer = |c: Vec<Value>| json!({"connections": c, "memory": 5});
    let at = 1_000_000;
    s.take(Some(&answer(vec![conn("1", 1000, 5000, "node")])), at);
    assert_eq!(s.report("24h", at)["proxy_down"], 0, "the first look is the baseline");
    s.take(Some(&answer(vec![conn("1", 1500, 9000, "node"), conn("2", 10, 20, "DIRECT"), conn("3", 7, 7, "REJECT")])), at + 5);
    let r = s.report("24h", at + 5);
    assert_eq!((r["proxy_up"].as_u64(), r["proxy_down"].as_u64(), r["direct_down"].as_u64()), (Some(500), Some(4000), Some(20)));
    assert_eq!((r["countries"][0]["key"].as_str(), r["clients"][0]["key"].as_str()), (Some("AT"), Some("192.0.2.10")));
    assert_eq!(s.report("7d", at + 5)["proxy_down"], 4000);
    let flows = s.flows(1);
    assert_eq!((flows["total"].as_u64(), flows["conns"].as_array().unwrap().len(), flows["proxy_down_rate"].as_u64()), (Some(3), 1, Some(800)));
    assert_eq!(flows["history"], json!([Value::Null, [100, 800]]), "the first look has no speed");
    assert_eq!(r["groups"][0]["key"], "Proxy");
    // a counter that went back and a silence are no traffic
    s.take(Some(&answer(vec![conn("1", 1, 1, "node")])), at + 10);
    s.take(None, at + 15);
    s.take(Some(&answer(vec![conn("1", 90_000, 90_000, "node")])), at + 20);
    assert_eq!(s.report("24h", at + 20)["proxy_down"], 4000);
    assert_eq!(s.report("24h", at + 100 * 3600)["since_s"], Value::Null);
}

#[test]
fn counted_traffic_is_there_after_a_restart() {
    let (_, sh, _) = agent("proxy-store");
    let mut s = Sampler::default();
    let at = 2_000_000;
    s.take(Some(&json!({"connections": [conn("1", 0, 0, "node")]})), at);
    s.take(Some(&json!({"connections": [conn("1", 3, 4, "node")]})), at + 5);
    s.store(&sh.host, at + 5);
    let mut again = Sampler::default();
    again.restore(&sh.host, at + 10);
    assert_eq!(again.report("24h", at + 10)["proxy_down"], 4);
    assert_eq!(again.report("30d", at + 10)["proxy_down"], 4);
}

const LANES: &str = r#"{"lanes": [{"group": "Proxy /1", "nodes": ["dead", "b c"]}], "cooldown_s": 100}"#;

#[test]
fn the_autopilot_waits_for_a_second_failure_and_comes_back_slowly() {
    let cfg = parse_config(LANES).unwrap();
    let nodes = cfg.lanes[0].1.clone();
    let delays = |all: &[(&str, u32)]| all.iter().map(|(n, d)| (n.to_string(), *d)).collect::<HashMap<_, _>>();
    let mut lane = Lane::default();
    let dead = delays(&[("b c", 90)]);
    assert_eq!(decide(&mut lane, &nodes, &dead, "dead", &cfg, 1000), None);
    assert_eq!(decide(&mut lane, &nodes, &dead, "dead", &cfg, 1060).unwrap().0, "b c");
    let well = delays(&[("dead", 50), ("b c", 90)]);
    assert_eq!(decide(&mut lane, &nodes, &well, "b c", &cfg, 1120), None);
    assert_eq!(decide(&mut lane, &nodes, &well, "b c", &cfg, 1180), None);
    assert_eq!(decide(&mut lane, &nodes, &well, "b c", &cfg, 1240).unwrap().0, "dead");
    assert!(parse_config("{\"lanes\": []}").is_none());
}

#[test]
fn watching_locking_and_hand_made_choices_switch_nothing() {
    let cfg = parse_config(LANES).unwrap();
    let nodes = cfg.lanes[0].1.clone();
    let dead: HashMap<String, u32> = [("b c".to_string(), 90)].into();
    let mut e = Engine::default();
    for at in [10, 70, 130] {
        assert_eq!(e.check("g", &nodes, &dead, "dead", &cfg, at), None, "observe");
    }
    e.set_mode(Mode::Managed, 140);
    e.set_lock("g", true, 141);
    assert_eq!(e.check("g", &nodes, &dead, "dead", &cfg, 200), None, "locked");
    e.set_lock("g", false, 201);
    assert_eq!(e.check("g", &nodes, &dead, "dead", &cfg, 260).as_deref(), Some("b c"));
    // someone else moved the group
    assert_eq!(e.check("g", &nodes, &dead, "other", &cfg, 320), None);
    assert!(e.lanes["g"].overridden);
}

#[test]
fn a_managed_autopilot_switches_the_core() {
    let (addr, sh, log) = agent("proxy-pilot");
    assert_eq!(post(addr, "/api/autopilot/mode", json!({"mode": "paused"})).0, 400, "not set up");
    assert_eq!(read(addr, "/api/autopilot").0["configured"], false);
    put(&sh, "etc/rustylab/autopilot.json", LANES);
    super::super::autopilot::tick(&sh, 1000);
    super::super::autopilot::tick(&sh, 2000);
    assert!(sent(&log, "PUT").is_empty(), "observing never switches");
    assert_eq!(post(addr, "/api/autopilot/mode", json!({"mode": "managed"})).0, 400);
    let t = token(addr, "nikki-op", "autopilot-managed");
    assert_eq!(post(addr, "/api/autopilot/mode", json!({"mode": "managed", "token": t})).0, 200);
    super::super::autopilot::tick(&sh, 3000);
    assert!(sent(&log, "PUT /proxies/Proxy%20%2F1 ")[0].contains(r#""name":"b c""#));
    let v = read(addr, "/api/autopilot").0;
    assert_eq!((v["mode"].as_str(), v["events"][0]["kind"].as_str()), (Some("managed"), Some("switch")));
}

#[test]
fn a_node_of_a_provider_is_asked_there_and_an_unknown_one_is_not_called_dead() {
    let (_, sh, log) = agent("proxy-provider");
    let core = Mihomo::find(&sh).unwrap();
    assert_eq!(core.delay("gone", "https://example.org/"), Ok(Some(70)));
    assert_eq!(sent(&log, "GET /providers/proxies/sub/gone/healthcheck").len(), 1);
    assert_eq!(core.delay("dead", "https://example.org/"), Ok(None));
    let wrong = Mihomo { base: core.base.clone(), secret: "no".into() };
    assert!(wrong.delay("b c", "https://example.org/").is_err());
}

#[test]
fn a_silent_line_and_an_early_hand_made_choice_switch_nothing() {
    let cfg = parse_config(LANES).unwrap();
    let nodes = cfg.lanes[0].1.clone();
    let mut e = Engine::default();
    e.set_mode(Mode::Managed, 1);
    for at in [10, 70, 130] {
        assert_eq!(e.check("g", &nodes, &HashMap::new(), "dead", &cfg, at), None);
    }
    // the first failed check after the silence is only the first
    let back: HashMap<String, u32> = [("b c".to_string(), 90)].into();
    assert_eq!(e.check("g", &nodes, &back, "dead", &cfg, 190), None);

    let (addr, sh, log) = agent("proxy-early");
    put(&sh, "etc/rustylab/autopilot.json", LANES);
    let t = token(addr, "nikki-op", "autopilot-managed");
    assert_eq!(post(addr, "/api/autopilot/mode", json!({"mode": "managed", "token": t})).0, 200);
    assert_eq!(post(addr, "/api/proxy/select", json!({"group": "Proxy /1", "name": "DIRECT"})).0, 200);
    super::super::autopilot::tick(&sh, 1000);
    super::super::autopilot::tick(&sh, 2000);
    assert_eq!(sent(&log, "PUT").len(), 1, "only the choice by hand");
    assert_eq!(read(addr, "/api/autopilot").0["lanes"][0]["overridden"], true);
}
