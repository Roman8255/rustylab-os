//! Services, the system log and package updates.

use super::{lock, reason, ubus, unavailable, Answer, Cache};
use crate::server::http::{number, parse_query, Reply};
use crate::server::{Host, Shared};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Services that would cut off this page, or the whole home, when restarted from it.
const KEEP: [&str; 3] = ["network", "firewall", "rustylab-agent"];
/// Lines read from the log, and how many are shown without `limit`.
const LOG_LINES: usize = 1000;
const LOG_DEFAULT: usize = 200;
const LEVELS: [&str; 8] = ["emerg", "alert", "crit", "err", "warn", "notice", "info", "debug"];
/// Longest time for loading the package lists over a slow line.
const CHECK_TIME: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(super) struct State {
    pub(super) services: Cache<Value>,
    log: Cache<Result<Arc<str>, &'static str>>,
    packages: Cache<Value>,
    check: Mutex<Check>,
    /// Held by the package manager's commands: they lock each other out.
    manager: Mutex<()>,
}

#[derive(Default)]
struct Check {
    running: bool,
    error: Option<&'static str>,
    /// The last answer about packages, shown while a check runs.
    last: Option<Value>,
}

pub(super) fn get(sh: &Arc<Shared>, path: &str, query: &str) -> Option<Answer> {
    let kept = &sh.api.system;
    Some(match path {
        "/api/services" => Ok(Reply::json(kept.services.get(|| services(&sh.host)))),
        "/api/logs" => logs(sh, query),
        "/api/updates" => Ok(Reply::json(updates(sh))),
        _ => return None,
    })
}

pub(super) fn post(sh: &Arc<Shared>, path: &str, body: &Value) -> Option<Result<(), String>> {
    let word = |k: &str| body[k].as_str().unwrap_or("");
    Some(match path {
        "/api/service" => restart(&sh.host, word("name"), word("action")),
        "/api/updates" if word("action") == "check" => check(sh),
        "/api/updates" => Err("unknown action".into()),
        _ => return None,
    })
}

// ---- services

fn valid_service(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && !s.starts_with(['-', '.']) && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// Name, starts by itself, runs now. `None` when it is not known, as for scripts that only do
/// something once.
type Service = (String, Option<bool>, Option<bool>);

/// The list of rpcd. Never `ubus call service list`: that one shows passwords given to services.
fn live(h: &Host) -> Result<Vec<Service>, &'static str> {
    // it starts every init script once, which takes seconds on a slow router
    let v = ubus(h, "rc", "list", None, Duration::from_secs(30), "The list of services could not be read.")?;
    let all = v.as_object().into_iter().flatten();
    Ok(all.filter(|(n, _)| valid_service(n)).map(|(n, s)| (n.clone(), s["enabled"].as_bool(), s["running"].as_bool())).collect())
}

/// Without rpcd: the init scripts, and the links that start them. What runs is not known.
fn from_files(h: &Host) -> Option<Vec<Service>> {
    let names = |dir: &str| -> Option<Vec<String>> {
        let list = std::fs::read_dir(h.root.join(dir)).ok()?;
        Some(list.flatten().filter_map(|f| f.file_name().into_string().ok()).filter(|n| valid_service(n)).collect())
    };
    let links = names("etc/rc.d");
    let starts = |name: &str| Some(links.as_ref()?.iter().any(|l| l.strip_prefix('S').and_then(|l| l.get(2..)) == Some(name)));
    Some(names("etc/init.d")?.into_iter().map(|n| (n.clone(), starts(&n), None)).collect())
}

fn services(h: &Host) -> Value {
    let mut list = match live(h) {
        Ok(l) => l,
        Err(e) => match from_files(h) {
            Some(l) => l,
            None => return unavailable(e),
        },
    };
    list.sort();
    let list: Vec<Value> = list
        .iter()
        .map(|(name, enabled, running)| json!({"name": name, "enabled": enabled, "running": running, "restart": *running == Some(true) && !KEEP.contains(&name.as_str())}))
        .collect();
    json!({"available": true, "services": list})
}

fn restart(h: &Host, name: &str, action: &str) -> Result<(), String> {
    if action != "restart" || !valid_service(name) {
        return Err("bad service request".into());
    }
    if KEEP.contains(&name) {
        return Err("this service is not restarted from here".into());
    }
    // asked anew, not from the kept answer
    if !live(h)?.iter().any(|(n, _, running)| n == name && *running == Some(true)) {
        return Err("no running service has this name".into());
    }
    h.runner
        .run_limited(&format!("/etc/init.d/{name}"), &["restart"], Duration::from_secs(60), 1 << 20)
        .map(|_| ())
        .map_err(|e| reason(&e, "The service did not restart. The system log may say why.").into())
}

// ---- log

#[derive(Debug, PartialEq)]
struct Line<'a> {
    time: Option<&'a str>,
    level: Option<&'a str>,
    source: Option<&'a str>,
    text: &'a str,
}

/// `Sat Dec  5 01:37:15 2026 daemon.info dnsmasq[2]: text`. A line of another shape is kept whole.
fn parse_line(l: &str) -> Line<'_> {
    let parts = || {
        let (time, rest) = (l.get(..24)?, l.get(24..)?.strip_prefix(' ')?);
        let (facility, rest) = rest.split_once(' ')?;
        let level = facility.split_once('.')?.1;
        // a program may leave its name out: `user.err : text`
        let (source, text) = rest.split_once(": ").or_else(|| Some((rest.strip_suffix(':')?, "")))?;
        (time.as_bytes().get(13) == Some(&b':') && LEVELS.contains(&level) && !source.contains(' '))
            .then_some(Line { time: Some(time), level: Some(level), source: Some(source).filter(|s| !s.is_empty()), text })
    };
    parts().unwrap_or(Line { time: None, level: None, source: None, text: l })
}

fn logs(sh: &Shared, query: &str) -> Answer {
    let q = parse_query(query).ok_or((400, "bad query".to_string()))?;
    let limit = number::<usize>(&q, "limit")?.unwrap_or(LOG_DEFAULT).clamp(1, LOG_LINES);
    let worst = match q.get("level").map(String::as_str).unwrap_or("") {
        "" => None,
        l => Some(LEVELS.iter().position(|x| *x == l).ok_or((400, "bad level".to_string()))?),
    };
    let find = q.get("q").map(|q| q.trim().to_lowercase()).unwrap_or_default();
    if find.len() > 200 {
        return Err((400, "the search text is too long".into()));
    }
    let text = sh.api.system.log.get(|| {
        let n = LOG_LINES.to_string();
        let out = sh.host.runner.run_limited("logread", &["-l", &n], Duration::from_secs(10), 4 << 20);
        out.map(Arc::from).map_err(|e| reason(&e, "The system log could not be read."))
    });
    let text = match text {
        Ok(t) => t,
        Err(e) => return Ok(Reply::json(unavailable(e))),
    };
    let wanted = |l: &Line| {
        // this level and everything worse
        worst.is_none_or(|w| l.level.and_then(|l| LEVELS.iter().position(|x| *x == l)).is_some_and(|i| i <= w))
            && (find.is_empty() || l.text.to_lowercase().contains(&find) || l.source.is_some_and(|s| s.to_lowercase().contains(&find)))
    };
    let mut newest: Vec<Line> = text.lines().rev().take(LOG_LINES).filter(|l| !l.trim().is_empty()).map(parse_line).filter(wanted).collect();
    let found = newest.len();
    newest.truncate(limit);
    let lines: Vec<Value> = newest.iter().rev().map(|l| json!({"time": l.time, "level": l.level, "source": l.source, "text": l.text})).collect();
    Ok(Reply::json(json!({"available": true, "found": found, "lines": lines})))
}

// ---- updates

#[derive(Clone, Copy, PartialEq)]
enum Manager {
    Opkg,
    Apk,
}

impl Manager {
    fn of(h: &Host) -> Option<Manager> {
        let has = |paths: [&str; 2]| paths.iter().any(|p| h.root.join(p).is_file());
        if has(["usr/bin/apk", "sbin/apk"]) {
            Some(Manager::Apk)
        } else if has(["bin/opkg", "usr/bin/opkg"]) {
            Some(Manager::Opkg)
        } else {
            None
        }
    }

    fn name(self) -> &'static str {
        match self {
            Manager::Opkg => "opkg",
            Manager::Apk => "apk",
        }
    }

    /// Whether there is any package list. Both programs say "nothing to update" without one.
    fn loaded(self, h: &Host) -> bool {
        let dir = match self {
            Manager::Opkg => "var/opkg-lists",
            Manager::Apk => "var/cache/apk",
        };
        std::fs::read_dir(h.root.join(dir)).into_iter().flatten().flatten().any(|f| {
            let name = f.file_name().to_string_lossy().into_owned();
            let list = match self {
                Manager::Opkg => !name.ends_with(".sig"),
                Manager::Apk => name.starts_with("APKINDEX."),
            };
            list && f.metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
        })
    }

    fn packages(self, h: &Host) -> Value {
        if !self.loaded(h) {
            return json!({"available": true, "manager": self.name(), "packages": null});
        }
        let args: &[&str] = match self {
            Manager::Opkg => &["list-upgradable"],
            Manager::Apk => &["list", "--upgradable", "--no-network"],
        };
        let unavailable = |why: &str| json!({"available": false, "manager": self.name(), "reason": why});
        let failed = "The package manager did not answer. It may be busy with something else.";
        let out = match h.runner.run_limited(self.name(), args, Duration::from_secs(60), 4 << 20) {
            Ok(out) => out,
            Err(e) => return unavailable(reason(&e, failed)),
        };
        let mut list: Vec<(&str, &str, &str)> = out.lines().filter_map(|l| self.package(l)).collect();
        // an answer of another shape does not mean "up to date"
        if list.is_empty() && !out.trim().is_empty() {
            return unavailable("The package manager's answer could not be read.");
        }
        list.sort();
        let list: Vec<Value> = list.iter().map(|(name, now, new)| json!({"name": name, "installed": now, "new": new})).collect();
        json!({"available": true, "manager": self.name(), "packages": list})
    }

    /// Name, installed and new version.
    fn package(self, line: &str) -> Option<(&str, &str, &str)> {
        match self {
            // busybox - 1.36.1-r2 - 1.36.1-r3
            Manager::Opkg => {
                let mut p = line.trim().split(" - ");
                let found = (p.next()?, p.next()?, p.next()?);
                (p.next().is_none() && !found.0.contains(' ')).then_some(found)
            }
            // busybox-1.37.0-r6 x86_64 {feeds/base/utils/busybox} (GPL-2.0) [upgradable from: busybox-1.37.0-r5]
            Manager::Apk => {
                let (name, new) = split_apk(line.split_whitespace().next()?)?;
                let old = line.split_once("[upgradable from: ")?.1.trim_end().strip_suffix(']')?;
                Some((name, split_apk(old)?.1, new))
            }
        }
    }
}

/// `luci-app-x-1.2-r3` is the package `luci-app-x`: a version has no `-` but the one of `-rN`.
fn split_apk(s: &str) -> Option<(&str, &str)> {
    let release = s.rfind("-r").filter(|i| s.len() > i + 2 && s.bytes().skip(i + 2).all(|b| b.is_ascii_digit()));
    let at = s.get(..release.unwrap_or(s.len()))?.rfind('-')?;
    Some((s.get(..at)?, s.get(at + 1..)?)).filter(|(n, v)| !n.is_empty() && !v.is_empty())
}

fn updates(sh: &Shared) -> Value {
    let kept = &sh.api.system;
    let Some(manager) = Manager::of(&sh.host) else { return unavailable("No package manager was found (opkg or apk).") };
    let running = lock(&kept.check).running;
    let mut v = None;
    if !running {
        let found = kept.packages.get(|| {
            // taken by a check that began just now: ask again later
            kept.manager.try_lock().map(|_guard| manager.packages(&sh.host)).unwrap_or(Value::Null)
        });
        v = Some(found).filter(|v| !v.is_null());
    }
    let mut c = lock(&kept.check);
    if let Some(v) = &v {
        c.last = Some(v.clone());
    }
    let waiting = json!({"available": true, "manager": manager.name(), "packages": null});
    let mut v = v.or_else(|| c.last.clone().filter(|v| v["available"] == true)).unwrap_or(waiting);
    if v["available"] == true {
        v["checking"] = json!(c.running);
        v["error"] = json!(c.error);
    }
    v
}

/// Loads the package lists, in the background and one at a time. Installs nothing.
fn check(sh: &Arc<Shared>) -> Result<(), String> {
    let manager = Manager::of(&sh.host).ok_or("no package manager was found")?;
    {
        let mut c = lock(&sh.api.system.check);
        if c.running {
            return Err("a check is already running".into());
        }
        c.running = true;
        c.error = None;
    }
    let sh2 = sh.clone();
    let work = move || {
        let kept = &sh2.api.system;
        let guard = lock(&kept.manager);
        let done = sh2.host.runner.run_limited(manager.name(), &["update"], CHECK_TIME, 4 << 20);
        drop(guard);
        kept.packages.clear();
        let mut c = lock(&kept.check);
        c.error = done.err().map(|e| reason(&e, "Not all package lists could be loaded. Does the router have internet access?"));
        c.running = false;
    };
    std::thread::Builder::new().spawn(work).map(|_| ()).map_err(|_| {
        lock(&sh.api.system.check).running = false;
        "the check could not be started".to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::super::testing::{post, put, Fake};
    use super::*;
    use crate::server::testkit::{get_code, get_json, host};
    use crate::server::{start, Runner};
    use std::sync::mpsc::{channel, Receiver};

    const SERVICES: &str = include_str!("fixtures/services.json");
    const LOG: &str = include_str!("fixtures/log.txt");

    fn named<'a>(v: &'a Value, name: &str) -> &'a Value {
        v["services"].as_array().unwrap().iter().find(|s| s["name"] == name).unwrap()
    }

    #[test]
    fn services_of_the_router() {
        let fake = Fake::default().on("ubus call rc list", SERVICES);
        let (addr, _) = fake.serve("api-svc");
        let v = get_json(addr, "/api/services");
        assert_eq!(v["services"].as_array().unwrap().len(), 7, "names that are no file names are dropped");
        assert_eq!(*named(&v, "dnsmasq"), json!({"name": "dnsmasq", "enabled": true, "running": true, "restart": true}));
        assert_eq!(*named(&v, "sysctl"), json!({"name": "sysctl", "enabled": true, "running": null, "restart": false}));
        assert_eq!(*named(&v, "sysntpd"), json!({"name": "sysntpd", "enabled": true, "running": false, "restart": false}));
        assert_eq!(*named(&v, "network"), json!({"name": "network", "enabled": true, "running": true, "restart": false}));
        assert_eq!(fake.ran("ubus call service"), 0);
    }

    #[test]
    fn services_without_rpcd_come_from_the_files() {
        let fake = Fake::default();
        let (addr, sh) = fake.serve("api-svcf");
        assert_eq!(get_json(addr, "/api/services")["available"], false);
        for f in ["etc/init.d/cron", "etc/init.d/umount", "etc/rc.d/S50cron", "etc/rc.d/K90umount"] {
            put(&sh, f, "");
        }
        sh.api.changed();
        let v = get_json(addr, "/api/services");
        assert_eq!(v["services"], json!([{"name": "cron", "enabled": true, "running": null, "restart": false}, {"name": "umount", "enabled": false, "running": null, "restart": false}]));
        // what runs is not known, so nothing is restarted
        assert_eq!(post(addr, "/api/service", json!({"name": "cron", "action": "restart"})).0, 400);
        assert_eq!(fake.ran("/etc/init.d/"), 0);
    }

    #[test]
    fn restarts_only_running_services_from_the_list() {
        let fake = Fake::default().on("ubus call rc list", SERVICES).on("/etc/init.d/dnsmasq restart", "");
        let (addr, _) = fake.serve("api-restart");
        for (name, action) in [("network", "restart"), ("firewall", "restart"), ("rustylab-agent", "restart"), ("sysntpd", "restart"), ("sysctl", "restart"), ("nosuch", "restart"),
            ("../../tmp/x", "restart"), ("-x", "restart"), ("", "restart"), ("dnsmasq; reboot", "restart"), ("dnsmasq", "stop"), ("dnsmasq", "")] {
            let (code, v) = post(addr, "/api/service", json!({"name": name, "action": action}));
            assert!(code == 400 && v["ok"] == false, "{name} {action}");
        }
        assert_eq!(post(addr, "/api/service", json!({"name": ["dnsmasq"], "action": "restart"})).0, 400);
        assert_eq!(post(addr, "/api/service", json!([])).0, 400);
        assert_eq!(fake.ran("/etc/init.d/"), 0);
        assert_eq!(post(addr, "/api/service", json!({"name": "dnsmasq", "action": "restart"})), (200, json!({"ok": true})));
        assert_eq!(fake.ran("/etc/init.d/dnsmasq restart"), 1);
        // a failure is told without what the script printed
        let (addr, _) = Fake::default().on("ubus call rc list", SERVICES).fail("/etc/init.d/dnsmasq restart", "sample-secret").serve("api-restart2");
        let (code, v) = post(addr, "/api/service", json!({"name": "dnsmasq", "action": "restart"}));
        assert!(code == 400 && !v.to_string().contains("sample-secret"));
    }

    #[test]
    fn log_lines_are_taken_apart() {
        let l: Vec<Line> = LOG.lines().map(parse_line).collect();
        assert_eq!((l[0].level, l[0].source), (Some("info"), Some("kernel")));
        assert!(l[0].text.starts_with("[    1.234567] br-lan"));
        assert_eq!((l[1].time, l[1].source), (Some("Sat Dec  5 01:37:16 2026"), Some("dnsmasq-dhcp[2]")));
        assert_eq!(l[3], Line { time: Some("Sat Dec  5 01:37:21 2026"), level: Some("err"), source: None, text: "jail: failed to clone/fork: Operation not permitted" });
        assert_eq!(l[5], Line { time: None, level: None, source: None, text: "something without a time" });
        for odd in ["", " ", "ž".repeat(30).as_str(), "Sat Dec  5 01:37:15 2026", "Sat Dec  5 01:37:15 2026 ", "Sat Dec  5 01:37:15 2026 daemon.info"] {
            assert_eq!(parse_line(odd).text, odd);
        }
    }

    #[test]
    fn log_is_filtered_by_level_and_text() {
        let fake = Fake::default().on("logread -l 1000", LOG);
        let (addr, _) = fake.serve("api-log");
        let texts = |q: &str| -> Vec<String> { get_json(addr, &format!("/api/logs{q}"))["lines"].as_array().unwrap().iter().map(|l| l["text"].as_str().unwrap().into()).collect() };
        assert_eq!(texts("").len(), 6);
        assert_eq!(texts("?level=warn"), ["No default route present, overriding ra_lifetime!", "jail: failed to clone/fork: Operation not permitted"]);
        assert_eq!(texts("?level=err&q=JAIL").len(), 1);
        assert_eq!(texts("?q=dnsmasq").len(), 1, "the source is searched too");
        assert_eq!(texts("?q=%3Cimg"), ["DHCPACK(br-lan) 192.0.2.10 02:4c:ab:00:00:0a <img src=x onerror=alert(1)>"]);
        assert_eq!(texts("?q=nothing+like+this").len(), 0);
        // the newest ones, in the order of time; the search looks at all lines first
        let v = get_json(addr, "/api/logs?limit=2");
        assert_eq!((&v["found"], &v["lines"][1]["text"], v["lines"].as_array().unwrap().len()), (&json!(6), &json!("something without a time"), 2));
        assert_eq!(texts("?limit=1&q=kernel").len(), 1);
        assert_eq!(texts("?limit=0").len(), 1);
        assert_eq!(texts("?limit=99999").len(), 6);
        for bad in ["?limit=-1", "?limit=x", "?level=loud", "?level=WARN", "?q=%zz", &format!("?q={}", "a".repeat(201))] {
            assert_eq!(get_code(addr, &format!("/api/logs{bad}")), 400, "{bad}");
        }
        assert_eq!(fake.ran("logread"), 1, "one reading serves every filter for a moment");
        let v = get_json(Fake::default().serve("api-nolog").0, "/api/logs");
        assert!(v["available"] == false && v["reason"].is_string());
    }

    #[test]
    fn package_lines() {
        assert_eq!(Manager::Opkg.package("procd-ujail - 2024.12.22~42d39376-r1 - 2026.03.14~c59f2d80-r1"), Some(("procd-ujail", "2024.12.22~42d39376-r1", "2026.03.14~c59f2d80-r1")));
        assert_eq!(Manager::Opkg.package("Collected errors:"), None);
        assert_eq!(split_apk("busybox-1.37.0-r5"), Some(("busybox", "1.37.0-r5")));
        assert_eq!(split_apk("luci-app-firewall-26.351.65177~4574ce5"), Some(("luci-app-firewall", "26.351.65177~4574ce5")));
        assert_eq!(split_apk("libfoo-rs-1.0"), Some(("libfoo-rs", "1.0")));
        for odd in ["", "-", "x", "x-", "-r1", "-1-r1"] {
            assert_eq!(split_apk(odd), None, "{odd}");
        }
    }

    #[test]
    fn updates_of_both_package_managers() {
        let fake = Fake::default().on("opkg list-upgradable", include_str!("fixtures/opkg.txt"));
        let (addr, sh) = fake.serve("api-opkg");
        assert_eq!(get_json(addr, "/api/updates")["available"], false, "no package manager");
        put(&sh, "bin/opkg", "");
        put(&sh, "var/opkg-lists/openwrt_base.sig", "x");
        let v = get_json(addr, "/api/updates");
        assert_eq!(v, json!({"available": true, "manager": "opkg", "packages": null, "checking": false, "error": null}), "the lists were never loaded");
        assert_eq!(fake.ran("opkg"), 0);
        put(&sh, "var/opkg-lists/openwrt_base", "x");
        sh.api.system.packages.clear();
        let v = get_json(addr, "/api/updates");
        assert_eq!(v["packages"][0], json!({"name": "busybox", "installed": "1.36.1-r2", "new": "1.36.1-r3"}));
        assert_eq!(v["packages"].as_array().unwrap().len(), 3);

        let list = "apk list --upgradable --no-network";
        let (addr, sh) = Fake::default().on(list, include_str!("fixtures/apk.txt")).serve("api-apk");
        put(&sh, "usr/bin/apk", "");
        assert_eq!(get_json(addr, "/api/updates")["packages"], Value::Null);
        put(&sh, "var/cache/apk/APKINDEX.48e23379.tar.gz", "x");
        sh.api.system.packages.clear();
        let v = get_json(addr, "/api/updates");
        assert_eq!((&v["manager"], &v["packages"][1]), (&json!("apk"), &json!({"name": "luci-app-firewall", "installed": "26.351.65177~4574ce5", "new": "26.358.38238~4f54d58"})));
    }

    #[test]
    fn up_to_date_is_only_said_when_it_is_known() {
        let ask = |tag: &str, fake: Fake| {
            let (addr, sh) = fake.serve(tag);
            put(&sh, "bin/opkg", "");
            put(&sh, "var/opkg-lists/openwrt_base", "x");
            get_json(addr, "/api/updates")
        };
        assert_eq!(ask("api-uptodate", Fake::default().on("opkg list-upgradable", ""))["packages"], json!([]));
        for (tag, fake) in [("api-locked", Fake::default().fail("opkg list-upgradable", "Could not lock /var/lock/opkg.lock")), ("api-oddpkg", Fake::default().on("opkg list-upgradable", "what is this"))] {
            let v = ask(tag, fake);
            assert!(v["available"] == false && v["reason"].is_string() && v.get("packages").is_none(), "{v}");
        }
    }

    /// One command that takes until the test says how it ended.
    struct Slow(&'static str, Mutex<Receiver<Result<String, String>>>, Fake);
    impl Runner for Slow {
        fn run(&self, cmd: &str, args: &[&str]) -> Result<String, String> {
            let known = self.2.run(cmd, args);
            if [&[cmd], args].concat().join(" ") == self.0 { self.1.lock().unwrap().recv().unwrap() } else { known }
        }
    }

    #[test]
    fn a_slow_list_of_services_holds_up_nobody_else() {
        let (end, wait) = channel();
        let fake = Fake::default().on("uci show firewall", "").on("uci commit firewall", "").on("/etc/init.d/firewall reload", "");
        let (addr, _) = start(host("api-slow", Box::new(Slow("ubus call rc list", Mutex::new(wait), fake.clone())), Default::default()), "pw".into(), "127.0.0.1:0").unwrap();
        let slow = std::thread::spawn(move || get_json(addr, "/api/services"));
        for _ in 0..500 {
            if fake.ran("ubus call rc list") == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(fake.ran("ubus call rc list"), 1);
        assert_eq!(post(addr, "/api/pause", json!({"mac": "02:4C:AB:00:00:0A", "pause": false})).0, 200);
        assert!(!slow.is_finished());
        // an answer begun before the change is not used for the next one
        end.send(Ok(SERVICES.into())).unwrap();
        end.send(Ok("{}".into())).unwrap();
        assert_eq!(slow.join().unwrap()["services"].as_array().unwrap().len(), 7);
        assert_eq!(get_json(addr, "/api/services")["services"], json!([]));
    }

    #[test]
    fn one_check_at_a_time_in_the_background() {
        let (end, wait) = channel();
        let fake = Fake::default().on("opkg list-upgradable", include_str!("fixtures/opkg.txt"));
        let (addr, sh) = start(host("api-check", Box::new(Slow("opkg update", Mutex::new(wait), fake.clone())), Default::default()), "pw".into(), "127.0.0.1:0").unwrap();
        let ask = || post(addr, "/api/updates", json!({"action": "check"}));
        assert_eq!(ask().0, 400, "no package manager");
        put(&sh, "bin/opkg", "");
        for bad in [json!({"action": "install"}), json!({}), Value::Null] {
            assert_eq!(post(addr, "/api/updates", bad).0, 400);
        }
        let until_done = || {
            for _ in 0..500 {
                let v = get_json(addr, "/api/updates");
                if v["checking"] == false {
                    return v;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("the check never ends")
        };
        assert_eq!(ask().0, 200);
        let v = get_json(addr, "/api/updates");
        assert_eq!((&v["checking"], &v["packages"]), (&json!(true), &Value::Null));
        assert_eq!(ask(), (400, json!({"ok": false, "error": "a check is already running"})));
        put(&sh, "var/opkg-lists/openwrt_base", "x");
        end.send(Ok(String::new())).unwrap();
        let v = until_done();
        assert_eq!((v["packages"].as_array().unwrap().len(), &v["error"]), (3, &Value::Null));
        // the known packages stay while the next check runs, and a failure is told
        assert_eq!(ask().0, 200);
        let v = get_json(addr, "/api/updates");
        assert_eq!((&v["checking"], v["packages"].as_array().unwrap().len()), (&json!(true), 3));
        end.send(Err("wget: sample-secret".into())).unwrap();
        let v = until_done();
        assert!(v["error"].as_str().unwrap().contains("internet") && !v.to_string().contains("sample-secret"));
        assert_eq!(fake.ran("opkg update"), 2);
        assert_eq!(fake.ran("opkg upgrade") + fake.ran("opkg install"), 0);
    }
}
