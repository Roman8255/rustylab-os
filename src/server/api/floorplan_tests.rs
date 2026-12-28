use super::super::testing::{post, put, Fake};
use super::*;
use crate::server::testkit::get_json;
use std::net::SocketAddr;

/// An L-shaped hall beside one room.
const PLAN: &str = r#"{"version":1,"widthMm":8000,"heightMm":6000,"outline":[[0,0],[8000,0],[8000,6000],[0,6000]],
"rooms":[{"id":"hall","name":"Hall","poly":[[0,0],[8000,0],[8000,2000],[2000,2000],[2000,6000],[0,6000]],"labelPos":[1000,1000],"probePos":[1000,4000]}],
"walls":[{"x1":2000,"y1":2000,"x2":8000,"y2":2000,"kind":"partition"}],"defaultApPins":{"router":{"x":1000,"y":1000}}}"#;

const LIST: &str = r#"ubus call iwinfo assoclist {"device":"phy0-ap0"}"#;
const INFO: &str = r#"ubus call iwinfo info {"device":"phy0-ap0"}"#;

fn router() -> Fake {
    Fake::default()
        .on("ubus call network.wireless status", r#"{"radio0":{"interfaces":[{"ifname":"phy0-ap0","config":{"mode":"ap","key":"secret"}}]}}"#)
        .on(LIST, include_str!("fixtures/iwinfo-assoclist.json"))
        .on(INFO, include_str!("fixtures/iwinfo-info.json"))
}

fn send(addr: SocketAddr, body: Value) -> (u16, String) {
    let (code, v) = post(addr, PATH, body);
    (code, v["error"].as_str().unwrap_or("").to_string())
}

fn upload(addr: SocketAddr, text: &str) {
    let (a, b) = text.split_at(200);
    assert_eq!(send(addr, json!({"action": "layout-part", "id": "u", "index": 0, "count": 2, "text": a})).0, 200);
    assert_eq!(send(addr, json!({"action": "layout-part", "id": "u", "index": 1, "count": 2, "text": b})).0, 200);
}

#[test]
fn a_layout_arrives_in_parts_and_only_whole_and_valid() {
    let (addr, sh) = router().serve("floor-upload");
    assert_eq!(get_json(addr, PATH)["layout"], Value::Null);
    // out of order, too large, not a floor plan
    assert_eq!(send(addr, json!({"action": "layout-part", "id": "u", "index": 1, "count": 2, "text": "x"})), (400, BAD_UPLOAD.into()));
    assert_eq!(send(addr, json!({"action": "layout-part", "id": "u", "index": 0, "count": 65, "text": "x"})), (400, BAD_UPLOAD.into()));
    let big = "x".repeat(6000);
    for i in 0..11 {
        assert_eq!(send(addr, json!({"action": "layout-part", "id": "big", "index": i, "count": 20, "text": big})).0, if i < 10 { 200 } else { 400 });
    }
    assert_eq!(send(addr, json!({"action": "layout-part", "id": "v", "index": 0, "count": 1, "text": "{\"version\":1}"})), (400, BAD_LAYOUT.into()));
    upload(addr, PLAN);
    assert_eq!(get_json(addr, PATH)["layout"]["widthMm"], 8000);
    assert!(sh.host.root.join(LAYOUT).is_file());
    assert_eq!(send(addr, json!({"action": "pins", "pins": {"router": {"x": 1500.4, "y": 900}}})).0, 200);
    assert_eq!(get_json(addr, PATH)["pins"]["router"], json!({"x": 1500.0, "y": 900.0}));
    assert_eq!(send(addr, json!({"action": "pins", "pins": {"router": {"x": "a"}}})).0, 400);
    assert_eq!(send(addr, json!({"action": "layout-remove"})).0, 200);
    assert_eq!(get_json(addr, PATH)["layout"], Value::Null);
}

#[test]
fn a_measurement_takes_the_middle_of_three_readings() {
    let (addr, _) = router().serve("floor-capture");
    upload(addr, PLAN);
    // the test asks from 127.0.0.1, which no lease names
    assert_eq!(send(addr, json!({"action": "capture", "x": 100, "y": 100})), (400, SELECT.into()));
    assert_eq!(send(addr, json!({"action": "capture", "x": 100, "y": 100, "mac": "02:4c:ab:00:00:99"})), (400, SELECT.into()));
    assert_eq!(send(addr, json!({"action": "capture", "x": 100, "y": 100, "mac": "02:4c:ab:00:00:0a"})), (200, String::new()));
    assert_eq!(send(addr, json!({"action": "capture", "x": 100, "y": 100, "mac": "02:4c:ab:00:00:0a"})), (400, TOO_OFTEN.into()));
    let v = get_json(addr, PATH);
    let s = &v["surveys"][0];
    assert_eq!((s["rssiDbm"].clone(), s["noiseDbm"].clone(), s["snrDb"].clone(), s["txPowerDbm"].clone()), (json!(-48), json!(-95), json!(47), json!(20)));
    assert_eq!((s["band"].clone(), s["clientName"].clone(), s["apXMm"].clone()), (json!("2.4g"), json!("studio-mac"), json!(1000.0)));
    assert!(!v.to_string().contains("secret"));
    assert_eq!(v["clients"][1]["signal"], -70);
    assert_eq!(send(addr, json!({"action": "mark-moved"})).0, 200);
    assert_eq!(get_json(addr, PATH)["surveys"][0]["stale"], true);
    assert_eq!(send(addr, json!({"action": "delete", "id": s["id"]})).0, 200);
    assert_eq!(get_json(addr, PATH)["surveys"], json!([]));
}

#[test]
fn a_device_that_roams_away_is_not_recorded() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let asked = AtomicUsize::new(0);
    let (addr, sh, _) = crate::server::testkit::up_odd("floor-roam", move |cmd| {
        Some(Ok(match cmd {
            "ubus call network.wireless status" => r#"{"radio0":{"interfaces":[{"ifname":"phy0-ap0"}]}}"#.into(),
            LIST if asked.fetch_add(1, Ordering::SeqCst) == 0 => include_str!("fixtures/iwinfo-assoclist.json").into(),
            LIST => r#"{"results":[]}"#.into(),
            _ => return None,
        }))
    });
    put(&sh, LAYOUT, PLAN);
    assert_eq!(send(addr, json!({"action": "capture", "x": 1, "y": 1, "mac": "02:4C:AB:00:00:0A"})), (400, AWAY.into()));
    assert!(surveys(&sh.host).is_empty());
}

#[test]
fn presence_comes_from_home_assistant_and_keeps_the_token() {
    let (addr, sh) = router().serve("floor-presence");
    assert_eq!(get_json(addr, "/api/floorplan/presence")["available"], false);
    // a stand-in for Home Assistant
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for mut s in server.incoming().flatten() {
            let mut buf = [0; 2048];
            let n = s.read(&mut buf).unwrap_or(0);
            let ok = String::from_utf8_lossy(&buf[..n]).contains("Bearer tok3n");
            let body = if ok { r#"{"state":"on","last_changed":"2026-01-02T06:00:00.1+00:00","attributes":{"friendly_name":"Hall sensor"}}"# } else { "{}" };
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    put(&sh, "etc/rustylab/presence.json", &json!({"url": url, "token": "tok3n", "rooms": {"hall": "binary_sensor.hall"}}).to_string());
    sh.api.changed();
    let v = get_json(addr, "/api/floorplan/presence");
    assert_eq!(v["sensors"][0], json!({"roomId": "hall", "name": "Hall sensor", "occupied": true, "changedAt": 1_767_333_600u64}));
    assert!(!v.to_string().contains("tok3n"));
}
