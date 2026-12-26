use super::host::*;
use super::http::*;
use super::testkit::*;
use super::*;
use super::traffic_api::hex;
use crate::openwrt;
use crate::traffic::{self, flows, pcap};
use std::io::Read;
use std::time::Instant;
use crate::traffic::capture::fake::{header, record, udp_frame, wait_for, FakeSource};
use std::sync::Mutex as M;

#[test]
fn parses_linux_files() {
    assert_eq!(parse_uptime("3650.50 1"), 3650);
    assert!((parse_loadavg("0.42 0.3") - 0.42).abs() < 1e-6);
    assert_eq!(parse_meminfo("MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 400 kB\n"), (1024000, 409600));
    assert_eq!(parse_meminfo("MemTotal: 10 kB\nMemFree: 5 kB\n"), (10240, 5120));
    let dev = "  eth0: 1000 10 0 0 0 0 0 0 500 5 0 0 0 0 0 0\n";
    assert_eq!(parse_net_dev(dev, "eth0"), Some((1000, 500)));
    assert_eq!(parse_net_dev(dev, "wan"), None);
    assert_eq!(parse_ip_addr("2: eth0    inet 10.1.2.3/24 brd 10.1.2.255").as_deref(), Some("10.1.2.3"));
    assert_eq!(parse_uci_paused("firewall.cfg1=defaults\nfirewall.rustylab_pause_024CAB00000A=rule\nfirewall.rustylab_pause_024CAB00000A.src='lan'\n"), vec!["02:4C:AB:00:00:0A".to_string()]);
}

#[test]
fn input_checks_reject_odd_values() {
    assert!(valid_mac("02:4C:AB:00:00:0A") && !valid_mac("02:4C:AB:00:00") && !valid_mac("02:4C:AB:00:00:0G") && !valid_mac("; reboot ;"));
    assert!(valid_container("home-assistant_1.x") && !valid_container("-rm") && !valid_container("a b") && !valid_container("a;b") && !valid_container(""));
}

#[test]
fn base64_and_password_check() {
    assert_eq!(b64_encode(b"admin:secret"), "YWRtaW46c2VjcmV0");
    assert_eq!(b64_decode("YWRtaW46c2VjcmV0").unwrap(), b"admin:secret");
    assert!(authorized(Some(&auth("pw")), "pw"));
    assert!(!authorized(Some(&auth("nope")), "pw"));
    assert!(!authorized(None, "pw"));
    assert!(authorized(None, ""));
}

#[test]
fn refuses_network_listening_without_a_password() {
    let host = host("np", Box::new(SysRunner), Default::default());
    assert!(start(host, String::new(), "0.0.0.0:0").err().unwrap().contains("password"));
}

#[test]
fn serves_status_and_requires_the_password() {
    let (addr, sh, _) = up("status", "pw");
    let url = format!("http://{addr}/api/status");
    let e = crate::http::get(&url).call().unwrap_err();
    assert!(matches!(e, crate::http::Error::Status(401, _)));
    let v: Value = crate::http::get(&url).set("Authorization", &auth("pw")).call().unwrap().into_json().unwrap();
    assert_eq!(v["hostname"], "mockbox");
    assert_eq!(v["model"], "Test Router");
    assert_eq!(v["uptime_s"], 3650);
    assert_eq!(v["temp_c"], 48.0);
    assert_eq!(v["wan_ip"], "203.0.113.9");
    assert_eq!(v["leases"][0]["hostname"], "studio-mac");
    assert_eq!(v["leases"][0]["paused"], true);
    assert_eq!(v["containers"][0]["name"], "web");
    let page = crate::http::get(&format!("http://{addr}/")).set("Authorization", &auth("pw")).call().unwrap().into_string().unwrap();
    assert!(page.contains("RustyLab OS"));
    let code = |path: &str, pw: &str| match crate::http::get(&format!("http://{addr}{path}")).set("Authorization", &auth(pw)).call() {
        Ok(r) => r.status(),
        Err(crate::http::Error::Status(c, _)) => c,
        Err(e) => panic!("{e}"),
    };
    for file in ["/", "/app.css", "/core.js", "/start.js"] {
        assert_eq!((code(file, "pw"), code(file, "no")), (200, 401), "{file}");
    }
    assert_eq!((code("/nothing.js", "pw"), code("/api/nothing", "pw")), (404, 404));
    assert!(sh.status.lock().unwrap().hist.len() >= 1);
}

#[test]
fn commands_are_validated_and_run_without_a_shell() {
    let (addr, _, log) = up("cmd", "pw");
    let post = |path: &str, body: Value, json: bool| {
        let mut r = crate::http::post(&format!("http://{addr}{path}")).set("Authorization", &auth("pw"));
        r = r.set("Content-Type", if json { "application/json" } else { "text/plain" });
        r.send_string(&body.to_string())
    };
    // not JSON: refused, nothing runs
    assert!(matches!(post("/api/action", json!({"name": "reboot"}), false).unwrap_err(), crate::http::Error::Status(415, _)));
    assert!(!log.lock().unwrap().iter().any(|l| l.starts_with("reboot")));
    // bad input
    assert!(matches!(post("/api/pause", json!({"mac": "x; reboot", "pause": true}), true).unwrap_err(), crate::http::Error::Status(400, _)));
    assert!(matches!(post("/api/docker", json!({"name": "a;b", "action": "stop"}), true).unwrap_err(), crate::http::Error::Status(400, _)));
    assert!(matches!(post("/api/docker", json!({"name": "web", "action": "rm"}), true).unwrap_err(), crate::http::Error::Status(400, _)));
    assert!(matches!(post("/api/action", json!({"name": "format-disk"}), true).unwrap_err(), crate::http::Error::Status(400, _)));
    // good requests
    assert!(post("/api/pause", json!({"mac": "02:4c:ab:00:00:0b", "pause": true}), true).is_ok());
    assert!(post("/api/docker", json!({"name": "web", "action": "restart"}), true).is_ok());
    assert!(post("/api/action", json!({"name": "dns"}), true).is_ok());
    let l = log.lock().unwrap().join("\n");
    for want in ["uci set firewall.rustylab_pause_024CAB00000B.src_mac=02:4C:AB:00:00:0B", "uci commit firewall", "/etc/init.d/firewall reload", "docker restart web", "/etc/init.d/dnsmasq restart"] {
        assert!(l.contains(want), "missing {want:?} in\n{l}");
    }
}

#[test]
fn speed_test_runs_once_at_a_time_and_ends_in_the_status() {
    let (addr, sh, _) = up("speed", "pw");
    {
        let mut s = sh.speed.lock().unwrap();
        s.url = speedtest::testing::server(false);
        s.plan = speedtest::testing::QUICK;
    }
    let post = |pw: &str| crate::http::post(&format!("http://{addr}/api/speedtest")).set("Authorization", &auth(pw)).send_json(json!({}));
    assert!(matches!(post("nope").unwrap_err(), crate::http::Error::Status(401, _)));
    assert!(sh.status_json()["speedtest"]["running"].is_null());
    assert!(post("pw").is_ok());
    assert!(matches!(post("pw").unwrap_err(), crate::http::Error::Status(400, _)));
    let until = Instant::now() + Duration::from_secs(20);
    let v = loop {
        let v = sh.status_json()["speedtest"].clone();
        if v["running"].is_null() { break v; }
        assert!(Instant::now() < until, "still running: {v}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(v["result"]["down_mbps"].as_f64().unwrap() > 1.0, "{v}");
    assert!(v["error"].is_null());
}

#[test]
fn rate_comes_from_counter_changes() {
    let (_, sh, _) = up("rate", "");
    let dev = sh.host.root.join("proc/net/dev");
    std::thread::sleep(Duration::from_millis(300));
    std::fs::write(&dev, "  eth0: 126000000 10 0 0 0 0 0 0 25500000 5 0 0 0 0 0 0\n").unwrap();
    sh.refresh(false);
    let (u, d) = *sh.status.lock().unwrap().hist.back().unwrap();
    assert!(d > 100.0, "download should be large, got {d}");
    assert!(u > 10.0 && u < d, "upload should be smaller, got {u}");
}

fn traffic_post(addr: SocketAddr, action: &str) -> Result<crate::http::Response, Box<crate::http::Error>> {
    crate::http::post(&format!("http://{addr}/api/traffic"))
        .set("Authorization", &auth("pw"))
        .send_json(json!({"action": action}))
        .map_err(Box::new)
}

/// An agent whose capture reads `n` UDP packets with source ports 1000, 1001, ...
fn up_traffic(tag: &str, n: u16) -> (SocketAddr, Arc<Shared>, Arc<M<Vec<String>>>) {
    let mut first = header();
    for i in 0..n {
        first.extend(record(100 + i as u32, &udp_frame(1000 + i)));
    }
    let log = Arc::new(M::new(Vec::new()));
    let source = FakeSource { first, ..Default::default() };
    let (a, s) = start(host(tag, Box::new(Rec(log.clone())), source), "pw".into(), "127.0.0.1:0").unwrap();
    (a, s, log)
}

#[test]
fn capture_from_start_to_download() {
    let (addr, sh, log) = up_traffic("traffic", 5);
    let st = get_json(addr, "/api/traffic/status");
    assert_eq!((&st["running"], &st["iface"], &st["count"], &st["error"]), (&json!(false), &json!("br-lan"), &json!(0), &Value::Null));
    // a traffic command runs nothing on the router
    let commands = |log: &M<Vec<String>>| log.lock().unwrap().iter().filter(|l| l.starts_with("uci") || l.starts_with("docker")).count();
    let before = commands(&log);
    let ok: Value = traffic_post(addr, "start").unwrap().into_json().unwrap();
    assert_eq!(ok["ok"], true);
    assert_eq!(commands(&log), before);
    assert!(wait_for(|| sh.store().packets().len() == 5), "packets did not arrive");
    assert_eq!(get_json(addr, "/api/traffic/status")["running"], true);

    let all = get_json(addr, "/api/traffic/packets");
    let list = all["packets"].as_array().unwrap();
    assert_eq!(list.len(), 5);
    assert_eq!(all["next"], list[4]["seq"].as_u64().unwrap() + 1);
    for k in ["seq", "t_us", "len", "src", "dst", "proto", "info"] {
        assert!(!list[0][k].is_null(), "{k}");
    }
    assert_eq!(list[0]["src"], "10.0.0.10");
    // paging: no gaps, no repeats
    let mut seen = Vec::new();
    let mut since = 0;
    loop {
        let page = get_json(addr, &format!("/api/traffic/packets?since={since}&limit=2"));
        let got = page["packets"].as_array().unwrap();
        if got.is_empty() {
            break;
        }
        seen.extend(got.iter().map(|p| p["seq"].as_u64().unwrap()));
        since = page["next"].as_u64().unwrap();
    }
    assert_eq!(seen, list.iter().map(|p| p["seq"].as_u64().unwrap()).collect::<Vec<_>>());
    // a percent-encoded filter
    let f = get_json(addr, "/api/traffic/packets?filter=port%201002&limit=1");
    assert_eq!(f["packets"].as_array().unwrap().len(), 1, "{f}");

    let one = get_json(addr, &format!("/api/traffic/packet?seq={}", seen[0]));
    assert_eq!(one["hex"], hex(&udp_frame(1000)));
    assert!(!one["layers"].as_array().unwrap().is_empty());
    assert_eq!(get_code(addr, "/api/traffic/packet?seq=999999"), 404);

    let r = get(addr, "/api/traffic/pcap").unwrap();
    assert_eq!(r.header("X-Next-Seq").unwrap(), since.to_string());
    let mut bytes = Vec::new();
    r.into_reader().read_to_end(&mut bytes).unwrap();
    let back = pcap::from_bytes(&bytes, 100).unwrap();
    assert_eq!(back.len(), 5);
    assert_eq!(back[4].data, udp_frame(1004));
    let r = get(addr, &format!("/api/traffic/pcap?since={}&limit=2", seen[1])).unwrap();
    assert_eq!(r.header("X-Next-Seq").unwrap(), seen[3].to_string());

    let flows = get_json(addr, "/api/traffic/flows");
    assert_eq!(flows["source"], "capture");
    assert!(!flows["flows"].as_array().unwrap().is_empty());
    assert!(!flows["devices"].as_array().unwrap().is_empty());
    assert!(!flows["protocols"].as_array().unwrap().is_empty());

    traffic_post(addr, "stop").unwrap();
    assert_eq!(get_json(addr, "/api/traffic/status")["running"], false);
    traffic_post(addr, "clear").unwrap();
    assert_eq!(get_json(addr, "/api/traffic/status")["count"], 0);
}

#[test]
fn connections_come_from_the_kernel_table_without_a_capture() {
    let (addr, sh, _) = up_traffic("conntrack", 0);
    std::fs::create_dir_all(sh.host.root.join("proc/net")).unwrap();
    std::fs::write(
        sh.host.root.join("proc/net/nf_conntrack"),
        "ipv4     2 tcp      6 431999 ESTABLISHED src=192.168.1.10 dst=192.0.2.7 sport=50000 dport=443 src=192.0.2.7 dst=203.0.113.9 sport=443 dport=50000 [ASSURED] mark=0 use=1\n",
    )
    .unwrap();
    let v = get_json(addr, "/api/traffic/flows");
    assert_eq!(v["source"], "conntrack");
    assert_eq!(v["flows"][0]["remote"], "192.0.2.7");
    assert!(v["flows"][0]["up"].is_null() && v["flows"][0]["down"].is_null(), "not measured is null, not zero: {v}");
}

#[test]
fn public_ipv6_of_the_lan_counts_as_home() {
    let (addr, sh, _) = up_traffic("lan6", 0);
    assert_eq!(get_json(addr, "/api/traffic/status")["home6"], json!(["2001:db8:1:10::"]));
    std::fs::create_dir_all(sh.host.root.join("proc/net")).unwrap();
    std::fs::write(
        sh.host.root.join("proc/net/nf_conntrack"),
        "ipv6 10 tcp 6 10 ESTABLISHED src=2001:db8:1:10::20 dst=2001:db8:ffff::7 sport=50000 dport=443 src=2001:db8:ffff::7 dst=2001:db8:1:10::20 sport=443 dport=50000 use=1\n",
    )
    .unwrap();
    assert_eq!(get_json(addr, "/api/traffic/flows")["flows"][0]["local"], "2001:db8:1:10::20");
}

#[test]
fn devices_are_named_from_the_dhcp_leases() {
    let (addr, sh, _) = up_traffic("names", 0);
    sh.status.lock().unwrap().leases = openwrt::parse_leases("1 02:4c:ab:00:00:0a 10.0.0.10 studio-mac *\n1 02:4c:ab:00:00:0b 192.0.2.53 * *\n");
    sh.store().push(traffic::RawPacket { ts_us: 1, orig_len: 46, data: udp_frame(1000) });
    let p = &get_json(addr, "/api/traffic/packets")["packets"][0];
    assert_eq!((&p["src_name"], &p["dst_name"]), (&json!("studio-mac"), &Value::Null));
    let v = get_json(addr, "/api/traffic/flows");
    assert_eq!(v["devices"][0]["hostname"], "studio-mac");
    assert_eq!(v["flows"][0]["hostname"], "studio-mac");
}

#[test]
fn a_reader_that_fell_behind_is_told_how_much_it_missed() {
    let (addr, sh, _) = up_traffic("missed", 0);
    let push = |n| (0..n).for_each(|_| { sh.store().push(traffic::RawPacket { ts_us: 1, orig_len: 46, data: udp_frame(1) }); });
    let missed = |since: u64| get(addr, &format!("/api/traffic/pcap?since={since}")).unwrap().header("X-Missed").unwrap().to_string();
    *sh.store() = flows::Store::new(3, 1 << 20);
    push(2);
    assert_eq!((missed(0), missed(3)), ("0".into(), "0".into()));
    push(5); // 1..=7, of which 5, 6 and 7 are kept
    assert_eq!((missed(0), missed(3), missed(6)), ("0".into(), "2".into(), "0".into()));
    sh.traffic.clear();
    assert_eq!(missed(3), "0");
}

#[test]
fn flow_offloading_is_reported_or_unknown() {
    let (addr, _, _) = up_traffic("offload", 0);
    assert_eq!(get_json(addr, "/api/traffic/status")["offload"], true);
    struct Broken;
    impl Runner for Broken {
        fn run(&self, _: &str, _: &[&str]) -> Result<String, String> {
            Err("no".into())
        }
    }
    let (addr, _) = start(host("offload-unknown", Box::new(Broken), Default::default()), "pw".into(), "127.0.0.1:0").unwrap();
    assert_eq!(get_json(addr, "/api/traffic/status")["offload"], Value::Null);
}

#[test]
fn status_does_not_block_a_busy_capture() {
    let source = FakeSource { first: header(), ..Default::default() };
    let feed = source.feed.clone();
    let (addr, sh) = start(host("busy", Box::new(Rec(Default::default())), source), "pw".into(), "127.0.0.1:0").unwrap();
    traffic_post(addr, "start").unwrap();
    let tx = feed.lock().unwrap().clone().expect("running");
    let writer = std::thread::spawn(move || (0..20_000).for_each(|i| { let _ = tx.send(record(i, &udp_frame(1))); }));
    let shared = sh.clone();
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while shared.store().next_seq() <= 20_000 {
            shared.traffic_status();
        }
        let _ = done.send(());
    });
    assert!(finished.recv_timeout(Duration::from_secs(30)).is_ok(), "status and the capture block each other");
    writer.join().unwrap();
}

#[test]
fn traffic_needs_the_password() {
    let (addr, sh, _) = up_traffic("traffic-auth", 0);
    for p in ["status", "packets", "packet?seq=1", "pcap", "flows"] {
        let e = crate::http::get(&format!("http://{addr}/api/traffic/{p}")).call().unwrap_err();
        assert!(matches!(e, crate::http::Error::Status(401, _)), "{p}");
    }
    for pw in [None, Some("wrong")] {
        let mut r = crate::http::post(&format!("http://{addr}/api/traffic"));
        if let Some(pw) = pw {
            r = r.set("Authorization", &auth(pw));
        }
        assert!(matches!(r.send_json(json!({"action": "start"})).unwrap_err(), crate::http::Error::Status(401, _)));
    }
    assert!(!sh.traffic.running());
}

#[test]
fn bad_traffic_input_is_refused_and_the_agent_lives_on() {
    let (addr, sh, _) = up_traffic("traffic-bad", 0);
    for p in [
        "packets?since=%",
        "packets?since=%2",
        "packets?filter=%é",
        "packets?filter=%ff",
        "packets?since=99999999999999999999999",
        "packets?since=-1",
        "packets?limit=many",
        "packet",
        "packet?seq=x",
        "pcap?since=x",
    ] {
        assert_eq!(get_code(addr, &format!("/api/traffic/{p}")), 400, "{p}");
    }
    assert_eq!(get_code(addr, &format!("/api/traffic/packets?filter={}", "a".repeat(600))), 400);
    assert_eq!(get_code(addr, "/api/traffic/nothing"), 404);
    // not JSON: refused
    let e = crate::http::post(&format!("http://{addr}/api/traffic"))
        .set("Authorization", &auth("pw"))
        .set("Content-Type", "text/plain")
        .send_string(r#"{"action":"start"}"#)
        .unwrap_err();
    assert!(matches!(e, crate::http::Error::Status(415, _)));
    assert!(matches!(*traffic_post(addr, "eval").unwrap_err(), crate::http::Error::Status(400, _)));
    assert!(!sh.traffic.running());
    assert_eq!(get_code(addr, "/api/traffic/status"), 200);
}

#[test]
fn presets_reach_the_capture_and_bad_ones_start_nothing() {
    let source = FakeSource { first: header(), ..Default::default() };
    let presets = source.presets.clone();
    let (addr, sh) = start(host("preset", Box::new(Rec(Default::default())), source), "pw".into(), "127.0.0.1:0").unwrap();
    let post = |body: Value| crate::http::post(&format!("http://{addr}/api/traffic")).set("Authorization", &auth("pw")).send_json(body);
    for bad in [
        json!({"action": "start", "preset": "tcp"}),
        json!({"action": "start", "preset": 1}),
        json!({"action": "start", "preset": null}),
        json!({"action": "start", "presett": "dns"}),
        json!({"action": "start", "value": "80"}),
        json!({"action": "start", "preset": "port", "value": 80}),
        json!({"action": "start", "preset": "port", "value": addr.port().to_string()}),
        json!({"action": "start", "preset": "device", "value": "192.0.2.1 or port 22"}),
    ] {
        let e = post(bad.clone()).unwrap_err();
        assert!(matches!(e, crate::http::Error::Status(400, _)), "{bad}");
    }
    assert!(presets.lock().unwrap().is_empty() && !sh.traffic.running());
    assert!(post(json!({"action": "start", "preset": "port", "value": "53"})).is_ok());
    assert_eq!(*presets.lock().unwrap(), vec![capture::Preset::Port(53)]);
    assert_eq!(get_json(addr, "/api/traffic/status")["preset"], json!({"kind": "port", "value": "53"}));
    assert!(post(json!({"action": "start"})).is_err(), "running with another preset");
}

#[test]
fn a_failed_start_says_why() {
    let mut h = host("traffic-fail", Box::new(Rec(Default::default())), Default::default());
    h.capture = Arc::new(capture::Tcpdump { program: "/nonexistent/tcpdump".into() });
    let (addr, _) = start(h, "pw".into(), "127.0.0.1:0").unwrap();
    let crate::http::Error::Status(400, r) = *traffic_post(addr, "start").unwrap_err() else { panic!("expected 400") };
    let v: Value = r.into_json().unwrap();
    assert!(v["error"].as_str().unwrap().contains("tcpdump"));
    let st = get_json(addr, "/api/traffic/status");
    assert_eq!(st["running"], false);
    assert!(st["error"].as_str().unwrap().contains("tcpdump"));
}

#[test]
fn query_decoding() {
    assert_eq!(percent_decode("dns+or%20port%20443").as_deref(), Some("dns or port 443"));
    assert_eq!(percent_decode("%C3%A9").as_deref(), Some("é"));
    for bad in ["%", "%2", "%zz", "%ff"] {
        assert_eq!(percent_decode(bad), None, "{bad}");
    }
}
