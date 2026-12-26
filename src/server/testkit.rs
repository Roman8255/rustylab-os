//! A made-up machine for the tests: files, a recorder instead of real programs, requests.

use super::*;
use crate::traffic::capture::fake::FakeSource;
use std::path::PathBuf;
use std::sync::Mutex as M;

pub struct Rec(pub Arc<M<Vec<String>>>);
impl Runner for Rec {
    fn run(&self, cmd: &str, args: &[&str]) -> Result<String, String> {
        self.0.lock().unwrap().push(format!("{cmd} {}", args.join(" ")));
        match (cmd, args.first().copied()) {
            ("docker", Some("ps")) => Ok("web|nginx|running|0.0.0.0:8080->80/tcp|Up 2 hours\n".into()),
            ("uci", Some("show")) => Ok("firewall.cfg1=defaults\nfirewall.cfg1.flow_offloading='1'\nfirewall.rustylab_pause_024CAB00000A=rule\nfirewall.rustylab_pause_024CAB00000A.name='x'\n".into()),
            ("ip", Some("-6")) => Ok("4: br-lan    inet6 2001:db8:1:10::1/60 scope global dynamic\n".into()),
            ("ip", _) => Ok("2: eth0    inet 203.0.113.9/24 brd 203.0.113.255 scope global eth0\n".into()),
            _ => Ok(String::new()),
        }
    }
}

pub fn fixture(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rustylab-test-{}-{tag}", std::process::id()));
    for (p, t) in [
        ("proc/uptime", "3650.50 100.0\n"),
        ("proc/loadavg", "0.42 0.30 0.20 1/100 999\n"),
        ("proc/meminfo", "MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 400 kB\n"),
        ("proc/net/dev", "Inter-|   Receive |  Transmit\n face |bytes packets errs drop fifo frame compressed multicast|bytes packets errs drop fifo colls carrier compressed\n  eth0: 1000 10 0 0 0 0 0 0 500 5 0 0 0 0 0 0\n    lo: 1 1 0 0 0 0 0 0 1 1 0 0 0 0 0 0\n"),
        ("proc/sys/kernel/hostname", "mockbox\n"),
        ("tmp/dhcp.leases", "1767000000 02:4c:ab:00:00:0a 192.168.1.10 studio-mac *\n"),
        ("tmp/sysinfo/model", "Test Router\n"),
        ("sys/class/thermal/thermal_zone0/temp", "48000\n"),
    ] {
        let f = d.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, t).unwrap();
    }
    d
}

pub fn host(tag: &str, runner: Box<dyn Runner>, source: FakeSource) -> Host {
    Host { root: fixture(tag), wan: "eth0".into(), lan: "br-lan".into(), capture: Arc::new(source), runner }
}

pub fn up(tag: &str, password: &str) -> (SocketAddr, Arc<Shared>, Arc<M<Vec<String>>>) {
    let log = Arc::new(M::new(Vec::new()));
    let (a, s) = start(host(tag, Box::new(Rec(log.clone())), Default::default()), password.into(), "127.0.0.1:0").unwrap();
    (a, s, log)
}

pub fn auth(pw: &str) -> String {
    format!("Basic {}", b64_encode(format!("admin:{pw}").as_bytes()))
}

pub fn get(addr: SocketAddr, path: &str) -> Result<crate::http::Response, Box<crate::http::Error>> {
    crate::http::get(&format!("http://{addr}{path}")).set("Authorization", &auth("pw")).call().map_err(Box::new)
}

pub fn get_json(addr: SocketAddr, path: &str) -> Value {
    get(addr, path).unwrap().into_json().unwrap()
}

pub fn get_code(addr: SocketAddr, path: &str) -> u16 {
    match get(addr, path) {
        Ok(r) => r.status(),
        Err(e) => match *e {
            crate::http::Error::Status(c, _) => c,
            e => panic!("{path}: {e}"),
        },
    }
}
