//! Ad and tracker blocking for the whole home: a public list of names becomes an extra hosts
//! file of dnsmasq (`/tmp/hosts`), which it reads again on SIGHUP. No settings of the router are
//! changed, and turning it off removes the file. The one exception is counting per device
//! (`adblock_stats.rs`), which turns on the query log of dnsmasq when asked to.
//!
//! * `GET /api/adblock`
//! * `POST /api/adblock` `{"action": "on"|"off"|"update"|"allow"|"unallow"|"count-on"|"count-off", "list"?, "domain"?, "token"}`
//!
//! The list is downloaded again once a day and after a restart of the router (`/tmp` is empty
//! then). Only what was chosen is kept on flash, never the list.

use super::gateway::{sections, valid_id};
use super::{adblock_stats as stats, lock, safety::confirmed, unavailable, Answer};
use crate::server::http::Reply;
use crate::server::{safety, Host, Shared};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::Write;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SETTINGS: &str = "etc/rustylab/adblock.json";
const HOSTS: &str = "tmp/hosts/rustylab-adblock";
/// Written here first: everything in `tmp/hosts` is read by dnsmasq.
const TEMP: &str = "tmp/rustylab-adblock.new";
/// (id, name, address). Fixed: no address comes from a request.
const LISTS: [(&str, &str, &str); 2] = [
    ("stevenblack", "StevenBlack", "https://raw.githubusercontent.com/StevenBlack/hosts/master/hosts"),
    ("adaway", "AdAway", "https://adaway.org/hosts.txt"),
];
const MAX_BYTES: u64 = 8 << 20;
const MAX_NAMES: usize = 200_000;
/// Fewer than this is an error page or a broken download, not a list.
const MIN_NAMES: usize = 1000;
const MAX_ALLOWED: usize = 100;
const DAY: u64 = 86_400;
const RETRY: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(super) struct State {
    job: Mutex<Job>,
    /// One writer of the settings and the hosts file at a time.
    writing: Mutex<()>,
    /// One download at a time.
    loading: Mutex<()>,
}

#[derive(Default)]
struct Job {
    running: bool,
    /// Someone asked for a new download.
    wanted: bool,
    error: Option<&'static str>,
    tried: Option<Instant>,
}

#[derive(Clone, Default)]
struct Settings {
    enabled: bool,
    list: usize,
    allow: Vec<String>,
    /// When the loaded list was downloaded (seconds since 1970) and how many names it has.
    updated: Option<u64>,
    count: Option<u64>,
    /// Blocked requests are counted per device; `own_log`: the query log was turned on for it.
    counting: bool,
    own_log: bool,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn valid_name(d: &str) -> bool {
    d.len() <= 253
        && d.contains('.')
        && !d.ends_with(".local")
        && !d.ends_with(".localdomain")
        && !d.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && d.split('.').all(|l| !l.is_empty() && l.len() <= 63 && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'))
}

/// Is `name` one of the allowed names, or below one?
fn allowed(name: &str, allow: &[String]) -> bool {
    allow.iter().any(|a| name.strip_suffix(a.as_str()).is_some_and(|rest| rest.is_empty() || rest.ends_with('.')))
}

/// The names of a list in hosts format (`0.0.0.0 name`) or with one name per line.
fn parse(text: &str, allow: &[String]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for line in text.lines() {
        let mut words = line.split('#').next().unwrap_or("").split_whitespace();
        let name = match (words.next(), words.next()) {
            (Some("0.0.0.0" | "127.0.0.1"), Some(name)) => name,
            (Some(name), None) => name,
            _ => continue,
        };
        let name = name.to_ascii_lowercase();
        if valid_name(&name) && !allowed(&name, allow) {
            out.insert(name);
        }
    }
    out
}

fn settings(h: &Host) -> Settings {
    let text = h.try_read_bounded(&format!("/{SETTINGS}"), 64 << 10).unwrap_or_default();
    let v: Value = serde_json::from_str(&text).unwrap_or_default();
    Settings {
        enabled: v["enabled"] == true,
        list: LISTS.iter().position(|l| v["list"] == l.0).unwrap_or(0),
        allow: v["allow"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|d| valid_name(d)).take(MAX_ALLOWED).map(String::from).collect(),
        updated: v["updated"].as_u64(),
        count: v["count"].as_u64(),
        counting: v["counting"] == true,
        own_log: v["ownLog"] == true,
    }
}

/// Writes beside and then moves, readable for dnsmasq.
fn replace(h: &Host, temp: &str, file: &str, text: &str) -> std::io::Result<()> {
    let (temp, file) = (h.root.join(temp), h.root.join(file));
    for f in [&temp, &file] {
        if let Some(dir) = f.parent() {
            std::fs::create_dir_all(dir)?;
        }
    }
    let mut out = std::fs::File::create(&temp)?;
    out.write_all(text.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        out.set_permissions(std::fs::Permissions::from_mode(0o644))?;
    }
    std::fs::rename(temp, file)
}

fn save(h: &Host, s: &Settings) -> Result<(), String> {
    let v = json!({"enabled": s.enabled, "list": LISTS.get(s.list).map_or("", |l| l.0), "allow": s.allow, "updated": s.updated, "count": s.count, "counting": s.counting, "ownLog": s.own_log});
    replace(h, &format!("{SETTINGS}.new"), SETTINGS, &v.to_string()).map_err(|_| "The settings of the ad blocker cannot be saved.".into())
}

/// The running dnsmasq reads its extra hosts files again, without a restart.
fn reread(h: &Host) -> Result<(), &'static str> {
    h.runner.run("killall", &["-HUP", "dnsmasq"]).map(|_| ()).map_err(|_| "dnsmasq could not be told to read the names.")
}

/// Both families: with only one the other would still be asked for outside.
fn write_hosts<'a>(h: &Host, names: impl Iterator<Item = &'a String>) -> Result<(), &'static str> {
    let text: String = names.map(|n| format!("0.0.0.0 {n}\n:: {n}\n")).collect();
    replace(h, TEMP, HOSTS, &text).map_err(|_| "The list of blocked names cannot be written.")?;
    reread(h)
}

/// Downloads the chosen list and puts it to work.
fn load(sh: &Shared) -> Result<(), &'static str> {
    let kept = &sh.api.adblock;
    let asked = settings(&sh.host);
    let Some(list) = LISTS.get(asked.list) else { return Ok(()) };
    let text = sh
        .host
        .runner
        .run_limited("uclient-fetch", &["-q", "-T", "20", "-O", "-", list.2], Duration::from_secs(90), MAX_BYTES)
        .map_err(|_| "The list could not be downloaded.")?;
    // what was chosen may have changed during the download
    let _writing = lock(&kept.writing);
    let mut s = settings(&sh.host);
    if !s.enabled || s.list != asked.list {
        return Ok(());
    }
    let names = parse(&text, &s.allow);
    if names.len() < MIN_NAMES {
        return Err("What was downloaded is not a list of names.");
    }
    if names.len() > MAX_NAMES {
        return Err("The list is too long.");
    }
    write_hosts(&sh.host, names.iter())?;
    (s.updated, s.count) = (Some(now()), Some(names.len() as u64));
    save(&sh.host, &s).map_err(|_| "The settings of the ad blocker cannot be saved.")
}

/// Downloads when asked, when the file is gone, and once a day.
fn tick(sh: &Shared) {
    let kept = &sh.api.adblock;
    let _loading = lock(&kept.loading);
    let s = settings(&sh.host);
    {
        let mut job = lock(&kept.job);
        let due = !sh.host.root.join(HOSTS).exists() || s.updated.is_none_or(|t| now().saturating_sub(t) >= DAY);
        let waiting = job.tried.is_some_and(|t| t.elapsed() < RETRY);
        if !s.enabled || !(job.wanted || due && !waiting) {
            return;
        }
        (job.running, job.wanted, job.tried) = (true, false, Some(Instant::now()));
    }
    let result = load(sh);
    let mut job = lock(&kept.job);
    (job.running, job.error) = (false, result.err());
}

/// Looks after the list for the life of the agent.
pub(super) fn watch(sh: &Arc<Shared>) {
    loop {
        std::thread::sleep(Duration::from_secs(5));
        tick(sh);
        count(sh);
    }
}

/// Reads what dnsmasq logged since the last time.
fn count(sh: &Shared) {
    let _writing = lock(&sh.api.adblock.writing);
    let s = settings(&sh.host);
    // `own_log` without `counting`: switched off, but the change may not have been kept
    if s.counting || s.own_log {
        stats::count(&sh.host, true, s.own_log, now());
    }
}

/// Nikki takes the DNS questions of the home before dnsmasq sees them.
fn bypassed(h: &Host) -> bool {
    let Ok(secs) = sections(h, "nikki") else { return false };
    let on = |id: &str, key: &str| secs.iter().any(|s| s.id == id && s.get(key) == "1");
    let by_proxy = on("proxy", "enabled") && (on("proxy", "ipv4_dns_hijack") || on("proxy", "ipv6_dns_hijack"));
    let by_tun = on("mixin", "tun_enabled") && on("mixin", "tun_dns_hijack");
    on("config", "enabled") && (by_proxy || by_tun)
}

fn view(sh: &Shared) -> Value {
    if sections(&sh.host, "dhcp").is_err() {
        return unavailable("The ad blocker needs dnsmasq on an OpenWrt router.");
    }
    let s = settings(&sh.host);
    // what the router does now counts: a change that was not kept has been undone
    let counting = (s.counting || s.own_log) && sections(&sh.host, "dhcp").is_ok_and(|all| all.iter().any(|x| x.kind == "dnsmasq" && stats::logging(x)));
    let (since, total, devices) = if counting { stats::summary(&sh.host) } else { (None, 0, Vec::new()) };
    let job = lock(&sh.api.adblock.job);
    let loaded = s.enabled && sh.host.root.join(HOSTS).exists();
    let lists: Vec<Value> = LISTS.iter().map(|l| json!({"id": l.0, "name": l.1})).collect();
    json!({"available": true, "enabled": s.enabled, "list": LISTS.get(s.list).map_or("", |l| l.0), "lists": lists, "allow": s.allow,
        "count": s.count.filter(|_| loaded), "updated": s.updated.filter(|_| loaded), "running": job.running || job.wanted,
        "error": job.error.filter(|_| s.enabled), "bypassed": bypassed(&sh.host),
        "counting": counting, "since": since, "blocked": total, "devices": devices})
}

fn change(sh: &Shared, body: &Value) -> Result<(), String> {
    let text = |k: &str| body[k].as_str().unwrap_or("").trim().to_ascii_lowercase();
    let (action, domain) = (text("action"), text("domain").trim_end_matches('.').to_string());
    let h = &sh.host;
    let kept = &sh.api.adblock;
    let _writing = lock(&kept.writing);
    let mut s = settings(h);
    let mut download = false;
    match action.as_str() {
        "on" => {
            sections(h, "dhcp")?;
            let list = text("list");
            let list = LISTS.iter().position(|l| l.0 == list).ok_or("unknown request")?;
            // the names of another list are not this one's
            if list != s.list {
                (s.updated, s.count) = (None, None);
            }
            (s.enabled, s.list, download) = (true, list, true);
            save(h, &s)?;
        }
        "off" => {
            s.enabled = false;
            save(h, &s)?;
            lock(&kept.job).wanted = false;
            if h.root.join(HOSTS).exists() {
                std::fs::remove_file(h.root.join(HOSTS)).map_err(|_| "The list of blocked names cannot be removed.")?;
                reread(h)?;
            }
        }
        "update" if s.enabled => download = true,
        "allow" => {
            if !valid_name(&domain) {
                return Err("this is not a domain name".into());
            }
            if s.allow.contains(&domain) {
                return Err("this name is already there".into());
            }
            if s.allow.len() >= MAX_ALLOWED {
                return Err("There are too many allowed names.".into());
            }
            s.allow.push(domain);
            // taken out of the loaded file at once, without a download
            if let Ok(text) = h.try_read_bounded(&format!("/{HOSTS}"), 4 * MAX_BYTES) {
                let names = parse(&text.replace(":: ", "0.0.0.0 "), &s.allow);
                write_hosts(h, names.iter())?;
                s.count = Some(names.len() as u64);
            }
            save(h, &s)?;
        }
        "unallow" => {
            let before = s.allow.len();
            s.allow.retain(|a| *a != domain);
            if s.allow.len() == before {
                return Err("this name is gone already".into());
            }
            save(h, &s)?;
            download = s.enabled;
        }
        "count-on" | "count-off" => {
            let on = action == "count-on";
            let secs = sections(h, "dhcp")?;
            let main = secs.iter().find(|x| x.kind == "dnsmasq" && valid_id(&x.id)).ok_or("dnsmasq has no settings")?;
            // what the router does now, not what was saved: an unkept change was undone
            let counted = stats::logging(main) && (s.counting || s.own_log);
            let (commands, own) = stats::switch(main, on, s.own_log)?;
            if !commands.is_empty() {
                let commands: Vec<(&str, &str)> = commands.iter().map(|(a, b)| (*a, b.as_str())).collect();
                let edit = safety::stage_uci(h, "dhcp", &commands)?;
                // saved first: a log turned on by us must never be left to grow without bound
                let before = s.own_log;
                s.own_log = own;
                save(h, &s)?;
                if let Err(e) = safety::apply(h, &[edit], &["dnsmasq"]) {
                    s.own_log = before;
                    save(h, &s)?;
                    return Err(e.into());
                }
                if !on {
                    stats::empty(h);
                }
            }
            if on && !counted {
                stats::reset(h, now());
            }
            (s.counting, s.own_log) = (on, own);
            save(h, &s)?;
        }
        _ => return Err("unknown request".into()),
    }
    if download {
        let mut job = lock(&kept.job);
        (job.wanted, job.error) = (true, None);
    }
    Ok(())
}

pub(super) fn get(sh: &Shared, path: &str) -> Option<Answer> {
    (path == "/api/adblock").then(|| Ok(Reply::json(view(sh))))
}

pub(super) fn post(sh: &Shared, path: &str, body: &Value, from: IpAddr) -> Option<Result<(), String>> {
    (path == "/api/adblock").then(|| {
        let s = |k: &str| body[k].as_str().unwrap_or("");
        confirmed(sh, body, "adblock", &[s("action"), s("list"), s("domain")].join("|"), from)?;
        change(sh, body)
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use super::super::testing::post;
    use crate::server::testkit::{get as fetch, host};
    use crate::server::Runner;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A router whose download gives `0`; counts how often dnsmasq is told to read again.
    #[derive(Clone, Default)]
    struct Router(Arc<Mutex<String>>, Arc<AtomicUsize>, bool, bool);

    impl Runner for Router {
        fn run(&self, cmd: &str, args: &[&str]) -> Result<String, String> {
            match (cmd, args.last().copied()) {
                ("uci", Some("dhcp")) => Ok("dhcp.cfg1=dnsmasq\n".into()),
                ("uci", Some("nikki")) if self.2 => Ok("nikki.config=config\nnikki.config.enabled='1'\nnikki.proxy=proxy\nnikki.proxy.enabled='1'\nnikki.proxy.ipv4_dns_hijack='1'\n".into()),
                ("uclient-fetch", _) => {
                    let text = lock(&self.0).clone();
                    (!text.is_empty()).then_some(text).ok_or_else(|| "no line".into())
                }
                ("uci", Some("nikki")) if self.3 => Ok("nikki.config=config\nnikki.config.enabled='1'\nnikki.mixin=mixin\nnikki.mixin.tun_enabled='1'\nnikki.mixin.tun_dns_hijack='1'\n".into()),
                ("killall", _) => {
                    self.1.fetch_add(1, Ordering::SeqCst);
                    Ok(String::new())
                }
                _ => Err("not found".into()),
            }
        }
    }

    fn list() -> String {
        (0..MIN_NAMES).map(|i| format!("0.0.0.0 ads{i}.example.com\n")).collect::<String>() + "0.0.0.0 banner.example.net\n"
    }

    fn start(tag: &str, router: Router) -> (std::net::SocketAddr, Arc<Shared>) {
        crate::server::start(host(tag, Box::new(router), Default::default()), "pw".into(), "127.0.0.1:0").unwrap()
    }

    #[test]
    fn lists_are_read_with_care() {
        let text = "# c\n127.0.0.1 localhost\n0.0.0.0 0.0.0.0\n0.0.0.0 Ads.Example.com # x\ntracker.example.org\n0.0.0.0 a b\n0.0.0.0 x';reboot.com\n<html>\n10.0.0.1 evil.example\n0.0.0.0 sub.shop.example\n";
        let names: Vec<String> = parse(text, &["shop.example".into()]).into_iter().collect();
        assert_eq!(names, ["ads.example.com", "tracker.example.org"]);
        assert!(!allowed("myshop.example", &["shop.example".into()]));
    }

    #[test]
    fn on_allow_restart_and_off() {
        let router = Router(Arc::new(Mutex::new(list())), Default::default(), false, false);
        let (addr, sh) = start("adblock", router.clone());
        let hosts = sh.host.root.join(HOSTS);
        let read = || std::fs::read_to_string(&hosts).unwrap();
        change(&sh, &json!({"action": "on", "list": "stevenblack"})).unwrap();
        tick(&sh);
        assert!(read().contains("0.0.0.0 banner.example.net\n:: banner.example.net\n"));
        assert_eq!(router.1.load(Ordering::SeqCst), 1);

        change(&sh, &json!({"action": "allow", "domain": "example.net"})).unwrap();
        assert!(!read().contains("banner") && read().contains(":: ads0.example.com"));
        let v = view(&sh);
        assert_eq!((v["count"].as_u64(), v["bypassed"].as_bool()), (Some(MIN_NAMES as u64), Some(false)));

        // after a restart of the router `/tmp` is empty
        std::fs::remove_file(&hosts).unwrap();
        lock(&sh.api.adblock.job).tried = None;
        tick(&sh);
        assert!(hosts.exists() && !read().contains("banner"));

        // a broken download leaves the old list
        *lock(&router.0) = "<html>error</html>".into();
        change(&sh, &json!({"action": "update"})).unwrap();
        tick(&sh);
        assert!(read().contains(":: ads0.example.com"));
        assert_eq!(view(&sh)["error"], "What was downloaded is not a list of names.");

        // on and off again before the watcher came round
        change(&sh, &json!({"action": "on", "list": "stevenblack"})).unwrap();
        change(&sh, &json!({"action": "off"})).unwrap();
        assert_eq!(view(&sh)["running"], false);
        change(&sh, &json!({"action": "off"})).unwrap();
        tick(&sh);
        assert!(!hosts.exists() && view(&sh)["count"].is_null());
        assert!(fetch(addr, "/api/adblock").is_ok());
        let mut on = json!({"action": "on", "list": "adaway"});
        assert_eq!(post(addr, "/api/adblock", on.clone()).0, 400, "no yes, no change");
        on["token"] = post(addr, "/api/confirm", json!({"op": "adblock", "target": "on|adaway|"})).1["token"].clone();
        std::thread::sleep(Duration::from_millis(450));
        assert_eq!(post(addr, "/api/adblock", on).0, 200);
        assert_eq!(view(&sh)["list"], "adaway");
    }

    #[test]
    fn counting_shows_what_the_router_really_logs() {
        let (_, sh) = start("adblock-count", Router::default());
        // the query log is not on: nothing may look counted, whatever was saved
        save(&sh.host, &Settings { counting: true, ..Settings::default() }).unwrap();
        let v = view(&sh);
        assert_eq!((v["counting"].as_bool(), v["blocked"].as_u64()), (Some(false), Some(0)));
    }

    /// A router whose query log goes to our file.
    struct Logging;

    impl Runner for Logging {
        fn run(&self, cmd: &str, args: &[&str]) -> Result<String, String> {
            match (cmd, args.last().copied()) {
                ("uci", Some("dhcp")) => Ok("dhcp.cfg1=dnsmasq\ndhcp.cfg1.logqueries='1'\ndhcp.cfg1.logfacility='/tmp/dnsmasq-queries.log'\n".into()),
                _ => Err("not found".into()),
            }
        }
    }

    #[test]
    fn a_switch_off_that_was_not_kept_still_counts() {
        let (_, sh) = crate::server::start(host("adblock-undone", Box::new(Logging), Default::default()), "pw".into(), "127.0.0.1:0").unwrap();
        save(&sh.host, &Settings { own_log: true, ..Settings::default() }).unwrap();
        assert_eq!(view(&sh)["counting"], true);
    }

    #[test]
    fn says_when_nikki_answers_dns_itself() {
        let (_, sh) = start("adblock-nikki", Router(Default::default(), Default::default(), true, false));
        assert_eq!(view(&sh)["bypassed"], true);
        let (_, sh) = start("adblock-tun", Router(Default::default(), Default::default(), false, true));
        assert_eq!(view(&sh)["bypassed"], true);
    }
}
