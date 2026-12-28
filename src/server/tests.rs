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
    assert_eq!((parse_uptime("3650.50 1"), parse_uptime("")), (Some(3650), None));
    assert_eq!((parse_loadavg("0.42 0.3"), parse_loadavg("x")), (Some(0.42), None));
    assert_eq!(parse_meminfo("MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 400 kB\n"), (Some(1024000), Some(409600)));
    assert_eq!(parse_meminfo("MemTotal: 10 kB\nMemFree: 5 kB\n"), (Some(10240), Some(5120)));
    assert_eq!(parse_meminfo("MemTotal: 10 kB\n"), (Some(10240), None));
    assert_eq!(parse_release("DISTRIB_ID='X'\nDISTRIB_DESCRIPTION='OpenWrt 23.05.5'\n").as_deref(), Some("OpenWrt 23.05.5"));
    assert_eq!(parse_release("DISTRIB_DESCRIPTION=''\n"), None);
    let neigh = "192.168.1.11 dev br-lan lladdr 02:4c:ab:00:00:0b REACHABLE\nfe80::1 dev br-lan  router lladdr 02:4C:AB:00:00:0B STALE\n192.168.1.12 dev br-lan FAILED\n-x dev a lladdr 02:4c:ab:00:00:0b\n";
    assert_eq!(parse_neigh(neigh, "02:4c:ab:00:00:0B"), ["192.168.1.11", "fe80::1"].map(|a| a.parse::<IpAddr>().unwrap()));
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
    assert_eq!((&v["release"], &v["agent_version"]), (&json!("OpenWrt 23.05.5 r24106"), &json!(env!("CARGO_PKG_VERSION"))));
    drop(sh);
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
    sh.sample();
    let (u, d) = sh.status.lock().unwrap().hist.iter().flatten().copied().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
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
    sh.status.lock().unwrap().leases = Some(openwrt::parse_leases("1 02:4c:ab:00:00:0a 10.0.0.10 studio-mac *\n1 02:4c:ab:00:00:0b 192.0.2.53 * *\n"));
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

#[test]
fn what_cannot_be_read_is_unknown_and_not_zero() {
    let h = host("unknown", Box::new(Odd(Rec(Default::default()), |_: &str| Some(Err("no".to_string())))), Default::default());
    std::fs::remove_dir_all(&h.root).unwrap();
    let (addr, _) = start(h, "pw".into(), "127.0.0.1:0").unwrap();
    let v = get_json(addr, "/api/status");
    for k in ["uptime_s", "load1", "mem_total", "mem_free", "temp_c", "wan_ip", "leases", "containers", "release"] {
        assert!(v.get(k).is_some_and(Value::is_null), "{k}: {v}");
    }
    assert_eq!(v["rate"], json!({"up": null, "down": null}));
}

#[test]
fn speed_history_has_gaps_instead_of_false_values() {
    let h = host("gaps", Box::new(Rec(Default::default())), Default::default());
    let dev = h.root.join("proc/net/dev");
    let sh = Shared::new(h, String::new(), 0);
    let write = |rx: u64, tx: u64| std::fs::write(&dev, format!("  eth0: {rx} 1 0 0 0 0 0 0 {tx} 1 0 0 0 0 0 0\n")).unwrap();
    let history = || sh.status_json()["history"].as_array().unwrap().iter().map(Value::is_null).collect::<Vec<_>>();
    write(1000, 1000);
    sh.sample();
    assert_eq!(history(), Vec::<bool>::new(), "one reading is no speed");
    write(2000, 2000);
    sh.sample();
    assert!(sh.status_json()["rate"]["up"].as_f64().unwrap() > 0.0);
    std::fs::write(&dev, "    lo: 1 1 0 0 0 0 0 0 1 1 0 0 0 0 0 0\n").unwrap();
    sh.sample();
    assert_eq!(sh.status_json()["rate"], json!({"up": null, "down": null}), "the last speed must not stay");
    write(9000, 9000);
    sh.sample(); // back again: nothing to compare with yet
    write(9000, 9000);
    sh.sample();
    assert_eq!(sh.status_json()["rate"], json!({"up": 0.0, "down": 0.0}), "a quiet second is a real zero");
    write(10, 10);
    sh.sample(); // the counter began anew
    assert_eq!(history(), [false, true, true, false, true]);
    // reading the rest adds nothing to the chart
    sh.refresh(true);
    sh.refresh(false);
    assert_eq!(history().len(), 5);
}

#[test]
fn an_unreadable_firewall_does_not_make_devices_look_free() {
    let broken = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let b = broken.clone();
    let (addr, sh, _) = up_odd("fw-unknown", move |c| (c == "uci show firewall" && b.load(std::sync::atomic::Ordering::Relaxed)).then(|| Err("busy".into())));
    assert_eq!(get_json(addr, "/api/status")["leases"][0]["paused"], true);
    broken.store(true, std::sync::atomic::Ordering::Relaxed);
    sh.refresh(true);
    let v = get_json(addr, "/api/status");
    assert_eq!((&v["leases"][0]["hostname"], &v["leases"][0]["paused"]), (&json!("studio-mac"), &Value::Null));
}

#[test]
fn a_slow_command_blocks_no_request_and_cannot_bring_back_old_news() {
    let (enter, entered) = std::sync::mpsc::channel::<()>();
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let (enter, gate) = (M::new(enter), M::new(gate));
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let a = armed.clone();
    let (addr, sh, _) = up_odd("slow", move |c| {
        if c == "uci show firewall" && a.swap(false, std::sync::atomic::Ordering::SeqCst) {
            enter.lock().unwrap().send(()).unwrap();
            let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(20));
            return Some(Ok("firewall.cfg1=defaults\n".into())); // read before the change
        }
        None
    });
    armed.store(true, std::sync::atomic::Ordering::SeqCst);
    let shared = sh.clone();
    let slow = std::thread::spawn(move || shared.refresh(true));
    entered.recv_timeout(Duration::from_secs(20)).unwrap();
    let began = Instant::now();
    get_json(addr, "/api/status");
    sh.refresh(true); // a later reading finishes first
    assert!(began.elapsed() < Duration::from_secs(5), "blocked by the slow command");
    release.send(()).unwrap();
    slow.join().unwrap();
    assert_eq!(get_json(addr, "/api/status")["leases"][0]["paused"], true);
}

#[test]
fn an_unreadable_connection_table_is_not_an_empty_one() {
    let (addr, sh, _) = up_traffic("no-table", 0);
    let v = get_json(addr, "/api/traffic/flows");
    assert!(v["error"].as_str().unwrap().contains("nf_conntrack"), "{v}");
    assert_eq!((&v["source"], &v["flows"]), (&json!("conntrack"), &json!([])));
    std::fs::write(sh.host.root.join("proc/net/nf_conntrack"), "").unwrap();
    assert_eq!(get_json(addr, "/api/traffic/flows")["error"], Value::Null);
}

fn pause(addr: SocketAddr, mac: &str, pause: bool) -> (u16, Value) {
    match crate::http::post(&format!("http://{addr}/api/pause")).set("Authorization", &auth("pw")).send_json(json!({"mac": mac, "pause": pause})) {
        Ok(r) => (r.status(), r.into_json().unwrap()),
        Err(crate::http::Error::Status(c, r)) => (c, r.into_json().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

/// The commands that belong to a change, without the regular questions.
fn changes(log: &M<Vec<String>>) -> Vec<String> {
    log.lock().unwrap().iter().filter(|l| ["uci delete", "uci commit", "uci revert", "conntrack", "/etc"].iter().any(|p| l.starts_with(p))).cloned().collect()
}

#[test]
fn pausing_ends_the_open_connections_of_that_device_only() {
    let (addr, _, log) = up_odd("cut", |c| c.starts_with("conntrack -D -f ipv6").then(|| Err("conntrack v1.4.8: 0 flow entries have been deleted.".into())));
    assert_eq!(pause(addr, "02:4C:AB:00:00:0B", true), (200, json!({"ok": true})));
    assert_eq!(changes(&log), [
        "uci commit firewall",
        "/etc/init.d/firewall reload",
        "conntrack -D -f ipv4 -s 192.168.1.11",
        "conntrack -D -f ipv6 -s 2001:db8:1:10::b",
    ]);
    // letting a device back in cuts nothing
    log.lock().unwrap().clear();
    assert_eq!(pause(addr, "02:4c:ab:00:00:0a", false), (200, json!({"ok": true})));
    assert_eq!(changes(&log), ["uci delete firewall.rustylab_pause_024CAB00000A", "uci commit firewall", "/etc/init.d/firewall reload"]);
}

#[test]
fn pausing_says_when_open_connections_go_on() {
    let (addr, _, _) = up_odd("no-conntrack", |c| c.starts_with("conntrack").then(|| Err("conntrack: No such file or directory".into())));
    // the address comes from the lease here
    let (code, v) = pause(addr, "02:4c:ab:00:00:0a", true);
    assert_eq!((code, &v["ok"]), (200, &json!(true)));
    assert!(v["note"].as_str().unwrap().contains("conntrack"), "{v}");
    let (_, v) = pause(addr, "02:4c:ab:00:00:0c", true);
    assert!(v["note"].as_str().unwrap().contains("not known"), "{v}");
}

#[test]
fn a_failed_change_is_undone_and_reported() {
    for (tag, bad, want) in [
        ("undo-set", "uci set firewall.rustylab_pause_024CAB00000A.src_mac=02:4C:AB:00:00:0A", vec!["uci delete firewall.rustylab_pause_024CAB00000A", "uci revert firewall"]),
        ("undo-delete", "uci delete firewall.rustylab_pause_024CAB00000A", vec!["uci delete firewall.rustylab_pause_024CAB00000A", "uci revert firewall"]),
        ("undo-commit", "uci commit firewall", vec!["uci delete firewall.rustylab_pause_024CAB00000A", "uci commit firewall", "uci revert firewall"]),
    ] {
        let (addr, _, log) = up_odd(tag, move |c| (c == bad).then(|| Err("disk full".into())));
        assert_eq!(pause(addr, "02:4c:ab:00:00:0a", true), (400, json!({"ok": false, "error": "disk full"})), "{tag}");
        assert_eq!(changes(&log), want, "{tag}");
    }
    // letting a device back in: a rule that stays must not look like success
    let (addr, _, _) = up_odd("undo-resume", |c| c.starts_with("uci delete").then(|| Err("read-only".into())));
    assert_eq!(pause(addr, "02:4c:ab:00:00:0a", false).0, 400);
    let (addr, _, _) = up_odd("undo-reload", |c| c.starts_with("/etc/init.d/firewall").then(|| Err("exit 1".into())));
    assert!(pause(addr, "02:4c:ab:00:00:0a", true).1["error"].as_str().unwrap().contains("saved, but"));
}

#[test]
fn without_a_password_only_loopback_names_are_answered() {
    let (addr, _, log) = up("rebind", "");
    let ask = |host: &str| raw(addr, &format!("GET /api/status HTTP/1.1\r\n{host}\r\n"));
    for ok in ["Host: 127.0.0.1\r\n", "Host: LOCALHOST:4180\r\n", "host: [::1]:9\r\n"] {
        assert!(ask(ok).starts_with("HTTP/1.1 200"), "{ok}");
    }
    for bad in ["", "Host: evil.example\r\n", "Host: 127.0.0.1.evil.example\r\n", "Host: localhost.evil.example:4180\r\n", "Host: localhost:x\r\n", "Host: 192.168.1.1\r\n"] {
        assert!(ask(bad).starts_with("HTTP/1.1 403"), "{bad:?}");
    }
    assert!(ask("Host: localhost\r\nHost: evil.example\r\n").starts_with("HTTP/1.1 400"));
    assert!(!log.lock().unwrap().iter().any(|l| l.starts_with("reboot")));
    // with a password the name does not matter
    let (addr, _, _) = up("rebind-pw", "pw");
    let r = raw(addr, &format!("GET /api/status HTTP/1.1\r\nHost: router.lan\r\nAuthorization: {}\r\n\r\n", auth("pw")));
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
}

#[test]
fn a_post_from_another_page_is_refused() {
    for pw in ["", "pw"] {
        let (addr, _, log) = up(&format!("origin{pw}"), pw);
        let post = |origin: &str| {
            let body = r#"{"name":"dns"}"#;
            raw(addr, &format!("POST /api/action HTTP/1.1\r\nHost: localhost:4180\r\nAuthorization: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{origin}\r\n{body}", auth("pw"), body.len()))
        };
        for bad in ["Origin: http://evil.example\r\n", "Origin: null\r\n", "Origin: http://localhost:3000\r\n", "Origin: http://localhost\r\n", "Origin: http://\r\n", "Origin: \r\n"] {
            assert!(post(bad).starts_with("HTTP/1.1 403"), "{bad}");
        }
        assert!(!log.lock().unwrap().iter().any(|l| l.contains("dnsmasq")));
        for ok in ["", "Origin: http://localhost:4180\r\n", "Origin: https://LOCALHOST:4180\r\n"] {
            assert!(post(ok).starts_with("HTTP/1.1 200"), "{ok}");
        }
    }
}

#[test]
fn guessing_gets_slower_for_that_address_only() {
    let ip = |s: &str| s.parse::<IpAddr>().unwrap();
    let (a, b) = (ip("192.0.2.1"), ip("192.0.2.2"));
    let mut g = Guard::default();
    let t = Instant::now();
    let after = |s: u64| t + Duration::from_secs(s);
    let mut n = 0;
    let mut guess = |g: &mut Guard, from, now| { n += 1; g.check(from, Some(&auth(&format!("wrong{n}"))), "pw", now) };
    assert_eq!(guess(&mut g, a, t), (Verdict::Wrong, false));
    assert_eq!(guess(&mut g, a, t), (Verdict::Wrong, false));
    assert_eq!(guess(&mut g, a, t), (Verdict::Wrong, true), "the one line in the log");
    // from now on even the right one has to wait, or guessing would lose nothing
    assert_eq!(g.check(a, Some(&auth("pw")), "pw", t), (Verdict::Wait(2), false));
    assert_eq!(g.check(b, Some(&auth("pw")), "pw", t), (Verdict::Right, false));
    assert_eq!(g.check(ip("::ffff:192.0.2.1"), Some(&auth("pw")), "pw", t).0, Verdict::Wait(2));
    assert_eq!(g.check(a, Some(&auth("pw")), "pw", after(1)), (Verdict::Right, false));
    assert_eq!(guess(&mut g, a, after(1)), (Verdict::Wrong, false));
    assert_eq!(guess(&mut g, a, after(1)), (Verdict::Wait(3), false), "it grows");
    let mut now = after(1);
    for _ in 0..40 {
        now += MAX_WAIT;
        assert_eq!(guess(&mut g, a, now).0, Verdict::Wrong, "never locked out for longer than the limit");
    }
    assert_eq!(guess(&mut g, a, now + FORGIVE), (Verdict::Wrong, false));
    assert_eq!(guess(&mut g, a, now + FORGIVE), (Verdict::Wrong, false), "forgiven after a while");
}

#[test]
fn an_old_password_asked_again_and_again_is_one_guess_and_the_table_stays_small() {
    let mut g = Guard::default();
    let t = Instant::now();
    let a: IpAddr = "192.0.2.1".parse().unwrap();
    for _ in 0..100 {
        assert_eq!(g.check(a, Some(&auth("old")), "pw", t).0, Verdict::Wrong);
        assert_eq!(g.check(a, None, "pw", t).0, Verdict::Wrong);
    }
    assert_eq!(g.check(a, Some(&auth("pw")), "pw", t).0, Verdict::Right);
    for i in 0..5 {
        g.check(a, Some(&auth(&format!("x{i}"))), "pw", t);
    }
    // many others cannot push out the one that is being slowed down
    for i in 0..1000u32 {
        g.check(IpAddr::from((0xc633_6400 + i).to_be_bytes()), Some(&auth("x")), "pw", t);
    }
    assert!(g.len() <= MAX_GUESSERS);
    assert!(matches!(g.check(a, Some(&auth("pw")), "pw", t).0, Verdict::Wait(_)));
}

#[test]
fn guessing_over_the_network_is_answered_at_once() {
    let (addr, _, _) = up("guess", "pw");
    let ask = |pw: &str| raw(addr, &format!("GET /api/status HTTP/1.1\r\nHost: x\r\nAuthorization: {}\r\n\r\n", auth(pw)));
    let began = Instant::now();
    for i in 0..3 {
        assert!(ask(&format!("no{i}")).starts_with("HTTP/1.1 401"));
    }
    let r = ask("no3");
    assert!(r.starts_with("HTTP/1.1 429") && r.contains("Retry-After: "), "{r}");
    assert!(began.elapsed() < Duration::from_secs(1), "nobody sleeps");
}

#[test]
fn places_are_limited_and_given_back() {
    let ip = |n: u8| IpAddr::from([192, 0, 2, n]);
    let s = Slots::default();
    let mut held: Vec<_> = (0..MAX_OPEN_EACH).map(|_| s.take(ip(1)).unwrap()).collect();
    assert!(s.take(ip(1)).is_none(), "one device cannot take them all");
    held.extend((0..MAX_OPEN - MAX_OPEN_EACH).map(|_| s.take(ip(2)).unwrap()));
    assert!(s.take(ip(3)).is_none());
    held.pop();
    assert!(s.take(ip(3)).is_some());
    drop(held);
    assert!((0..MAX_OPEN).map(|_| s.take(IpAddr::from([127, 0, 0, 1]))).collect::<Vec<_>>().iter().all(Option::is_some));
}

#[test]
fn too_many_connections_are_turned_away_and_the_agent_lives_on() {
    let (addr, _, _) = up("crowd", "pw");
    let idle: Vec<_> = (0..MAX_OPEN).map(|_| TcpStream::connect(addr).unwrap()).collect();
    let full = || TcpStream::connect(addr).map(|mut s| { let mut t = String::new(); let _ = s.read_to_string(&mut t); t }).unwrap();
    assert!(full().starts_with("HTTP/1.1 503"));
    drop(idle);
    assert!(wait_for(|| get(addr, "/api/status").is_ok()));
}

#[test]
fn a_request_that_trickles_in_is_given_up() {
    use std::io::Write;
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(l.local_addr().unwrap()).unwrap();
    let (served, _) = l.accept().unwrap();
    // a byte now and then: each single read is quick
    let slow = std::thread::spawn(move || {
        let _ = client.write_all(b"GET / HTTP/1.1\r\nX: ");
        while client.write_all(b"a").is_ok() {
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let began = Instant::now();
    assert!(read_request(&served, Duration::from_millis(300)).is_none());
    assert!((Duration::from_millis(250)..Duration::from_secs(5)).contains(&began.elapsed()), "{:?}", began.elapsed());
    drop(served);
    slow.join().unwrap();
}

#[test]
fn a_request_that_is_cut_off_is_not_answered_as_a_whole_one() {
    use std::io::Write;
    let (addr, _, _) = up("cut-off", "");
    for part in ["GET /api/status HTTP/1.1\r\nHost: localhost", "GET /api/status HTTP/1.1\r\nHost: localhost\r\n"] {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(part.as_bytes()).unwrap();
        s.shutdown(std::net::Shutdown::Write).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 400"), "{out}");
    }
}

#[test]
fn the_browser_gets_what_the_agent_measures() {
    let (addr, sh, log) = up_odd("metrics", |c| match c {
        "ubus call system info" => Some(Ok(r#"{"root": {"total": 1000, "free": 600}}"#.into())),
        "ping -q -c 3 1.1.1.1" => Some(Ok("round-trip min/avg/max = 8.0/9.5/11.0 ms\n".into())),
        "ping -q -c 3 8.8.8.8" => Some(Err("ping exited with exit status: 1".into())),
        _ => None,
    });
    let write = |path: &str, text: &str| {
        let file = sh.host.root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    write("proc/sys/net/netfilter/nf_conntrack_count", "42\n");
    write("proc/sys/net/netfilter/nf_conntrack_max", "16384\n");
    // the pings are asked beside everything else
    let until = Instant::now() + Duration::from_secs(20);
    while sh.status.lock().unwrap().pings.is_empty() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
    sh.refresh(false);
    let read = || crate::webapp::api::snapshot(&get_json(addr, "/api/snapshot")).unwrap().metrics;
    let m = read();
    assert_eq!((m.cpu, m.connections, m.disk), (None, Some((42, 16384)), Some((1_024_000, 614_400))), "no /proc/stat here");
    let ms: Vec<_> = m.pings.iter().map(|p| (p.host.as_str(), p.ms)).collect();
    assert_eq!(ms, [("1.1.1.1", Some(9.5)), ("8.8.8.8", None), ("9.9.9.9", None)]);
    assert!(log.lock().unwrap().iter().all(|l| !l.starts_with("ping") || super::metrics::PING_HOSTS.iter().any(|h| l == &format!("ping -q -c 3 {h}"))));

    assert_eq!(get_code(addr, "/api/history"), 200);
    let h = crate::webapp::api::history(&get_json(addr, "/api/history")).unwrap();
    let wan = get_json(addr, "/api/history/wan?secs=600");
    assert_eq!(wan["step"], 1);
    assert!(wan["points"].is_array());
    assert_eq!(h.step_s, 300);
    assert!(matches!(crate::http::get(&format!("http://{addr}/api/history")).call().unwrap_err(), crate::http::Error::Status(401, _)));
}

/// Without the threads of `start`, whose own readings would come in between.
#[test]
fn the_processor_needs_two_readings() {
    let sh = Shared::new(host("cpu", Box::new(Rec(Default::default())), Default::default()), "pw".into(), 0);
    let stat = |text: &str| {
        std::fs::write(sh.host.root.join("proc/stat"), text).unwrap();
        sh.sample();
        sh.status.lock().unwrap().cpu
    };
    assert_eq!(stat("cpu  100 0 100 700 100 0 0 0 0 0\ncpu0 1 2 3 4\n"), None);
    // a quarter busy between the two
    let cpu = stat("cpu  120 0 105 760 115 0 0 0 0 0\n").unwrap();
    assert!((cpu - 25.0).abs() < 0.01, "{cpu}");
}

#[test]
fn the_processor_is_read_from_the_first_line() {
    use super::metrics::{cpu_percent, parse_cpu};
    assert_eq!(parse_cpu("cpu  1 2 3 4 5 6 7 8 9 10\ncpu0 9 9 9 9\n"), Some((27, 36)));
    assert_eq!((parse_cpu("cpu0 1 2 3 4"), parse_cpu("cpu  1 x 3 4"), parse_cpu("cpu  1 2")), (None, None, None));
    assert_eq!((cpu_percent((1, 10), (1, 10)), cpu_percent((5, 10), (1, 20))), (None, None));
}
