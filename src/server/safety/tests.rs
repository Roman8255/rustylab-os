use super::*;
use crate::server::testkit::{auth, fixture, raw};
use crate::server::Runner;
use crate::traffic::capture::fake::FakeSource;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Default)]
struct Fake {
    ran: Mutex<Vec<String>>,
    /// Commands starting with this fail.
    fail: Mutex<String>,
    no_guard: AtomicBool,
    root: PathBuf,
}

struct Stand(Arc<Fake>);

impl Runner for Stand {
    fn run(&self, cmd: &str, args: &[&str]) -> Result<String, String> {
        let line = format!("{cmd} {}", args.join(" "));
        self.0.ran.lock().unwrap().push(line.clone());
        let fail = self.0.fail.lock().unwrap().clone();
        if !fail.is_empty() && line.starts_with(&fail) {
            return Err("boom".into());
        }
        Ok(String::new())
    }

    /// The guard reports itself, as the real one does.
    fn detach(&self, cmd: &str, args: &[&str]) -> Result<(), String> {
        self.0.ran.lock().unwrap().push(format!("detach {cmd} {}", args.join(" ")));
        if !self.0.no_guard.load(Ordering::SeqCst) {
            let id = std::fs::read_to_string(self.0.root.join(DIR).join("pending.json")).ok().and_then(|t| Journal::parse(&t)).map(|j| j.id);
            std::fs::write(self.0.root.join(DIR).join("guard.alive"), id.unwrap_or_default()).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

fn put(root: &Path, path: &str, text: &str) {
    let p = root.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// A router with two settings files, booted 1000 s ago.
fn router(tag: &str) -> (Host, Arc<Fake>) {
    let root = fixture(&format!("safety-{tag}"));
    let _ = std::fs::remove_dir_all(root.join(DIR));
    put(&root, "proc/sys/kernel/random/boot_id", "boot-a\n");
    put(&root, "proc/uptime", "1000.5 1\n");
    put(&root, "etc/config/firewall", "old firewall\n");
    put(&root, "etc/config/dhcp", "old dhcp\n");
    let fake = Arc::new(Fake { root: root.clone(), ..Default::default() });
    (again(&root, &fake), fake)
}

/// The same router seen by another process, or by the agent after a restart.
fn again(root: &Path, fake: &Arc<Fake>) -> Host {
    Host { root: root.into(), wan: "eth0".into(), lan: "br-lan".into(), capture: Arc::new(FakeSource::default()), runner: Box::new(Stand(fake.clone())) }
}

fn edit(file: &str) -> Edit {
    Edit { file: file.into(), before: format!("old {file}\n"), after: format!("new {file}\n") }
}

fn both() -> Vec<Edit> {
    vec![edit("firewall"), edit("dhcp")]
}

fn text(h: &Host, file: &str) -> String {
    std::fs::read_to_string(config_path(h, file)).unwrap()
}

fn uptime(h: &Host, s: u64) {
    put(&h.root, "proc/uptime", &format!("{s}.0 1\n"));
}

fn count(f: &Fake, start: &str) -> usize {
    f.ran.lock().unwrap().iter().filter(|l| l.starts_with(start)).count()
}

fn assert_old(h: &Host) {
    assert_eq!((text(h, "firewall").as_str(), text(h, "dhcp").as_str()), ("old firewall\n", "old dhcp\n"));
    assert_eq!(status(h), None);
}

#[test]
fn applied_and_kept() {
    let (h, f) = router("keep");
    let p = apply(&h, &both(), &["firewall", "dnsmasq"]).unwrap();
    assert_eq!((p.remaining, p.ready, p.id.len()), (WINDOW, true, 32));
    assert_eq!(text(&h, "firewall"), "new firewall\n");
    assert_eq!((count(&f, "/etc/init.d/firewall reload"), count(&f, "/etc/init.d/dnsmasq restart"), count(&f, "detach ")), (1, 1, 1));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(journal_path(&h)).unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert_eq!(apply(&h, &[edit("dhcp")], &[]).unwrap_err(), Error::Busy);
    assert!(h.set_paused("02:4c:ab:00:00:0a", true).unwrap_err().contains("waiting"));
    recover(&h).unwrap();
    assert_eq!(keep(&h, "0".repeat(32).as_str()), Err(Error::Stale));
    keep(&h, &p.id).unwrap();
    uptime(&h, 2000);
    recover(&h).unwrap();
    assert_eq!(text(&h, "dhcp"), "new dhcp\n");
    assert_eq!(status(&h), None);
}

#[test]
fn not_kept_in_time_is_rolled_back() {
    let (h, f) = router("timeout");
    let p = apply(&h, &both(), &["firewall"]).unwrap();
    uptime(&h, 1000 + WINDOW);
    assert_eq!(keep(&h, &p.id), Err(Error::Stale));
    recover(&h).unwrap();
    assert_old(&h);
    assert_eq!(count(&f, "/etc/init.d/firewall reload"), 2);
}

#[test]
fn reverted_on_request() {
    let (h, _f) = router("revert");
    let p = apply(&h, &both(), &["firewall"]).unwrap();
    revert(&h, &p.id).unwrap();
    assert_old(&h);
    assert_eq!(revert(&h, &p.id), Err(Error::Stale));
}

#[test]
fn a_longer_window_survives_a_restart_and_an_old_record_keeps_the_usual_one() {
    let (h, f) = router("window");
    let p = apply_within(&h, &both(), &[], 180).unwrap();
    let h2 = again(&h.root, &f);
    uptime(&h2, 1100);
    resume(&h2);
    assert_eq!(status(&h2).unwrap().remaining, 80);
    keep(&h2, &p.id).unwrap();

    // written by the version before, which did not say how long
    let (h, _) = router("window-old");
    apply(&h, &both(), &[]).unwrap();
    let path = h.root.join(DIR).join("pending.json");
    let mut record: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    record.as_object_mut().unwrap().remove("window");
    std::fs::write(&path, record.to_string()).unwrap();
    assert_eq!(status(&h).unwrap().remaining, WINDOW);
}

#[test]
fn a_restarted_agent_keeps_the_change_until_the_time_is_up() {
    let (h, f) = router("restart");
    let p = apply(&h, &both(), &["firewall"]).unwrap();
    let h2 = again(&h.root, &f);
    uptime(&h2, 1010);
    resume(&h2);
    assert_eq!((status(&h2).unwrap().remaining, count(&f, "detach ")), (20, 2));
    assert_eq!(text(&h2, "firewall"), "new firewall\n");
    keep(&h2, &p.id).unwrap();

    // the same, but nobody keeps it
    let (h, f) = router("restart-late");
    apply(&h, &both(), &[]).unwrap();
    uptime(&h, 1100);
    resume(&again(&h.root, &f));
    assert_old(&h);
}

#[test]
fn a_reboot_rolls_back() {
    let (h, _f) = router("reboot");
    apply(&h, &both(), &[]).unwrap();
    put(&h.root, "proc/sys/kernel/random/boot_id", "boot-b\n");
    resume(&h);
    assert_old(&h);
}

#[test]
fn an_agent_that_died_while_writing_is_rolled_back_at_once() {
    let (h, _f) = router("died");
    apply(&h, &both(), &[]).unwrap();
    // as after the first of the two files
    let mut j = load(&h).unwrap().unwrap();
    j.ready = false;
    save(&h, &j).unwrap();
    put(&h.root, "etc/config/dhcp", "old dhcp\n");
    recover(&h).unwrap();
    assert_old(&h);
}

#[test]
fn a_failure_half_way_puts_everything_back() {
    let (h, f) = router("half");
    *f.fail.lock().unwrap() = "/etc/init.d/dnsmasq".into();
    // firewall reloads, dnsmasq does not, neither on the way back
    let e = apply(&h, &both(), &["firewall", "dnsmasq"]).unwrap_err().to_string();
    assert!(e.contains("dnsmasq"), "{e}");
    assert_eq!((text(&h, "firewall").as_str(), text(&h, "dhcp").as_str()), ("old firewall\n", "old dhcp\n"));
    assert!(status(&h).unwrap().restoring);

    // retried with pauses, three times in all, also by fresh processes
    for s in 1001..1600 {
        uptime(&h, s);
        assert!(recover(&again(&h.root, &f)).is_err());
    }
    assert_eq!(count(&f, "/etc/init.d/dnsmasq"), 1 + ATTEMPTS as usize);
    let p = status(&h).unwrap();
    assert!(p.manual && !p.ready);
    assert_eq!(keep(&h, &p.id), Err(Error::Stale));
    f.fail.lock().unwrap().clear();
    revert(&h, &p.id).unwrap();
    assert_old(&h);
}

#[test]
fn a_file_changed_elsewhere_is_not_written_over() {
    let (h, _f) = router("drift");
    let p = apply(&h, &both(), &[]).unwrap();
    put(&h.root, "etc/config/dhcp", "somebody else\n");
    assert_eq!(dismiss(&h, &p.id), Err(Error::Stale));
    assert_eq!(keep(&h, &p.id), Err(Error::Drift));
    assert_eq!(revert(&h, &p.id), Err(Error::Drift));
    assert_eq!((text(&h, "firewall").as_str(), text(&h, "dhcp").as_str()), ("new firewall\n", "somebody else\n"));
    assert!(status(&h).unwrap().manual);
    dismiss(&h, &p.id).unwrap();
    assert_eq!(status(&h), None);
    assert_eq!(apply(&h, &both(), &[]).unwrap_err(), Error::Drift, "what was read before is old");
}

#[test]
fn without_a_guard_nothing_is_touched() {
    let (h, f) = router("noguard");
    f.no_guard.store(true, Ordering::SeqCst);
    assert!(apply(&h, &both(), &["firewall"]).unwrap_err().to_string().contains("guard"));
    assert_old(&h);
    assert_eq!(count(&f, "/etc/init.d/"), 0);
}

#[test]
fn bad_names_and_files_are_refused() {
    let (h, f) = router("names");
    for name in ["passwd", "../../etc/passwd", "rustylab", "", "firewall/..", "/etc/config/firewall"] {
        assert!(apply(&h, &[Edit { file: name.into(), before: "x".into(), after: "y".into() }], &[]).is_err(), "{name}");
        assert!(stage_uci(&h, name, &[]).is_err(), "{name}");
    }
    assert!(apply(&h, &both(), &["../x"]).is_err());
    assert!(apply(&h, &[edit("dhcp"), edit("dhcp")], &[]).is_err());
    assert!(apply(&h, &[], &[]).is_err());
    assert!(stage_uci(&h, "dhcp", &[("set", "firewall.a=b")]).is_err());
    assert!(stage_uci(&h, "dhcp", &[("import", "dhcp.a=b")]).is_err());
    #[cfg(unix)]
    {
        std::fs::remove_file(config_path(&h, "dhcp")).unwrap();
        std::os::unix::fs::symlink(config_path(&h, "firewall"), config_path(&h, "dhcp")).unwrap();
        assert!(apply(&h, &[edit("dhcp")], &[]).is_err());
    }
    assert_eq!((status(&h), count(&f, "/etc/init.d/")), (None, 0));
    // a journal that somebody else wrote is never acted on
    put(&h.root, "etc/rustylab/safety/pending.json", r#"{"id":"x","files":[{"name":"../passwd"}]}"#);
    assert!(recover(&h).is_err());
    assert!(status(&h).unwrap().manual);
    dismiss(&h, "").unwrap();
}

#[test]
fn staging_leaves_the_live_file_alone() {
    let (h, f) = router("stage");
    let e = stage_uci(&h, "dhcp", &[("set", "dhcp.lan.limit=100")]).unwrap();
    assert_eq!((e.before.as_str(), text(&h, "dhcp").as_str()), ("old dhcp\n", "old dhcp\n"));
    assert_eq!(count(&f, "uci -c "), 2);
    assert!(f.ran.lock().unwrap().iter().all(|l| l.ends_with(" set rustylabstage.lan.limit=100") || l.ends_with(" commit rustylabstage")));
    assert!(!std::fs::read_dir(h.root.join("tmp")).unwrap().flatten().any(|d| d.file_name().to_string_lossy().starts_with("rustylab-stage")));
}

#[test]
fn a_token_is_good_once_for_what_it_was_given() {
    let (t, me, now) = (Tokens::default(), IpAddr::from([127, 0, 0, 1]), Instant::now());
    let get = || t.issue("reboot", "router", me, now).unwrap()["token"].as_str().unwrap().to_string();
    let later = now + Duration::from_secs(1);
    let one = get();
    assert!(t.consume(&one, "reboot", "router", me, later));
    assert!(!t.consume(&one, "reboot", "router", me, later), "used");
    assert!(!t.consume(&get(), "reboot", "other", me, later));
    assert!(!t.consume(&get(), "service-stop", "router", me, later));
    assert!(!t.consume(&get(), "reboot", "router", IpAddr::from([192, 0, 2, 1]), later));
    assert!(!t.consume(&get(), "reboot", "router", me, now), "too soon");
    assert!(!t.consume(&get(), "reboot", "router", me, now + TOKEN_TTL + Duration::from_secs(1)));
    assert!(t.issue("format", "x", me, now).is_err());
    let first = get();
    (0..TOKENS).for_each(|_| {
        get();
    });
    assert!(!t.consume(&first, "reboot", "router", me, later), "pushed out");
}

#[test]
fn over_the_web() {
    let (h, f) = router("web");
    let root = h.root.clone();
    let (addr, sh) = crate::server::start(h, "pw".into(), "127.0.0.1:0").unwrap();
    let send = |path: &str, body: &str, extra: &str| {
        raw(addr, &format!("POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{body}", body.len()))
    };
    let mine = format!("Authorization: {}\r\n", auth("pw"));
    let id = apply(&sh.host, &both(), &[]).unwrap().id;
    let body = format!(r#"{{"id":"{id}"}}"#);
    for path in ["/api/safety/keep", "/api/safety/revert", "/api/confirm"] {
        assert!(send(path, &body, "").starts_with("HTTP/1.1 401"), "{path}");
        assert!(send(path, &body, &format!("{mine}Origin: http://example.com\r\n")).starts_with("HTTP/1.1 403"), "{path}");
    }
    let got = raw(addr, &format!("GET /api/safety HTTP/1.1\r\nHost: {addr}\r\n{mine}\r\n"));
    assert!(got.contains(&id) && got.contains("\"pending\":true"), "{got}");
    assert!(send("/api/confirm", r#"{"op":"reboot","target":"router"}"#, &mine).contains("\"token\""));
    assert!(send("/api/safety/revert", &body, &mine).contains("\"ok\":true"));
    assert_eq!(std::fs::read_to_string(root.join("etc/config/dhcp")).unwrap(), "old dhcp\n");
    assert!(send("/api/safety/keep", &body, &mine).starts_with("HTTP/1.1 400"));
    assert_eq!(count(&f, "detach "), 1);
}

/// The guard's loop itself: it reports, waits, and ends once the change is taken back.
#[test]
fn the_guard_rolls_back_and_ends() {
    let (h, f) = router("guard");
    let p = apply(&h, &both(), &[]).unwrap();
    let watcher = again(&h.root, &f);
    let running = std::thread::spawn(move || guard(&watcher, Duration::from_millis(20)));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(status(&h).unwrap().id, p.id);
    uptime(&h, 1500);
    running.join().unwrap().unwrap();
    assert_old(&h);
}

/// Stuck changes are looked at every few seconds: that must not wear the flash.
#[cfg(unix)]
#[test]
fn a_stuck_change_is_not_written_again_and_can_be_dismissed() {
    use std::os::unix::fs::MetadataExt;
    let inode = |h: &Host| std::fs::metadata(journal_path(h)).unwrap().ino();
    let still = |h: &Host| {
        let before = inode(h);
        for _ in 0..3 {
            assert!(recover(h).is_err());
        }
        assert_eq!(inode(h), before);
    };

    let (h, f) = router("stuck");
    *f.fail.lock().unwrap() = "/etc/init.d/".into();
    apply(&h, &both(), &["network"]).unwrap_err();
    still(&h); // waiting for the next try
    for s in [1100, 1300] {
        uptime(&h, s);
        assert!(recover(&h).is_err());
    }
    assert!(status(&h).unwrap().manual);
    still(&h);

    // a file that is gone counts as changed elsewhere
    let (h, _f) = router("gone");
    let p = apply(&h, &both(), &[]).unwrap();
    std::fs::remove_file(config_path(&h, "dhcp")).unwrap();
    assert_eq!(revert(&h, &p.id), Err(Error::Drift));
    uptime(&h, 1100);
    still(&h);
    assert!(status(&h).unwrap().manual);
    dismiss(&h, &p.id).unwrap();
}

/// Nikki's file lies outside `/etc/config` and gets the same care.
#[test]
fn nikkis_file_is_applied_and_taken_back_like_the_others() {
    let (h, f) = router("mixin");
    put(&h.root, "etc/nikki/mixin.yaml", "old mixin\n");
    let change = Edit { file: MIXIN.into(), before: "old mixin\n".into(), after: "new mixin\n".into() };
    let pending = apply(&h, &[change], &["nikki"]).unwrap();
    assert_eq!(std::fs::read_to_string(h.root.join("etc/nikki/mixin.yaml")).unwrap(), "new mixin\n");
    assert_eq!(count(&f, "/etc/init.d/nikki restart"), 1);
    // not a uci file: nothing is asked about unsaved changes of it
    assert_eq!(count(&f, "uci changes"), 0);
    // the guard takes it back when nobody keeps it
    uptime(&h, 1100);
    recover(&h).unwrap();
    assert_eq!(current(&h, MIXIN).unwrap(), "old mixin\n");
    assert!(status(&h).is_none(), "{pending:?}");
    assert_eq!(count(&f, "/etc/init.d/nikki restart"), 2);
}
