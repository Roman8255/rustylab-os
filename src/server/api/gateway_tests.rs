use super::super::testing::{post, put};
use super::*;
use crate::server::testkit::{get_json, host};
use crate::server::{start, Runner};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const FIREWALL: &str = "firewall.cfg01=defaults\nfirewall.cfg02=redirect\nfirewall.cfg02.name='web'\nfirewall.cfg02.src='wan'\nfirewall.cfg02.src_dport='8443'\nfirewall.cfg02.dest_ip='192.168.1.20'\nfirewall.cfg02.proto='tcp'\n";
const DHCP: &str = "dhcp.cfg01=dnsmasq\ndhcp.cfg01.address='/nas.example/192.168.1.5'\ndhcp.lan=dhcp\ndhcp.lan.interface='lan'\ndhcp.lan.start='100'\ndhcp.lan.limit='50'\ndhcp.cfg02=host\ndhcp.cfg02.name='nas'\ndhcp.cfg02.mac='02:00:00:00:00:05'\ndhcp.cfg02.ip='192.168.1.5'\n";
const SQM: &str = "sqm.eth1=queue\nsqm.eth1.interface='eth0'\nsqm.eth1.enabled='0'\n";

/// Answers `uci`, keeps what was staged, and reports for the guard.
#[derive(Clone)]
struct Router {
    ran: Arc<Mutex<Vec<String>>>,
    root: Arc<Mutex<PathBuf>>,
}

impl Runner for Router {
    fn run(&self, cmd: &str, args: &[&str]) -> Result<String, String> {
        self.ran.lock().unwrap().push(format!("{cmd} {}", args.join(" ")));
        Ok(match (cmd, args) {
            ("uci", ["-X", "show", "firewall"]) => FIREWALL.into(),
            ("uci", ["-X", "show", "dhcp"]) => DHCP.into(),
            ("uci", ["-X", "show", "sqm"]) => SQM.into(),
            // staging: the commit changes the private copy
            ("uci", ["-c", conf, _, _, "commit", name]) => {
                let f = std::path::Path::new(conf).join(name);
                let old = std::fs::read_to_string(&f).unwrap_or_default();
                std::fs::write(f, old + "new\n").map_err(|e| e.to_string())?;
                String::new()
            }
            ("ip", ["-4", ..]) => "3: br-lan    inet 192.168.1.1/24 brd 192.168.1.255 scope global br-lan\n".into(),
            ("ip", ["neigh"]) => "192.168.1.101 dev br-lan lladdr 02:00:00:00:00:07 REACHABLE\n".into(),
            _ => String::new(),
        })
    }

    fn detach(&self, _: &str, _: &[&str]) -> Result<(), String> {
        let dir = self.root.lock().unwrap().join("etc/rustylab/safety");
        let journal: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("pending.json")).unwrap()).unwrap();
        std::fs::write(dir.join("guard.alive"), journal["id"].as_str().unwrap()).map_err(|e| e.to_string())
    }
}

fn serve(tag: &str) -> (SocketAddr, Arc<crate::server::Shared>, Router) {
    let router = Router { ran: Arc::default(), root: Arc::default() };
    let host = host(tag, Box::new(router.clone()), Default::default());
    *router.root.lock().unwrap() = host.root.clone();
    let _ = std::fs::remove_dir_all(host.root.join("etc/rustylab"));
    let (a, sh) = start(host, "pw".into(), "127.0.0.1:0").unwrap();
    put(&sh, "proc/sys/kernel/random/boot_id", "boot\n");
    for f in ["firewall", "dhcp", "sqm"] {
        put(&sh, &format!("etc/config/{f}"), "old\n");
    }
    (a, sh, router)
}

fn token(a: SocketAddr, op: &str, target: &str) -> Value {
    let t = post(a, "/api/confirm", json!({"op": op, "target": target})).1["token"].clone();
    // a token used at once was not confirmed by a person
    std::thread::sleep(std::time::Duration::from_millis(450));
    t
}

fn count(r: &Router, part: &str) -> usize {
    r.ran.lock().unwrap().iter().filter(|l| l.contains(part)).count()
}

fn revert(a: SocketAddr, answer: &Value) {
    assert_eq!(post(a, "/api/safety/revert", json!({"id": answer["pending"]["id"]})).0, 200);
}

#[test]
fn a_port_forward_needs_a_yes_and_can_be_taken_back() {
    let (a, sh, router) = serve("gw-forward");
    let mut body = json!({"action": "add", "name": "game", "proto": "udp", "srcDport": "9000", "destIp": "192.168.1.30", "destPort": ""});
    let refused = post(a, "/api/gateway/forwards", body.clone());
    assert_eq!((refused.0, count(&router, "commit")), (400, 0));
    for (field, value) in [("srcDport", "22"), ("srcDport", "8443"), ("destIp", "192.168.1.1"), ("destIp", "10.0.0.1"), ("name", "a'b")] {
        let mut bad = body.clone();
        bad["proto"] = json!("tcp");
        bad[field] = json!(value);
        bad["token"] = token(a, "port-forward", &forward_target(&bad));
        assert_eq!(post(a, "/api/gateway/forwards", bad).0, 400, "{field}={value}");
    }
    body["token"] = token(a, "port-forward", &forward_target(&body));
    let done = post(a, "/api/gateway/forwards", body);
    assert_eq!((done.0, done.1["pending"]["files"][0].as_str()), (200, Some("firewall")), "{}", done.1);
    assert!(count(&router, ".src_dport=9000") == 1 && count(&router, ".dest_ip=192.168.1.30") == 1);
    assert_eq!(std::fs::read_to_string(sh.host.root.join("etc/config/firewall")).unwrap(), "old\nnew\n");
    revert(a, &done.1);
    // the rule the user saw, else nothing
    let mut del = json!({"action": "delete", "id": "cfg02", "name": "other", "srcDport": "8443"});
    del["token"] = token(a, "port-forward", &forward_target(&del));
    assert_eq!(post(a, "/api/gateway/forwards", del).0, 400);
    let view = get_json(a, "/api/gateway/forwards");
    assert_eq!((view["rules"][0]["name"].as_str(), view["rules"][0]["destPort"].as_str()), (Some("web"), Some("8443")));
}

#[test]
fn ledger_dns_and_sqm() {
    let (a, sh, router) = serve("gw-ledger");
    put(&sh, "tmp/dhcp.leases", "0 02:00:00:00:00:06 192.168.1.101 phone *\n");
    let v = get_json(a, "/api/gateway/ledger");
    assert_eq!(v["pools"][0]["start"], "192.168.1.100", "{v}");
    let kinds: Vec<&str> = v["entries"].as_array().unwrap().iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["conflict", "conflict", "static"], "{v}");

    let v = get_json(a, "/api/gateway/dns");
    assert_eq!((v["rewrites"][0]["domain"].as_str(), v["logging"].as_bool(), v["cacheHit"].as_u64()), (Some("*.nas.example"), Some(false), None));
    // a log left behind by logging that is off says nothing
    put(&sh, "tmp/dnsmasq-queries.log", "Dec 28 12:00:01 dnsmasq[1]: query[A] example.org from 192.168.1.5\n");
    assert_eq!(get_json(a, "/api/gateway/dns")["logging"], false);
    assert_eq!(post(a, "/api/gateway/dns", json!({"action": "add", "domain": "x y", "ip": "192.168.1.5"})).0, 400);
    let mut add = json!({"action": "add", "domain": "tv.example", "ip": "192.168.1.9"});
    assert_eq!(post(a, "/api/gateway/dns", add.clone()).0, 400, "no yes, no change");
    add["token"] = token(a, "dns.rewrite", "add|tv.example|192.168.1.9");
    let done = post(a, "/api/gateway/dns", add);
    assert_eq!(done.1["pending"]["files"][0], "dhcp", "{:?}", done.1);
    assert_eq!(count(&router, ".name=tv.example"), 1);
    revert(a, &done.1);

    assert_eq!(post(a, "/api/gateway/sqm", json!({"section": "eth1", "mode": "both", "upKbps": 5, "downKbps": 5000})).0, 400);
    let done = post(a, "/api/gateway/sqm", json!({"section": "eth1", "mode": "upload", "upKbps": 20000}));
    assert_eq!(done.1["pending"]["files"][0], "sqm", "{:?}", done.1);
    assert!(count(&router, ".upload=20000") == 1 && count(&router, ".download=0") == 1);
    revert(a, &done.1);
}

#[test]
fn upnp_mappings_and_exposure() {
    let (a, sh, router) = serve("gw-upnp");
    put(&sh, "var/run/miniupnpd.leases", "TCP:6000:192.168.1.40:6000:0:game\nUDP:6001:192.168.1.41:6001:0:call\n");
    let v = get_json(a, "/api/gateway/forwards");
    assert_eq!(v["upnp"]["leases"].as_array().unwrap().len(), 2);
    let mut body = json!({"proto": "TCP", "port": 6000});
    assert_eq!(post(a, "/api/gateway/upnp", body.clone()).0, 400);
    body["token"] = token(a, "upnp-revoke", "TCP|6000");
    let done = post(a, "/api/gateway/upnp", body);
    assert_eq!(done.0, 200, "{}", done.1);
    assert_eq!(std::fs::read_to_string(sh.host.root.join("var/run/miniupnpd.leases")).unwrap(), "UDP:6001:192.168.1.41:6001:0:call\n");
    assert_eq!(count(&router, "/etc/init.d/miniupnpd restart"), 1);
    let v = get_json(a, "/api/gateway/exposure");
    assert_eq!(v["entries"][0]["source"], "static", "{v}");
    assert!(in_kernel("tcp dport 8443 counter dnat ip to 192.168.1.20:8443", "8443", "192.168.1.20"));
    assert!(!in_kernel("tcp dport 8443 counter dnat ip to 192.168.1.21:8443", "8443", "192.168.1.20"));
}

#[test]
fn secrets_are_never_answered() {
    let (a, sh, _) = serve("gw-notify");
    let secret = "12345:SecretToken";
    assert_eq!(post(a, "/api/gateway/notify", json!({"webhook": "http://example.com"})).0, 400);
    assert_eq!(post(a, "/api/gateway/notify", json!({"enabled": true, "token": secret, "chat": "42", "events": ["wan", "nonsense"]})).0, 200);
    let v = get_json(a, "/api/gateway/notify");
    assert!(v["telegramConfigured"] == true && v["webhookConfigured"] == false && !v.to_string().contains("Secret"), "{v}");
    assert_eq!(v["events"], json!(["wan"]));
    // the stand-in curl gives no answer of Telegram
    let test = post(a, "/api/gateway/notify-test", json!({}));
    assert!(test.0 == 400 && !test.1.to_string().contains("Secret"), "{:?}", test.1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(sh.host.root.join("etc/rustylab/notify.json")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
