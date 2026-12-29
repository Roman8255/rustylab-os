//! What the window app remembers between starts: one small JSON file in the user's config folder.
//!
//! Only what the user changed is written, one value at a time. Start options and `RUSTYLAB_*`
//! variables therefore never end up in the file. Passwords are never written.
use crate::clock::Instant;
use crate::pages::traffic::{CAPTURE_TIMES, KEEP};
use crate::{connect, i18n, State};
use serde_json::{json, Map, Value};
use std::ffi::OsString;
#[cfg(not(target_arch = "wasm32"))]
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const FILE: &str = "settings.json";
const VERSION: u64 = 1;
/// A larger file is not ours.
const MAX_BYTES: u64 = 1 << 20;
/// Typing in a field must not write the file with every letter. A browser gets no word before its
/// tab is closed, and writing there costs next to nothing, so it saves at once.
const WAIT: Duration = if cfg!(target_arch = "wasm32") { Duration::ZERO } else { Duration::from_secs(1) };
/// Where the file's content is kept in a browser.
#[cfg(target_arch = "wasm32")]
pub const BROWSER_KEY: &str = "rustylab-settings";
/// What means something in a browser. Nothing else is saved there or taken from there.
const IN_A_BROWSER: [&str; 10] = ["traffic_keep", "traffic_keep_value", "traffic_capture_minutes", "theme", "language", "gateway_name", "menu_open", "notify_new_device", "notify_wan", "notify_container"];
const THEMES: [&str; 3] = ["system", "light", "dark"];
const NOTIFY: [&str; 3] = ["new_device", "wan", "container"];

/// Where the file belongs on this system. `os` is `std::env::consts::OS`.
pub fn path(os: &str, env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let dir = |name: &str| env(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let folder = match os {
        "macos" => dir("HOME")?.join("Library/Application Support/RustyLab OS"),
        "windows" => dir("APPDATA")?.join("RustyLab OS"),
        // a relative path in this variable is to be ignored, says the XDG standard
        _ => dir("XDG_CONFIG_HOME").filter(|d| d.to_string_lossy().starts_with('/')).or_else(|| Some(dir("HOME")?.join(".config")))?.join("rustylab-os"),
    };
    Some(folder.join(FILE))
}

/// The address without a sign-in: `http://root:secret@192.0.2.1` holds a password.
pub(crate) fn without_password(address: &str) -> String {
    let (scheme, rest) = address.split_once("://").map_or(("", address), |(s, r)| (s, r));
    let rest = rest.rsplit_once('@').map_or(rest, |(_, host)| host);
    // still being typed, `root:secret` looks like a host and a port
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let rest = match host.split_once(':') {
        Some((name, port)) if !host.starts_with('[') && !port.contains(':') && !port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => rest,
    };
    if scheme.is_empty() { rest.into() } else { format!("{scheme}://{rest}") }
}

/// Name of a router kind in the file; `State::rt_kind` is its place in the selector.
fn kind_name(i: usize) -> &'static str {
    match i {
        0 => "auto",
        1 => "openwrt",
        _ => connect::Kind::ALL[(i - 2).min(connect::Kind::ALL.len() - 1)].id(),
    }
}

/// Everything worth remembering, as it is now.
fn values(st: &State) -> Map<String, Value> {
    let mut m = Map::new();
    let mut put = |key: &str, v: Value| { m.insert(key.into(), v); };
    put("theme", json!(THEMES[st.theme_pref.min(2)]));
    put("language", json!(i18n::LANGS[st.lang.min(i18n::LANGS.len() - 1)].code));
    put("router_kind", json!(kind_name(st.rt_kind)));
    put("openwrt_address", json!(without_password(&st.ow_url)));
    put("openwrt_user", json!(st.ow_user));
    put("openwrt_wan_device", json!(st.ow_dev));
    put("agent_address", json!(without_password(&st.agent_url)));
    put("router_address", json!(without_password(&st.rt_host)));
    put("router_user", json!(st.rt_user));
    put("gateway_name", json!(st.gw_name));
    put("menu_open", json!(st.rail_open));
    put("sample_data", json!(st.sample));
    put("remember_password", json!(st.remember));
    put("connect_at_start", json!(st.reconnect));
    put("traffic_keep", json!(KEEP[st.traffic.keep_kind.min(KEEP.len() - 1)].0));
    put("traffic_keep_value", json!(st.traffic.keep_value));
    put("traffic_capture_minutes", json!(CAPTURE_TIMES[st.traffic.capture_time.min(CAPTURE_TIMES.len() - 1)].0));
    for (name, on) in NOTIFY.iter().zip(st.notify) { put(&format!("notify_{name}"), json!(on)); }
    if st.web { m.retain(|k, _| IN_A_BROWSER.contains(&k.as_str())); }
    m
}

/// Takes over every value that makes sense; the others keep what they were.
fn apply(m: &Map<String, Value>, st: &mut State) {
    let web = st.web;
    let m: Map<String, Value> = m.iter().filter(|(k, _)| !web || IN_A_BROWSER.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    let text = |key: &str| m.get(key).and_then(Value::as_str);
    let choice = |key: &str, pick: &dyn Fn(&str) -> Option<usize>, to: &mut usize| if let Some(i) = text(key).and_then(pick) { *to = i; };
    choice("theme", &|v| THEMES.iter().position(|t| *t == v), &mut st.theme_pref);
    choice("language", &|v| i18n::LANGS.iter().position(|l| l.code == v), &mut st.lang);
    choice("router_kind", &|v| (0..connect::Kind::ALL.len() + 2).find(|i| kind_name(*i) == v), &mut st.rt_kind);
    for (key, to) in [
        ("openwrt_address", &mut st.ow_url), ("openwrt_user", &mut st.ow_user), ("openwrt_wan_device", &mut st.ow_dev),
        ("agent_address", &mut st.agent_url),
        ("router_address", &mut st.rt_host), ("router_user", &mut st.rt_user), ("gateway_name", &mut st.gw_name),
    ] {
        if let Some(v) = text(key) { *to = v.into(); }
    }
    let switch = |key: &str, to: &mut bool| if let Some(v) = m.get(key).and_then(Value::as_bool) { *to = v; };
    switch("menu_open", &mut st.rail_open);
    switch("sample_data", &mut st.sample);
    switch("remember_password", &mut st.remember);
    switch("connect_at_start", &mut st.reconnect);
    choice("traffic_keep", &|v| KEEP.iter().position(|k| k.0 == v), &mut st.traffic.keep_kind);
    if let Some(n) = m.get("traffic_keep_value").and_then(Value::as_u64) { st.traffic.keep_value = n; }
    if let Some(i) = m.get("traffic_capture_minutes").and_then(Value::as_u64).and_then(|n| CAPTURE_TIMES.iter().position(|c| u64::from(c.0) == n)) { st.traffic.capture_time = i; }
    for (name, to) in NOTIFY.iter().zip(&mut st.notify) { switch(&format!("notify_{name}"), to); }
}

/// The file's content; nothing when it is missing or damaged.
#[cfg(not(target_arch = "wasm32"))]
fn read(path: &Path) -> Map<String, Value> {
    let mut bytes = Vec::new();
    let ok = std::fs::File::open(path).and_then(|f| f.take(MAX_BYTES).read_to_end(&mut bytes)).is_ok();
    match serde_json::from_slice(&bytes) {
        Ok(Value::Object(m)) if ok => m,
        _ => Map::new(),
    }
}

/// The browser may refuse its storage (private windows, a setting): then nothing is remembered.
#[cfg(target_arch = "wasm32")]
fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

#[cfg(target_arch = "wasm32")]
fn read(key: &Path) -> Map<String, Value> {
    let text = key.to_str().and_then(|k| storage()?.get_item(k).ok()?);
    match text.and_then(|t| serde_json::from_str(&t).ok()) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

#[cfg(target_arch = "wasm32")]
fn write(key: &Path, m: &Map<String, Value>) -> std::io::Result<()> {
    let done = key.to_str().zip(storage()).and_then(|(k, s)| s.set_item(k, &Value::Object(m.clone()).to_string()).ok());
    done.ok_or_else(|| std::io::ErrorKind::PermissionDenied.into())
}

/// Writes beside the file and renames, so a crash never leaves half a file.
#[cfg(not(target_arch = "wasm32"))]
fn write(path: &Path, m: &Map<String, Value>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() { std::fs::create_dir_all(dir)?; }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let done = std::fs::File::create(&tmp)
        .and_then(|mut f| { f.write_all(&serde_json::to_vec_pretty(m)?)?; f.sync_all() })
        .and_then(|_| std::fs::rename(&tmp, path));
    if done.is_err() { let _ = std::fs::remove_file(&tmp); }
    done
}

/// Watches the state and writes what the user changes.
pub struct Store {
    path: PathBuf,
    /// The values when last looked at; `None` until `begin`.
    seen: Option<Map<String, Value>>,
    /// Changed but not yet written.
    pending: Map<String, Value>,
    since: Option<Instant>,
}

impl Store {
    /// Reads the file into `st`. Start options are to be applied afterwards, then `begin`.
    pub fn load(path: PathBuf, st: &mut State) -> Store {
        apply(&read(&path), st);
        Store { path, seen: None, pending: Map::new(), since: None }
    }

    /// From here on a difference is the user's change.
    pub fn begin(&mut self, st: &State) {
        self.seen = Some(values(st));
    }

    /// Notes changes and writes them once they are a moment old. Gives the time until the next
    /// write, when one is waiting.
    pub fn track(&mut self, st: &State, at: Instant) -> Option<Duration> {
        let now = values(st);
        let seen = self.seen.get_or_insert_with(|| now.clone());
        if *seen != now {
            for (k, v) in &now {
                if seen.get(k) != Some(v) { self.pending.insert(k.clone(), v.clone()); }
            }
            *seen = now;
            self.since = Some(at);
        }
        let left = WAIT.saturating_sub(at.saturating_duration_since(self.since?));
        if left.is_zero() {
            self.flush();
            return None;
        }
        Some(left)
    }

    /// Writes what is waiting. Reads the file again first: another window, or a newer version of
    /// the app, may have put values there that must stay.
    pub fn flush(&mut self) {
        self.since = None;
        if self.pending.is_empty() { return; }
        let mut m = read(&self.path);
        m.entry("version").or_insert(json!(VERSION));
        m.append(&mut self.pending);
        if let Err(e) = write(&self.path, &m) { eprintln!("could not save the settings: {e}"); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for one test, removed afterwards.
    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir {
            let d = std::env::temp_dir().join(format!("rustylab-settings-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            Dir(d)
        }
        fn file(&self) -> PathBuf { self.0.join("new folder").join(FILE) }
        fn put(&self, text: &str) {
            std::fs::create_dir_all(self.file().parent().unwrap()).unwrap();
            std::fs::write(self.file(), text).unwrap();
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    fn start(path: PathBuf) -> (State, Store) {
        let mut st = State::default();
        let mut store = Store::load(path, &mut st);
        store.begin(&st);
        (st, store)
    }

    #[test]
    fn when_to_drop_packets_is_remembered_also_in_a_browser() {
        for web in [false, true] {
            let mut st = State { web, ..State::default() };
            assert_eq!(st.traffic.keep_kind, 0, "nothing is dropped unless asked");
            (st.traffic.keep_kind, st.traffic.keep_value) = (2, 250);
            st.traffic.capture_time = 2;
            let mut back = State { web, ..State::default() };
            apply(&values(&st), &mut back);
            assert_eq!((back.traffic.keep_kind, back.traffic.keep_value), (2, 250));
            assert_eq!(back.traffic.capture_time, 2);
        }
    }

    #[test]
    fn each_system_has_its_folder() {
        let env = |name: &str| match name { "HOME" => Some("/home/a".into()), "APPDATA" => Some("/roaming".into()), _ => None };
        assert_eq!(path("macos", env), Some("/home/a/Library/Application Support/RustyLab OS/settings.json".into()));
        assert_eq!(path("windows", env), Some("/roaming/RustyLab OS/settings.json".into()));
        assert_eq!(path("linux", env), Some("/home/a/.config/rustylab-os/settings.json".into()));
        assert_eq!(path("linux", |n| (n == "XDG_CONFIG_HOME").then(|| "/xdg".into())), Some("/xdg/rustylab-os/settings.json".into()));
        assert_eq!(path("linux", |n| (n == "XDG_CONFIG_HOME").then(|| "relative".into())), None);
        assert_eq!(path("macos", |_| Some("".into())), None);
    }

    #[test]
    fn changes_come_back_after_a_restart_but_passwords_do_not() {
        let dir = Dir::new("roundtrip");
        let (mut st, mut store) = start(dir.file());
        let t = Instant::now();
        assert_eq!(store.track(&st, t), None);
        assert!(!dir.file().exists(), "nothing changed, nothing written");
        (st.theme_pref, st.lang, st.rt_kind) = (0, 2, 2 + 3);
        (st.ow_url, st.ow_user, st.ow_dev) = ("http://root:hidden1@192.0.2.1:8080".into(), "ops".into(), "wan0".into());
        (st.rt_host, st.rt_user, st.gw_name) = ("192.0.2.2".into(), "me".into(), "Home".into());
        (st.ow_pass, st.rt_pass) = ("hidden2".into(), "hidden3".into());
        (st.rail_open, st.sample, st.notify) = (true, true, [false, true, true]);
        assert!(store.track(&st, t).is_some());
        assert!(!dir.file().exists(), "waits a moment");
        assert_eq!(store.track(&st, t + WAIT), None);
        let text = std::fs::read_to_string(dir.file()).unwrap();
        assert!(!text.contains("hidden"), "{text}");
        assert_eq!(std::fs::read_dir(dir.file().parent().unwrap()).unwrap().count(), 1, "no temporary file stays");

        let (back, _) = start(dir.file());
        assert_eq!((back.theme_pref, back.lang, back.rt_kind), (0, 2, 5));
        assert_eq!((back.ow_url.as_str(), back.ow_user.as_str(), back.ow_dev.as_str()), ("http://192.0.2.1:8080", "ops", "wan0"));
        assert_eq!((back.rt_host.as_str(), back.rt_user.as_str(), back.gw_name.as_str()), ("192.0.2.2", "me", "Home"));
        assert_eq!((back.rail_open, back.sample, back.notify), (true, true, [false, true, true]));
        assert!(back.ow_pass.is_empty() && back.rt_pass.is_empty());
    }

    #[test]
    fn a_browser_keeps_only_what_means_something_there() {
        let dir = Dir::new("browser");
        dir.put(r#"{"theme": "dark", "sample_data": true, "openwrt_address": "http://192.0.2.1", "connect_at_start": true, "router_kind": "snmp"}"#);
        let mut st = State { web: true, rt_kind: 1, ..State::default() };
        let mut store = Store::load(dir.file(), &mut st);
        store.begin(&st);
        assert_eq!((st.theme_pref, st.sample, st.reconnect, st.rt_kind, st.ow_url.as_str()), (2, false, false, 1, "http://192.168.1.1"));
        (st.lang, st.gw_name, st.ow_user, st.ow_pass, st.reconnect) = (1, "Home".into(), "ops".into(), "hidden".into(), true);
        store.track(&st, Instant::now());
        store.flush();
        let m = read(&dir.file());
        assert_eq!((&m["language"], &m["gateway_name"]), (&json!("sk"), &json!("Home")));
        assert!(!m.contains_key("openwrt_user") && m["connect_at_start"] == json!(true) && !m.values().any(|v| v == "hidden"), "{m:?}");
        assert!(values(&st).keys().all(|k| IN_A_BROWSER.contains(&k.as_str())));
    }

    #[test]
    fn addresses_lose_their_sign_in() {
        for (typed, kept) in [
            ("http://root:p@ss@192.0.2.1/ubus", "http://192.0.2.1/ubus"), ("root:secret", "root"), ("http://root:secret", "http://root"),
            ("192.0.2.1:8080", "192.0.2.1:8080"), ("http://[2001:db8::1]:80", "http://[2001:db8::1]:80"), ("2001:db8::a", "2001:db8::a"), ("", ""),
        ] {
            assert_eq!(without_password(typed), kept);
        }
    }

    #[test]
    fn a_damaged_or_newer_file_does_not_stop_the_start() {
        let dir = Dir::new("damaged");
        for text in ["", "{\"theme\":", "[1]", "\u{0}\u{1}", "null"] {
            dir.put(text);
            let (st, _) = start(dir.file());
            assert_eq!(values(&st), values(&State::default()), "{text:?}");
        }
        // what is understood is used, what is not stays in the file
        dir.put(r#"{"version": 9, "theme": 7, "router_kind": "mesh", "gateway_name": "Home", "future": {"a": 1}}"#);
        let (mut st, mut store) = start(dir.file());
        assert_eq!((st.theme_pref, st.rt_kind, st.gw_name.as_str()), (1, 0, "Home"));
        st.rail_open = true;
        store.track(&st, Instant::now());
        store.flush();
        let m = read(&dir.file());
        assert_eq!((&m["version"], &m["future"]["a"], &m["router_kind"], &m["menu_open"]), (&json!(9), &json!(1), &json!("mesh"), &json!(true)));
    }

    #[test]
    fn start_options_win_and_are_not_saved() {
        let dir = Dir::new("options");
        dir.put(r#"{"theme": "light", "openwrt_address": "http://192.0.2.1", "openwrt_user": "ops", "language": "sk", "sample_data": true}"#);
        let mut st = State::default();
        let mut store = Store::load(dir.file(), &mut st);
        let args = ["app", "--dark"].map(String::from);
        st.apply_env(&args, |n| match n { "RUSTYLAB_OPENWRT_URL" => Some("http://192.0.2.9".into()), "RUSTYLAB_LANG" => Some("de".into()), _ => None });
        st.apply_args(&args).unwrap();
        store.begin(&st);
        assert_eq!((st.ow_url.as_str(), st.ow_user.as_str(), st.lang, st.theme_pref), ("http://192.0.2.9", "ops", 3, 2));
        assert!(!st.sample && st.ow_connect == Some(true), "asked for a router, so it is shown");
        st.gw_name = "Home".into();
        store.track(&st, Instant::now());
        store.flush();
        let m = read(&dir.file());
        assert_eq!((&m["theme"], &m["openwrt_address"], &m["language"], &m["sample_data"]), (&json!("light"), &json!("http://192.0.2.1"), &json!("sk"), &json!(true)));
        assert_eq!(m["gateway_name"], "Home");
        assert!(!m.contains_key("router_address"), "only what was changed");
    }
}
