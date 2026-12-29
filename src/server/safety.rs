//! Safe changes of the router's network settings: back up, apply, wait to be kept, else roll back.
//! see `NOTICE.md`.
//!
//! **Every change of network settings by the agent goes through [`apply`].**
//!
//! ```ignore
//! let edit = safety::stage_uci(&sh.host, "firewall", &[("set", "firewall.lan.input=ACCEPT")])?;
//! let pending = safety::apply(&sh.host, &[edit], &["firewall"])?; // pending.id, pending.remaining
//! ```
//!
//! The user then has [`WINDOW`] seconds to [`keep`] the change (`POST /api/safety/keep`), or it is
//! taken back; [`revert`] takes it back at once. `GET /api/safety` tells what is pending, and every
//! successful POST answer carries `"pending"` while something is.
//!
//! What protects it:
//! * A journal (`/etc/rustylab/safety/pending.json`, mode 600) holds the old and the new bytes of
//!   every file before the first of them is written. One change can be pending at a time.
//! * A guard (`rustylab-os --guard`, a process of its own) has to report itself before any file is
//!   touched. It rolls back when the time is up, or at once when the agent died in the middle of
//!   writing. The agent does the same at its start and every few seconds; the init script starts
//!   a guard after a reboot, also when the agent itself cannot start.
//! * A restart of the router (another boot id) takes back whatever was not kept.
//! * A file that was changed by someone else in the meantime is never written over.
//! * A reload that fails while rolling back is tried three times; then the state is `manual`.
//!
//! Only the files of [`FILES`] can be changed, only the services of [`SERVICES`] reloaded.
//! Time is the router's uptime, so a changed clock cannot stretch the window.
//!
//! [`Tokens`] are the one-time confirmation tokens (`POST /api/confirm`) for dangerous operations.
//! A route that wants one calls `sh.api.tokens.consume(token, op, target, from)`.

// no route changes settings through this yet; the feature slices will
#![cfg_attr(not(test), allow(dead_code))]

use super::host::{config_lock, log_line, parse_uptime, Host};
use serde_json::{json, Value};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Time to keep a change, in seconds.
pub const WINDOW: u64 = 30;
/// Longest time a change may ask for.
const WINDOW_MAX: u64 = 600;
/// Reloads tried while rolling back, and the waits after the first two.
const ATTEMPTS: u64 = 3;
const DELAYS: [u64; 3] = [30, 120, 0];
const MAX_FILE: usize = 512 << 10;
const DIR: &str = "etc/rustylab/safety";
/// Longest wait for the guard to report itself, and for another holder of the journal.
const GUARD_WAIT: Duration = Duration::from_secs(5);
const LOCK_WAIT: Duration = Duration::from_secs(2);
const RELOAD_TIME: Duration = Duration::from_secs(60);

/// The files below `/etc/config` a change may touch.
pub const FILES: &[&str] = &["network", "wireless", "dhcp", "firewall", "system", "sqm", "upnpd", "samba4", "ddns", MIXIN];
/// Nikki's own settings: not a `uci` file, it lies outside `/etc/config`.
pub const MIXIN: &str = "nikki-mixin";
/// The init scripts a change may reload.
pub const SERVICES: &[&str] = &["network", "dnsmasq", "odhcpd", "firewall", "system", "sqm", "miniupnpd", "samba4", "ddns", "nikki"];

/// One file of a change: what it holds now, and what it shall hold.
pub struct Edit {
    pub file: String,
    pub before: String,
    pub after: String,
}

/// The change that waits to be kept.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    /// Empty when the journal cannot be read.
    pub id: String,
    pub files: Vec<String>,
    /// Seconds left to keep it; 0 once it is being taken back.
    pub remaining: u64,
    pub ready: bool,
    pub restoring: bool,
    /// Needs a person: the roll back gave up, or someone else changed a file.
    pub manual: bool,
    pub drift: bool,
}

impl Pending {
    pub fn json(&self) -> Value {
        json!({"pending": true, "id": self.id, "files": self.files, "remaining": self.remaining, "ready": self.ready,
            "restoring": self.restoring, "manual": self.manual, "drift": self.drift})
    }
}

#[derive(Debug, PartialEq)]
pub enum Error {
    Busy,
    Drift,
    Stale,
    Manual,
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Error::Busy => "a network change is waiting to be kept or reverted",
            Error::Drift => "the settings were changed elsewhere, nothing was written over them",
            Error::Stale => "this change is over or not ready yet",
            Error::Manual => "the old settings are back, but the services have to be checked by hand",
            Error::Other(e) => e,
        })
    }
}

impl From<Error> for String {
    fn from(e: Error) -> String {
        e.to_string()
    }
}

fn other(what: &str) -> impl Fn(std::io::Error) -> Error + '_ {
    move |e| Error::Other(format!("cannot {what}: {e}"))
}

// ---- journal

struct Saved {
    name: String,
    old: String,
    new: String,
    mode: u32,
}

struct Journal {
    id: String,
    boot: String,
    deadline: u64,
    /// Seconds this change may wait to be kept.
    window: u64,
    files: Vec<Saved>,
    services: Vec<String>,
    /// All files are written. Before that, a dead applier means: take it back at once.
    ready: bool,
    restoring: bool,
    drift: bool,
    attempts: u64,
    retry_boot: String,
    retry_after: u64,
}

impl Journal {
    fn json(&self) -> Value {
        let files: Vec<Value> = self.files.iter().map(|f| json!({"name": f.name, "old": f.old, "new": f.new, "mode": f.mode})).collect();
        json!({"id": self.id, "boot": self.boot, "deadline": self.deadline, "window": self.window, "files": files, "services": self.services,
            "ready": self.ready, "restoring": self.restoring, "drift": self.drift, "attempts": self.attempts,
            "retry_boot": self.retry_boot, "retry_after": self.retry_after})
    }

    /// `None` for anything that is not exactly what we write: names are checked again here.
    fn parse(text: &str) -> Option<Journal> {
        let v: Value = serde_json::from_str(text).ok()?;
        let s = |v: &Value| v.as_str().map(str::to_string);
        let files = v["files"].as_array()?.iter().map(|f| {
            let name = s(&f["name"]).filter(|n| FILES.contains(&n.as_str()))?;
            let mode = u32::try_from(f["mode"].as_u64()?).ok().filter(|m| *m <= 0o777 && m & 0o600 == 0o600)?;
            let old = s(&f["old"]).filter(|t| !t.is_empty() && t.len() <= MAX_FILE)?;
            Some(Saved { name, old, new: s(&f["new"])?, mode })
        });
        let services = v["services"].as_array()?.iter().map(|x| s(x).filter(|n| SERVICES.contains(&n.as_str())));
        Some(Journal {
            id: s(&v["id"]).filter(|i| i.len() == 32)?,
            boot: s(&v["boot"])?,
            deadline: v["deadline"].as_u64()?,
            // a record written before there was one
            window: match &v["window"] {
                Value::Null => WINDOW,
                w => w.as_u64().filter(|w| (1..=WINDOW_MAX).contains(w))?,
            },
            files: files.collect::<Option<Vec<_>>>().filter(|f| !f.is_empty())?,
            services: services.collect::<Option<Vec<_>>>()?,
            ready: v["ready"].as_bool()?,
            restoring: v["restoring"].as_bool()?,
            drift: v["drift"].as_bool()?,
            attempts: v["attempts"].as_u64()?,
            retry_boot: s(&v["retry_boot"])?,
            retry_after: v["retry_after"].as_u64()?,
        })
    }

    fn remaining(&self, clock: &Clock) -> u64 {
        if self.restoring || clock.boot.is_empty() || self.boot != clock.boot || clock.now == 0 {
            return 0;
        }
        self.deadline.checked_sub(clock.now).filter(|left| *left <= self.window).unwrap_or(0)
    }

    fn pending(&self, clock: &Clock) -> Pending {
        let remaining = self.remaining(clock);
        Pending {
            id: self.id.clone(),
            files: self.files.iter().map(|f| f.name.clone()).collect(),
            remaining,
            ready: self.ready && remaining > 0,
            restoring: self.restoring,
            manual: self.drift || self.attempts >= ATTEMPTS,
            drift: self.drift,
        }
    }
}

struct Clock {
    boot: String,
    now: u64,
}

fn clock(host: &Host) -> Clock {
    let boot = host.read("/proc/sys/kernel/random/boot_id").unwrap_or_default().trim().to_string();
    Clock { boot, now: host.read("/proc/uptime").and_then(|t| parse_uptime(&t)).unwrap_or(0) }
}

fn dir(host: &Host) -> PathBuf {
    host.root.join(DIR)
}

fn journal_path(host: &Host) -> PathBuf {
    dir(host).join("pending.json")
}

fn config_path(host: &Host, name: &str) -> PathBuf {
    if name == MIXIN {
        return host.root.join("etc/nikki/mixin.yaml");
    }
    host.root.join("etc/config").join(name)
}

fn exists(host: &Host) -> bool {
    !matches!(std::fs::symlink_metadata(journal_path(host)), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// `Ok(None)`: nothing is pending. `Err`: there is a journal that cannot be used.
fn load(host: &Host) -> Result<Option<Journal>, Error> {
    match std::fs::read_to_string(journal_path(host)) {
        Ok(text) => Journal::parse(&text).map(Some).ok_or_else(|| Error::Other("the recovery record is damaged".into())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(other("read the recovery record")(e)),
    }
}

fn make_dir(host: &Host) -> Result<(), Error> {
    let d = dir(host);
    std::fs::create_dir_all(&d).map_err(other("make the recovery folder"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).map_err(other("protect the recovery folder"))?;
    }
    Ok(())
}

/// Writes beside and renames, both on the disk before it returns. The name of the copy starts
/// with a dot, so that `uci` does not take it for a configuration.
fn replace(path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    let (folder, name) = (path.parent().unwrap_or(Path::new(".")), path.file_name().unwrap_or_default().to_string_lossy());
    let beside = folder.join(format!(".{name}.rustylab"));
    let _ = std::fs::remove_file(&beside);
    let mut open = OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, mode);
    let mut f = open.open(&beside)?;
    #[cfg(unix)]
    f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&beside, path)?;
    sync_folder(folder)
}

fn sync_folder(folder: &Path) -> std::io::Result<()> {
    if cfg!(unix) {
        File::open(folder)?.sync_all()?;
    }
    Ok(())
}

fn save(host: &Host, j: &Journal) -> Result<(), Error> {
    replace(&journal_path(host), j.json().to_string().as_bytes(), 0o600).map_err(other("write the recovery record"))
}

fn clear(host: &Host) -> Result<(), Error> {
    std::fs::remove_file(journal_path(host)).and_then(|()| sync_folder(&dir(host))).map_err(other("remove the recovery record"))
}

/// Keeps other processes (the guard, the agent) off the journal and the files.
fn lock(host: &Host) -> Result<File, Error> {
    make_dir(host)?;
    let f = OpenOptions::new().create(true).truncate(false).write(true).open(dir(host).join("lock")).map_err(other("open the lock"))?;
    let until = Instant::now() + LOCK_WAIT;
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(f),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            Err(std::fs::TryLockError::WouldBlock) => return Err(Error::Busy),
            Err(std::fs::TryLockError::Error(e)) => return Err(other("lock")(e)),
        }
    }
}

fn random_id() -> Result<String, Error> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| Error::Other(format!("no random numbers: {e}")))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// What a file holds now, for an [`Edit`] that is not made with [`stage_uci`].
pub fn current(host: &Host, name: &str) -> Result<String, Error> {
    read_config(host, name).map(|(text, _)| text)
}

fn read_config(host: &Host, name: &str) -> Result<(String, u32), Error> {
    let path = config_path(host, name);
    let bad = || Error::Other(format!("/etc/config/{name} is not a usable configuration file"));
    let info = std::fs::symlink_metadata(&path).map_err(|_| bad())?;
    #[cfg(unix)]
    let mode = std::os::unix::fs::PermissionsExt::mode(&info.permissions()) & 0o777;
    #[cfg(not(unix))]
    let mode = 0o600;
    if !info.is_file() || info.len() == 0 || info.len() > MAX_FILE as u64 || mode & 0o600 != 0o600 {
        return Err(bad());
    }
    Ok((std::fs::read_to_string(&path).map_err(|_| bad())?, mode))
}

fn reload(host: &Host, services: &[String]) -> Result<(), Error> {
    for s in services {
        let verb = if ["dnsmasq", "odhcpd", "sqm", "miniupnpd", "nikki"].contains(&s.as_str()) { "restart" } else { "reload" };
        host.runner.run_limited(&format!("/etc/init.d/{s}"), &[verb], RELOAD_TIME, 1 << 20).map_err(|_| Error::Other(format!("the service {s} did not restart")))?;
    }
    Ok(())
}

// ---- the change

/// What is waiting, if anything. A damaged journal is shown as one that needs a person.
pub fn status(host: &Host) -> Option<Pending> {
    match load(host) {
        Ok(j) => j.map(|j| j.pending(&clock(host))),
        Err(_) => Some(Pending { id: String::new(), files: Vec::new(), remaining: 0, ready: false, restoring: false, manual: true, drift: false }),
    }
}

/// `Err` while a change is pending. For whatever else writes settings: hold `config_lock` first.
pub fn check_free(host: &Host) -> Result<(), String> {
    if exists(host) {
        return Err(Error::Busy.into());
    }
    Ok(())
}

/// The new bytes of one file: `uci` works on a private copy, the live file is not touched.
/// Commands are `set`, `add_list`, `del_list` or `delete` with their argument.
pub fn stage_uci(host: &Host, file: &str, commands: &[(&str, &str)]) -> Result<Edit, String> {
    if !FILES.contains(&file) {
        return Err(format!("{file} cannot be changed from here"));
    }
    let prefix = format!("{file}.");
    if commands.iter().any(|(op, arg)| !["set", "add_list", "del_list", "delete"].contains(op) || !arg.starts_with(&prefix) || arg.contains(['\n', '\r', '\0'])) {
        return Err("bad settings change".into());
    }
    let (before, _) = read_config(host, file)?;
    // a name of our own: under the live one `uci` would mix in unsaved changes of others
    const COPY: &str = "rustylabstage";
    let stage = host.root.join("tmp").join(format!("rustylab-stage-{}", random_id()?));
    let result = staged(host, &stage, COPY, file, &before, commands);
    let _ = std::fs::remove_dir_all(&stage);
    Ok(Edit { file: file.into(), after: result?, before })
}

fn staged(host: &Host, stage: &Path, copy_name: &str, file: &str, before: &str, commands: &[(&str, &str)]) -> Result<String, Error> {
    let (conf, delta) = (stage.join("conf"), stage.join("delta"));
    for d in [&conf, &delta] {
        std::fs::create_dir_all(d).map_err(other("make a work folder"))?;
    }
    #[cfg(unix)]
    std::fs::set_permissions(stage, std::os::unix::fs::PermissionsExt::from_mode(0o700)).map_err(other("protect the work folder"))?;
    let copy = conf.join(copy_name);
    replace(&copy, before.as_bytes(), 0o600).map_err(other("copy the settings"))?;
    let (c, t) = (conf.to_string_lossy(), delta.to_string_lossy());
    let renamed = commands.iter().map(|(op, arg)| (*op, format!("{copy_name}{}", arg.strip_prefix(file).unwrap_or(arg))));
    for (op, arg) in renamed.chain([("commit", copy_name.to_string())]) {
        host.runner.run("uci", &["-c", &c, "-t", &t, op, &arg]).map_err(|_| Error::Other(format!("uci did not take the change of {file}")))?;
    }
    std::fs::read_to_string(&copy).map_err(other("read the new settings"))
}

/// Starts the guard and waits until it says that it watches the change `id`.
fn start_guard(host: &Host, id: &str) -> Result<(), Error> {
    let alive = dir(host).join("guard.alive");
    let _ = std::fs::remove_file(&alive);
    spawn_guard(host)?;
    let until = Instant::now() + GUARD_WAIT;
    while std::fs::read_to_string(&alive).ok().as_deref() != Some(id) {
        if Instant::now() > until {
            return Err(Error::Other("the guard did not start, nothing was changed".into()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn spawn_guard(host: &Host) -> Result<(), Error> {
    let exe = std::env::current_exe().map_err(other("find this program"))?;
    let (exe, root) = (exe.to_string_lossy(), host.root.to_string_lossy());
    host.runner.detach(&exe, &["--guard", "--root", &root]).map_err(Error::Other)
}

/// Backs up, writes and reloads. On success the change waits [`WINDOW`] seconds for [`keep`];
/// on any failure the old files are put back before this returns.
pub fn apply(host: &Host, edits: &[Edit], services: &[&str]) -> Result<Pending, Error> {
    apply_within(host, edits, services, WINDOW)
}

/// [`apply`] with more time to keep the change, for one after which the user has to find the
/// router again (another address, another Wi-Fi).
pub fn apply_within(host: &Host, edits: &[Edit], services: &[&str], window: u64) -> Result<Pending, Error> {
    let window = window.clamp(1, WINDOW_MAX);
    let bad = |what: String| Err(Error::Other(what));
    if edits.is_empty() {
        return bad("nothing to change".into());
    }
    for (i, e) in edits.iter().enumerate() {
        if !FILES.contains(&e.file.as_str()) || edits.iter().take(i).any(|o| o.file == e.file) {
            return bad(format!("{} cannot be changed from here", e.file));
        }
        if e.after.is_empty() || e.after.len() > MAX_FILE {
            return bad(format!("the new {} is empty or too large", e.file));
        }
    }
    if let Some(s) = services.iter().find(|s| !SERVICES.contains(s)) {
        return bad(format!("{s} cannot be reloaded from here"));
    }
    let _config = config_lock();
    let _lock = lock(host)?;
    check_free(host).map_err(|_| Error::Busy)?;
    let now = clock(host);
    if now.boot.is_empty() || now.now == 0 {
        return bad("safe changes need the uptime and boot id of Linux".into());
    }
    let mut files = Vec::new();
    for e in edits {
        // half-made changes of someone else would be committed along with ours, or undone
        if e.file != MIXIN && !host.runner.run("uci", &["changes", &e.file]).map_err(Error::Other)?.trim().is_empty() {
            return bad(format!("there are unsaved changes of {}", e.file));
        }
        let (live, mode) = read_config(host, &e.file)?;
        if live != e.before {
            return Err(Error::Drift);
        }
        files.push(Saved { name: e.file.clone(), old: live, new: e.after.clone(), mode });
    }
    let mut j = Journal {
        id: random_id()?,
        boot: now.boot,
        deadline: now.now + window,
        window,
        files,
        services: services.iter().map(|s| s.to_string()).collect(),
        ready: false,
        restoring: false,
        drift: false,
        attempts: 0,
        retry_boot: String::new(),
        retry_after: 0,
    };
    save(host, &j)?;
    if let Err(e) = start_guard(host, &j.id) {
        clear(host)?;
        return Err(e);
    }
    if let Err(e) = change(host, &mut j) {
        let back = match restore(host, &mut j, true) {
            Ok(()) => "the old settings are back".to_string(),
            Err(why) => why.to_string(),
        };
        return bad(format!("{e}; {back}"));
    }
    Ok(j.pending(&clock(host)))
}

fn change(host: &Host, j: &mut Journal) -> Result<(), Error> {
    for f in &j.files {
        replace(&config_path(host, &f.name), f.new.as_bytes(), f.mode).map_err(other("write the settings"))?;
    }
    // before the reload: a new address of the router restarts the agent in the middle of it,
    // and the change must still be there to be kept
    j.ready = true;
    j.deadline = clock(host).now + j.window;
    save(host, j)?;
    reload(host, &j.services)?;
    j.deadline = clock(host).now + j.window;
    save(host, j)
}

/// Puts the old files back and reloads. The caller holds both locks. `asked`: not a retry of
/// our own, so it neither waits nor gives up.
fn restore(host: &Host, j: &mut Journal, asked: bool) -> Result<(), Error> {
    let now = clock(host);
    // all files first: with one changed elsewhere, or unreadable, none is touched.
    // The journal is written only when its state changes: this runs every few seconds.
    let ours = j.files.iter().all(|f| read_config(host, &f.name).is_ok_and(|(live, _)| live == f.old || live == f.new));
    if !ours {
        if !j.drift {
            j.drift = true;
            save(host, j)?;
        }
        return Err(Error::Drift);
    }
    if j.drift || !j.restoring {
        j.drift = false;
        j.restoring = true;
        save(host, j)?;
    }
    for f in &j.files {
        if read_config(host, &f.name)?.0 != f.old {
            replace(&config_path(host, &f.name), f.old.as_bytes(), f.mode).map_err(other("write the old settings"))?;
        }
    }
    if !asked {
        if j.attempts >= ATTEMPTS {
            return Err(Error::Manual);
        }
        if j.attempts > 0 && j.retry_boot == now.boot && now.now < j.retry_after {
            return Err(Error::Busy);
        }
    }
    // counted on the disk before the reload: a killed process must not start the count again
    j.retry_after = now.now + DELAYS.get(j.attempts as usize).copied().unwrap_or(0);
    j.retry_boot = now.boot;
    j.attempts += 1;
    save(host, j)?;
    reload(host, &j.services)?;
    clear(host)
}

/// The journal of the change `id`, with both locks held by the caller.
fn mine(host: &Host, id: &str) -> Result<Journal, Error> {
    load(host)?.filter(|j| j.id == id).ok_or(Error::Stale)
}

/// The user keeps the change.
pub fn keep(host: &Host, id: &str) -> Result<(), Error> {
    let _lock = lock(host)?;
    let j = mine(host, id)?;
    if !j.ready || j.remaining(&clock(host)) == 0 {
        return Err(Error::Stale);
    }
    for f in &j.files {
        if read_config(host, &f.name)?.0 != f.new {
            return Err(Error::Drift);
        }
    }
    clear(host)
}

/// The user takes the change back.
pub fn revert(host: &Host, id: &str) -> Result<(), Error> {
    let _config = config_lock();
    let _lock = lock(host)?;
    let mut j = mine(host, id)?;
    restore(host, &mut j, true)
}

/// Forgets a change that needs a person, and leaves the files as they are.
pub fn dismiss(host: &Host, id: &str) -> Result<(), Error> {
    let _lock = lock(host)?;
    let stuck = status(host).is_some_and(|p| p.manual && p.id == id);
    if !stuck {
        return Err(Error::Stale);
    }
    clear(host)
}

/// Takes the change back when it is due: time up, router restarted, or the one who was writing
/// it died. Does nothing otherwise, so it can be called at any time.
pub fn recover(host: &Host) -> Result<(), Error> {
    let due = |j: &Journal| !j.ready || j.remaining(&clock(host)) == 0;
    if !load(host)?.is_some_and(|j| due(&j)) {
        return Ok(());
    }
    let _config = config_lock();
    // whoever is applying holds this, so a journal that is not ready here was left behind
    let _lock = lock(host)?;
    match load(host)? {
        Some(mut j) if due(&j) => restore(host, &mut j, false),
        _ => Ok(()),
    }
}

/// At the start of the agent: what is due is taken back, what is not gets a guard again.
pub fn resume(host: &Host) {
    if !exists(host) {
        return;
    }
    if let Err(e) = recover(host) {
        log_line(&format!("network recovery: {e}"));
    }
    if status(host).is_some_and(|p| !p.manual) {
        if let Err(e) = spawn_guard(host) {
            log_line(&format!("network recovery: {e}"));
        }
    }
}

/// The guard's whole work: watch until nothing is pending, or a person is needed.
pub fn guard(host: &Host, tick: Duration) -> Result<(), Error> {
    make_dir(host)?;
    let f = OpenOptions::new().create(true).truncate(false).write(true).open(dir(host).join("guard.lock")).map_err(other("open the lock"))?;
    // waits, not gives up: the guard before may be on its way out
    f.lock().map_err(other("lock"))?;
    let (mut said, mut shown) = (String::new(), None);
    loop {
        let Some(p) = status(host) else { return Ok(()) };
        if shown.as_ref() != Some(&p.id) {
            match replace(&dir(host).join("guard.alive"), p.id.as_bytes(), 0o600) {
                Ok(()) => shown = Some(p.id),
                Err(e) => log_line(&format!("network recovery: {e}")),
            }
        }
        let problem = recover(host).err().filter(|e| *e != Error::Busy).map(|e| e.to_string()).unwrap_or_default();
        if problem != said && !problem.is_empty() {
            log_line(&format!("network recovery: {problem}"));
        }
        said = problem;
        if status(host).is_some_and(|p| p.manual) {
            return Ok(());
        }
        std::thread::sleep(tick);
    }
}

// ---- one-time confirmation tokens

const TOKEN_TTL: Duration = Duration::from_secs(60);
/// A token used sooner than this was not confirmed by a person.
const TOKEN_MIN_AGE: Duration = Duration::from_millis(400);
const TOKENS: usize = 16;
const OPS: [&str; 21] = [
    "client.restrict", "client.clear", "zone.change",
    "docker.stop", "docker.restart", "capture.start", "storage.scan", "snapshot.restore", "dns.rewrite", "samba.write", "cron.write",
    "port-forward", "reboot", "service-stop", "wan-reconnect", "nikki-op", "proxy-mode", "drive-delete", "config.apply", "upnp-revoke", "adblock",
];

struct Token {
    token: String,
    op: String,
    target: String,
    client: IpAddr,
    issued: Instant,
}

/// Tokens that are good once, for one operation on one target, for the address that asked.
#[derive(Default)]
pub struct Tokens(Mutex<Vec<Token>>);

impl Tokens {
    fn list(&self) -> MutexGuard<'_, Vec<Token>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn issue(&self, op: &str, target: &str, client: IpAddr, now: Instant) -> Result<Value, String> {
        if !OPS.contains(&op) || target.is_empty() || target.len() > 300 {
            return Err("unknown operation".into());
        }
        let token = random_id()?;
        let mut list = self.list();
        list.retain(|t| now.saturating_duration_since(t.issued) <= TOKEN_TTL);
        if list.len() >= TOKENS {
            list.remove(0);
        }
        list.push(Token { token: token.clone(), op: op.into(), target: target.into(), client, issued: now });
        Ok(json!({"ok": true, "token": token, "op": op, "target": target,
            "notBeforeMs": TOKEN_MIN_AGE.as_millis() as u64, "expiresIn": TOKEN_TTL.as_secs()}))
    }

    /// Uses the token up, also when it does not fit.
    pub fn consume(&self, token: &str, op: &str, target: &str, client: IpAddr, now: Instant) -> bool {
        let mut list = self.list();
        let Some(i) = list.iter().position(|t| t.token == token) else { return false };
        let t = list.remove(i);
        let age = now.saturating_duration_since(t.issued);
        t.op == op && t.target == target && t.client == client && age >= TOKEN_MIN_AGE && age <= TOKEN_TTL
    }
}

#[cfg(all(test, unix))]
mod tests;
