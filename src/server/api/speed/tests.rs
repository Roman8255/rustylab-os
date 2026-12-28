//! LAN, history and the proxy test against stand-ins on localhost.
use super::super::testing::{post, Fake};
use super::*;
use crate::server::testkit::{auth, raw};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

fn get(addr: SocketAddr, path: &str) -> Value {
    let r = crate::http::get(&format!("http://{addr}{path}")).set("Authorization", &auth("pw")).call().unwrap();
    r.into_json().unwrap()
}

/// An HTTP proxy that opens a tunnel wherever it is asked to.
fn tunnel() -> (u16, Arc<Mutex<usize>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let used: Arc<Mutex<usize>> = Default::default();
    let count = used.clone();
    std::thread::spawn(move || {
        for client in l.incoming().flatten() {
            let count = count.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(client.try_clone().unwrap());
                let mut first = String::new();
                r.read_line(&mut first).unwrap();
                let to = first.split_whitespace().nth(1).unwrap_or("").to_string();
                let mut line = String::new();
                while r.read_line(&mut line).unwrap_or(0) > 2 {
                    line.clear();
                }
                let server = TcpStream::connect(to).unwrap();
                *count.lock().unwrap() += 1;
                let mut client_w = client;
                client_w.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").unwrap();
                let mut server_r = server.try_clone().unwrap();
                std::thread::spawn(move || std::io::copy(&mut server_r, &mut client_w));
                let _ = std::io::copy(&mut r, &mut &server);
            });
        }
    });
    (port, used)
}

/// A stand-in Mihomo with a speed test group; `chain` is the group the connections go through.
fn mihomo(mixed_port: u16, chain: &'static str) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let chosen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(vec!["a".into()]));
    let log = chosen.clone();
    std::thread::spawn(move || {
        for stream in l.incoming().flatten() {
            let mut stream = stream;
            let mut r = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            r.read_line(&mut first).unwrap();
            let mut length = 0;
            let mut line = String::new();
            while r.read_line(&mut line).unwrap() > 2 {
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                line.clear();
            }
            let mut body = vec![0; length];
            r.read_exact(&mut body).unwrap();
            let mut words = first.split_whitespace();
            let (method, path) = (words.next().unwrap(), words.next().unwrap());
            if method == "PUT" {
                let v: Value = serde_json::from_slice(&body).unwrap();
                log.lock().unwrap().push(v["name"].as_str().unwrap().into());
            }
            let now = log.lock().unwrap().last().unwrap().clone();
            let answer = match path {
                "/configs" => json!({"mixed-port": mixed_port}),
                "/proxies" => json!({"proxies": {"Speedtest": {"type": "Selector", "now": now, "all": ["a", "b"]}}}),
                "/connections" => json!({"connections": [{"metadata": {"host": "", "destinationIP": "127.0.0.1"}, "chains": ["b", chain]}]}),
                p if p.contains("/delay") => json!({"delay": 42}),
                _ => json!({}),
            }
            .to_string();
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
        }
    });
    (addr, chosen)
}

fn up(tag: &str, chain: &'static str) -> (SocketAddr, Arc<Shared>, Arc<Mutex<Vec<String>>>, Arc<Mutex<usize>>) {
    let (port, used) = tunnel();
    let (core, chosen) = mihomo(port, chain);
    let fake = Fake::default().on("uci -q get nikki.mixin.api_listen", &format!("127.0.0.1:{}\n", core.port()));
    let (addr, sh) = fake.serve(tag);
    {
        let mut s = sh.speed.lock().unwrap();
        s.url = speedtest::testing::server(false);
        s.plan = speedtest::testing::QUICK;
    }
    (addr, sh, chosen, used)
}

fn finished(addr: SocketAddr) -> Value {
    for _ in 0..600 {
        let v = get(addr, "/api/proxy-speedtest");
        if v["running"].is_null() && (!v["result"].is_null() || !v["error"].is_null()) {
            return v;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the test did not finish");
}

#[test]
fn a_node_is_measured_through_the_proxy_and_the_group_is_put_back() {
    let (addr, _sh, chosen, used) = up("speed-proxy", "Speedtest");
    assert_eq!(get(addr, "/api/proxy-speedtest")["group"], "Speedtest");
    assert_eq!(post(addr, "/api/proxy-speedtest", json!({"node": "nobody"})).0, 400);
    assert_eq!(post(addr, "/api/proxy-speedtest", json!({"node": "b"})).0, 200);
    let v = finished(addr);
    assert!(v["result"]["down"].as_f64().unwrap() > 1.0, "{v}");
    assert_eq!(v["result"]["latency"], 42);
    assert!(*used.lock().unwrap() > 0, "it must go through the proxy");
    assert_eq!(*chosen.lock().unwrap(), ["a", "b", "a"]);
    let history = get(addr, "/api/speed-history");
    assert_eq!((history["items"][0]["mode"].as_str(), history["items"][0]["target"].as_str()), (Some("proxy"), Some("b")));
}

#[test]
fn traffic_that_misses_the_group_gives_no_result() {
    let (addr, _sh, chosen, _) = up("speed-unrouted", "DIRECT");
    assert_eq!(post(addr, "/api/proxy-speedtest", json!({"node": "b"})).0, 200);
    let v = finished(addr);
    assert_eq!(v["error"], NOT_ROUTED);
    assert!(v["result"].is_null());
    assert_eq!(*chosen.lock().unwrap().last().unwrap(), "a");
    assert_eq!(get(addr, "/api/speed-history")["items"].as_array().unwrap().len(), 0);
}

#[test]
fn history_is_kept_bounded_and_deleted() {
    let (addr, sh) = Fake::default().serve("speed-history");
    assert_eq!(post(addr, "/api/speed-history", json!({"mode": "proxy", "down": 1})).0, 400);
    assert_eq!(post(addr, "/api/speed-history", json!({"mode": "wan"})).0, 400);
    for i in 0..KEPT + 2 {
        add(&sh, "wan", "x", &json!({"down": i, "up": null})).unwrap();
    }
    assert_eq!(post(addr, "/api/speed-history", json!({"mode": "lan", "down": 900, "latency": 2.5, "target": "app"})).0, 200);
    let v = get(addr, "/api/speed-history");
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), KEPT);
    assert_eq!((items[0]["mode"].as_str(), items[0]["up"].is_null()), (Some("lan"), true));
    assert_eq!(post(addr, "/api/speed-history/delete", json!({"id": items[0]["id"]})).0, 200);
    assert_eq!(get(addr, "/api/speed-history")["items"].as_array().unwrap().len(), KEPT - 1);
    assert_eq!(post(addr, "/api/speed-history/delete", json!({"all": true})).0, 200);
    assert_eq!(get(addr, "/api/speed-history")["items"].as_array().unwrap().len(), 0);
}

#[test]
fn the_lan_test_needs_the_password_and_takes_large_uploads() {
    let (addr, _sh) = Fake::default().serve("speed-lan");
    assert_eq!(get(addr, "/api/lan-speed/ping")["ok"], true);
    let r = crate::http::get(&format!("http://{addr}/api/lan-speed/down?bytes=999999999")).set("Authorization", &auth("pw")).call().unwrap();
    assert_eq!(r.header("content-length"), Some(DOWN_MAX.to_string().as_str()));
    let upload = |auth_line: &str, length: usize| {
        let head = format!("POST /api/lan-speed/up HTTP/1.1\r\nHost: localhost\r\n{auth_line}Content-Type: application/json\r\nContent-Length: {length}\r\n\r\n");
        raw(addr, &(head + &"x".repeat(if length > 1 << 20 { 0 } else { length })))
    };
    assert!(upload(&format!("Authorization: {}\r\n", auth("pw")), 1 << 20).starts_with("HTTP/1.1 200"));
    // a short one is read with the head and must not be waited for again
    assert!(upload(&format!("Authorization: {}\r\n", auth("pw")), 100).starts_with("HTTP/1.1 200"));
    assert!(upload("", 100_000).starts_with("HTTP/1.1 401"));
    // the password comes first, then the size
    let over = crate::server::http::LAN_UP_MAX as usize + 1;
    assert!(upload("", over).starts_with("HTTP/1.1 401"));
    assert!(upload(&format!("Authorization: {}\r\n", auth("pw")), over).starts_with("HTTP/1.1 400"));
}
