//! The shared folders and disks over HTTP, on a made-up router in a temporary folder.

use super::testing::{post, put, Fake};
use crate::server::testkit::{auth, get, get_code, get_json, raw};
use crate::server::Shared;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

const MOUNTS: &str = "/dev/sda1 /mnt/data ext4 rw 0 0\n";

fn up(tag: &str, fake: &Fake) -> (SocketAddr, Arc<Shared>) {
    let (addr, sh) = fake.serve(tag);
    let _ = std::fs::remove_dir_all(sh.host.root.join("mnt"));
    put(&sh, "etc/rustylab/drives", "# shares\nData=/mnt/data/share\nBad=/etc\nOff=/mnt/usb\n");
    put(&sh, "proc/mounts", MOUNTS);
    put(&sh, "mnt/data/share/a.txt", "0123456789");
    put(&sh, "mnt/data/share/docs/b.txt", "bee");
    put(&sh, "mnt/data/share/.env", "PASSWORD=x");
    put(&sh, "mnt/data/outside/secret.txt", "secret");
    put(&sh, "mnt/usb/c.txt", "c");
    (addr, sh)
}

fn file(sh: &Shared, path: &str) -> std::path::PathBuf {
    sh.host.root.join("mnt/data/share").join(path)
}

fn names(v: &Value) -> Vec<String> {
    let mut n: Vec<String> = v["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap().to_string()).collect();
    n.sort();
    n
}

fn request(addr: SocketAddr, head: &str) -> String {
    raw(addr, &format!("{head}\r\nHost: {addr}\r\nAuthorization: {}\r\n\r\n", auth("pw")))
}

fn upload(addr: SocketAddr, query: &str, body: &[u8], claimed: usize, password: &str) -> String {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let head = format!("POST /api/files/upload?{query} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {}\r\nContent-Type: application/octet-stream\r\nContent-Length: {claimed}\r\n\r\n", auth(password));
    s.write_all(head.as_bytes()).unwrap();
    s.write_all(body).unwrap();
    s.shutdown(std::net::Shutdown::Write).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

#[test]
fn only_what_is_shared_can_be_reached() {
    let (addr, sh) = up("drive-reach", &Fake::default());
    std::os::unix::fs::symlink(sh.host.root.join("mnt/data/outside"), file(&sh, "way-out")).unwrap();
    std::os::unix::fs::symlink(sh.host.root.join("mnt/data/outside/secret.txt"), file(&sh, "link.txt")).unwrap();
    let roots = get_json(addr, "/api/files/roots");
    let list: Vec<&str> = roots["roots"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(list, ["Data", "Off"]);
    assert_eq!(roots["roots"][1]["mounted"], false);
    assert_eq!(roots["roots"][1]["total"], Value::Null);
    let top = get_json(addr, "/api/files/list?root=Data&path=");
    assert_eq!(names(&top), ["a.txt", "docs", "link.txt", "way-out"]);
    for bad in [
        "/api/files/list?root=Data&path=..",
        "/api/files/list?root=Data&path=%2e%2e%2foutside",
        "/api/files/list?root=Data&path=docs/../../outside",
        "/api/files/list?root=Data&path=way-out",
        "/api/files/raw?root=Data&path=way-out/secret.txt",
        "/api/files/raw?root=Data&path=link.txt",
        "/api/files/text?root=Data&path=link.txt",
        "/api/files/raw?root=Data&path=.env",
        "/api/files/raw?root=Bad&path=passwd",
    ] {
        assert!(get_code(addr, bad) >= 400, "{bad}");
    }
    // removing a link leaves what it points to
    let (code, _) = remove(addr, "", &["link.txt", "way-out"]);
    assert_eq!(code, 200);
    assert!(sh.host.root.join("mnt/data/outside/secret.txt").exists());
    assert!(!file(&sh, "way-out").is_symlink());
}

fn remove(addr: SocketAddr, dir: &str, list: &[&str]) -> (u16, Value) {
    let target = crate::route::delete_target("Data", dir, list);
    let (code, token) = post(addr, "/api/confirm", json!({"op": "drive-delete", "target": target}));
    assert_eq!(code, 200);
    std::thread::sleep(Duration::from_millis(450));
    post(addr, "/api/files/delete", json!({"root": "Data", "dir": dir, "names": list, "token": token["token"]}))
}

#[test]
fn downloads_give_ranges() {
    let (addr, _) = up("drive-range", &Fake::default());
    let got = |head: &str| request(addr, head);
    let whole = got("GET /api/files/raw?root=Data&path=a.txt HTTP/1.1");
    assert!(whole.starts_with("HTTP/1.1 200") && whole.ends_with("\r\n\r\n0123456789") && whole.contains("attachment"), "{whole}");
    for (range, head, body) in [("bytes=2-4", "bytes 2-4/10", "234"), ("bytes=7-", "bytes 7-9/10", "789"), ("bytes=-3", "bytes 7-9/10", "789"), ("bytes=8-99", "bytes 8-9/10", "89")] {
        let part = got(&format!("GET /api/files/raw?root=Data&path=a.txt HTTP/1.1\r\nRange: {range}"));
        assert!(part.starts_with("HTTP/1.1 206") && part.contains(head) && part.ends_with(&format!("\r\n\r\n{body}")), "{part}");
    }
    assert!(got("GET /api/files/raw?root=Data&path=a.txt HTTP/1.1\r\nRange: bytes=10-").starts_with("HTTP/1.1 416"));
    let head = got("HEAD /api/files/raw?root=Data&path=a.txt HTTP/1.1");
    assert!(head.contains("Content-Length: 10") && head.ends_with("\r\n\r\n"), "{head}");
}

#[test]
fn uploads_are_whole_or_not_there() {
    let (addr, sh) = up("drive-upload", &Fake::default());
    assert!(upload(addr, "root=Data&path=docs&name=new.bin", &[7; 30000], 30000, "pw").starts_with("HTTP/1.1 200"));
    assert_eq!(std::fs::read(file(&sh, "docs/new.bin")).unwrap(), vec![7; 30000]);
    // nothing is written over
    assert!(upload(addr, "root=Data&path=docs&name=b.txt", b"other", 5, "pw").starts_with("HTTP/1.1 409"));
    assert_eq!(std::fs::read_to_string(file(&sh, "docs/b.txt")).unwrap(), "bee");
    assert!(upload(addr, "root=Data&path=&name=cut.bin", b"abc", 100, "pw").starts_with("HTTP/1.1 400"));
    assert!(upload(addr, "root=Data&path=&name=x.bin", b"abc", 3, "no").starts_with("HTTP/1.1 401"));
    for name in ["..%2fx", "a%2fb", ".env", "x.key"] {
        assert!(upload(addr, &format!("root=Data&path=&name={name}"), b"a", 1, "pw").starts_with("HTTP/1.1 4"), "{name}");
    }
    // the folder whose disk is not there stays untouched
    assert!(upload(addr, "root=Off&path=&name=x.bin", b"a", 1, "pw").starts_with("HTTP/1.1 403"));
    let left = std::fs::read_dir(file(&sh, "")).unwrap().count();
    assert_eq!(left, 3, "no leftovers: a.txt, docs, .env");
}

#[test]
fn long_bodies_wait_for_the_password() {
    let (addr, _) = up("drive-long", &Fake::default());
    // nothing of the announced body is sent: the answer must come without it
    let got = raw(addr, &format!("POST /api/files/delete HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: 100000\r\n\r\n"));
    assert!(got.starts_with("HTTP/1.1 401"), "{got}");
    let other = request(addr, "POST /api/action HTTP/1.1\r\nContent-Type: application/json\r\nContent-Length: 100000");
    assert!(other.starts_with("HTTP/1.1 400"), "{other}");
    let chunked = request(addr, "POST /api/files/mkdir HTTP/1.1\r\nTransfer-Encoding: chunked");
    assert!(chunked.starts_with("HTTP/1.1 400"), "{chunked}");
}

#[test]
fn folders_are_made_renamed_moved_and_removed() {
    let (addr, sh) = up("drive-ops", &Fake::default());
    let ok = |path: &str, body: Value| assert_eq!(post(addr, path, body).0, 200, "{path}");
    let no = |path: &str, body: Value| assert_eq!(post(addr, path, body).0, 400, "{path}");
    ok("/api/files/mkdir", json!({"root": "Data", "dir": "", "name": "new"}));
    no("/api/files/mkdir", json!({"root": "Data", "dir": "", "name": "new"}));
    no("/api/files/mkdir", json!({"root": "Data", "dir": "", "name": ".."}));
    // two names swapped, then a name that is taken
    put(&sh, "mnt/data/share/one", "1");
    put(&sh, "mnt/data/share/two", "2");
    ok("/api/files/rename", json!({"root": "Data", "dir": "", "items": [{"from": "one", "to": "two"}, {"from": "two", "to": "one"}]}));
    assert_eq!(std::fs::read_to_string(file(&sh, "one")).unwrap(), "2");
    no("/api/files/rename", json!({"root": "Data", "dir": "", "items": [{"from": "one", "to": "a.txt"}]}));
    no("/api/files/move", json!({"root": "Data", "dir": "", "to": "new", "names": ["new"]}));
    put(&sh, "mnt/data/share/new/one", "there");
    no("/api/files/move", json!({"root": "Data", "dir": "", "to": "new", "names": ["one"]}));
    ok("/api/files/move", json!({"root": "Data", "dir": "", "to": "new", "names": ["two", "docs"]}));
    assert!(file(&sh, "new/docs/b.txt").exists() && !file(&sh, "docs").exists());
    // only what was confirmed, and only once
    no("/api/files/delete", json!({"root": "Data", "dir": "", "names": ["new"]}));
    let target = crate::route::delete_target("Data", "", &["a.txt"]);
    let token = post(addr, "/api/confirm", json!({"op": "drive-delete", "target": target})).1["token"].clone();
    std::thread::sleep(Duration::from_millis(450));
    assert_eq!(post(addr, "/api/files/delete", json!({"root": "Data", "dir": "", "names": ["new"], "token": token})).0, 400);
    assert_eq!(remove(addr, "", &["new"]).0, 200);
    assert!(!file(&sh, "new").exists() && file(&sh, "a.txt").exists());
}

#[test]
fn a_sleeping_disk_is_not_asked_for_smart() {
    let fake = Fake::default()
        .on("hdparm -C /dev/sda", "/dev/sda:\n drive state is:  standby\n")
        .on("smartctl -A /dev/nvme0n1", "SMART/Health Information (NVMe Log 0x02)\nTemperature: 41 Celsius\n")
        .on("uci -X show samba4", "samba4.cfg1=samba\nsamba4.share1=sambashare\nsamba4.share1.name='media'\nsamba4.share1.path='/mnt/data/share'\nsamba4.share1.guest_ok='yes'\n")
        .on("uci -X show hd-idle", "hd-idle.cfg1=hd-idle\nhd-idle.cfg1.enabled='1'\nhd-idle.cfg1.idle_time_interval='10'\n");
    let (addr, sh) = up("drive-disks", &fake);
    for (disk, rotational) in [("sda", "1"), ("nvme0n1", "0"), ("loop0", "0")] {
        put(&sh, &format!("sys/block/{disk}/size"), "2000\n");
        put(&sh, &format!("sys/block/{disk}/queue/rotational"), rotational);
    }
    put(&sh, "proc/net/nf_conntrack", "ipv4 2 tcp 6 100 ESTABLISHED src=192.168.1.20 dst=192.168.1.1 sport=5000 dport=445 src=192.168.1.1 dst=192.168.1.20 sport=445 dport=5000\n");
    let list = get_json(addr, "/api/disks");
    assert_eq!(list["disks"].as_array().unwrap().len(), 2);
    assert_eq!(list["disks"][1]["state"], "standby");
    assert_eq!(list["disks"][1]["mounts"][0]["point"], "/mnt/data");
    let sleeping = get_json(addr, "/api/disks/smart?disk=sda");
    assert_eq!((sleeping["state"].as_str(), fake.ran("smartctl -n")), (Some("standby"), 0));
    assert_eq!(get_json(addr, "/api/disks/smart?disk=nvme0n1")["attrs"][0]["raw"], "41 Celsius");
    assert!(get(addr, "/api/disks/smart?disk=../x").is_err());
    let samba = get_json(addr, "/api/samba");
    assert_eq!((samba["shares"][0]["name"].as_str(), samba["sessions"][0]["ip"].as_str()), (Some("media"), Some("192.168.1.20")));
    assert_eq!(get_json(addr, "/api/disks/sleep")["idleMinutes"], 10);
    // a hard disk is scanned only after a yes
    let scan = json!({"root": "Data", "path": ""});
    assert_eq!(post(addr, "/api/disks/usage", scan).0, 400);
    let token = post(addr, "/api/confirm", json!({"op": "storage.scan", "target": "Data:"})).1["token"].clone();
    std::thread::sleep(Duration::from_millis(450));
    assert_eq!(post(addr, "/api/disks/usage", json!({"root": "Data", "path": "", "token": token})).0, 200);
    let done = (0..500)
        .find_map(|_| {
            std::thread::sleep(Duration::from_millis(10));
            Some(get_json(addr, "/api/disks/usage?root=Data&path=")).filter(|v| v["result"].is_object())
        })
        .unwrap();
    assert_eq!(done["result"]["total"], 13);
    assert_eq!(done["result"]["entries"][0]["name"], "a.txt");
    // a share outside the shared folders is refused before anything is written
    let token = post(addr, "/api/confirm", json!({"op": "samba.write", "target": "create:x"})).1["token"].clone();
    std::thread::sleep(Duration::from_millis(450));
    let (code, said) = post(addr, "/api/samba", json!({"action": "create", "name": "x", "path": "/etc", "guest": true, "token": token}));
    assert!(code == 400 && said["error"].as_str().unwrap().contains("shared folders"), "{said}");
}

#[test]
fn a_wake_is_told_once() {
    let mut w = super::disks::Wake::default();
    assert!(w.sample([1, 512, 0, 0], 100, "standby").is_none());
    assert!(w.sample([1, 512, 0, 0], 105, "standby").is_none());
    let event = w.sample([3, 2048, 1, 512], 110, "active").unwrap();
    assert_eq!((event["reads"].as_u64(), event["writeBytes"].as_u64(), event["guessed"].as_bool()), (Some(2), Some(512), Some(false)));
    assert!(w.sample([4, 2560, 1, 512], 115, "active").is_none());
}
