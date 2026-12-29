//! Further groups of requests, one file each. A group answers `None` for paths that are not
//! its own. What the router cannot tell is said with `"available": false` and a `"reason"`,
//! never with an invented value.
//!
//! These run when someone asks, not in the once-a-second sampling, so they keep a short
//! cache of their own and use `Runner::run_limited`. What a command printed is never passed on
//! or logged: Wi-Fi status and error texts can contain passwords. Answers are built from named
//! fields, reasons are fixed texts. The one exception are a container's logs (`docker.rs`).

mod adblock;
mod adblock_stats;
pub(super) mod ai;
pub(super) mod autopilot;
mod clients;
mod control;
pub(super) mod journal;
mod ops;
mod dns;
pub(super) mod events;
mod gateway;
pub(super) mod hardware;
mod autopilot_warm;
mod floorplan;
pub(super) mod proxy;
mod proxy_traffic;
#[cfg(unix)]
mod dirfd;
#[cfg(unix)]
mod disks;
pub(super) mod docker;
#[cfg(unix)]
mod drive;
#[cfg(all(test, unix))]
mod drive_tests;
mod network;
mod overview;
mod nikki;
mod proxy_apps;
mod proxy_direct;
mod port_history;
mod safety;
mod setup;
pub(super) mod speed;
mod system;
#[cfg(test)]
pub(in crate::server) mod testing;
mod zones;

use super::http::Reply;
use super::{Host, Shared};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub(super) type Answer = Result<Reply, (u16, String)>;

/// How long an answer of the router is good for.
const FRESH: Duration = Duration::from_secs(5);

/// What these requests remember between two calls.
#[derive(Default)]
pub(super) struct State {
    adblock: adblock::State,
    clients: clients::State,
    control: control::State,
    docker: docker::State,
    hardware: hardware::State,
    floorplan: floorplan::State,
    network: network::State,
    overview: overview::State,
    proxy: proxy::State,
    speed: speed::State,
    system: system::State,
    #[cfg(unix)]
    drive: drive::State,
    #[cfg(unix)]
    disks: disks::State,
    /// One-time confirmation tokens, see `server::safety`.
    pub(super) tokens: super::safety::Tokens,
    conntrack: Cache<Option<String>>,
}

impl State {
    /// Something on the router was changed: the next answers must be read again.
    /// The once-a-minute pings, for `/api/overview`.
    pub(super) fn record_pings(&self, pings: &[crate::openwrt::Ping]) {
        self.overview.record(pings);
    }

    pub(super) fn changed(&self) {
        self.docker.changed();
        self.proxy.changed();
        self.floorplan.changed();
        self.network.interfaces.clear();
        self.network.firewall.clear();
        self.network.wireless.clear();
        self.system.services.clear();
    }
}

/// Ports and Wi-Fi for `/api/snapshot`.
pub(super) fn hardware(sh: &Arc<Shared>) -> Value {
    network::hardware(sh)
}

/// Device schedules and timed pauses, looked after for the life of the agent.
pub(super) fn watch_devices(sh: &Arc<Shared>) {
    loop {
        control::tick(sh);
        std::thread::sleep(Duration::from_secs(10));
    }
}

/// The list of the ad blocker, looked after for the life of the agent.
pub(super) fn watch_adblock(sh: &Arc<Shared>) {
    adblock::watch(sh)
}

/// Largest connection table sent to the window app. A part of one would give wrong sums.
const TABLE_BYTES: u64 = 1 << 20;

/// The kernel's connection table for `/api/snapshot`; `None` when it cannot be read.
pub(super) fn conntrack(sh: &Shared) -> Option<String> {
    sh.api.conntrack.get(|| {
        let table = sh.host.try_read_bounded(super::traffic_api::TABLE, TABLE_BYTES + 1).ok();
        table.filter(|t| t.len() as u64 <= TABLE_BYTES)
    })
}

pub(super) fn get(sh: &Arc<Shared>, path: &str, query: &str) -> Option<Answer> {
    if let Some(a) = gateway::get(sh, path).or_else(|| dns::get(sh, path)).or_else(|| adblock::get(sh, path)).or_else(|| events::get(sh, path)) {
        return Some(a);
    }
    #[cfg(unix)]
    if let Some(a) = drive::get(sh, path, query).or_else(|| disks::get(sh, path, query)) {
        return Some(a);
    }
    network::get(sh, path).or_else(|| hardware::get(sh, path, query)).or_else(|| system::get(sh, path, query)).or_else(|| safety::get(sh, path)).or_else(|| docker::get(sh, path, query)).or_else(|| proxy::get(sh, path, query)).or_else(|| autopilot::get(sh, path))
        .or_else(|| clients::get(sh, path)).or_else(|| control::get(sh, path)).or_else(|| zones::get(sh, path)).or_else(|| overview::get(sh, path)).or_else(|| speed::get(sh, path, query)).or_else(|| ops::get(sh, path, query)).or_else(|| journal::get(sh, path, query)).or_else(|| ai::get(sh, path)).or_else(|| nikki::get(sh, path)).or_else(|| floorplan::get(sh, path)).or_else(|| setup::get(sh, path))
}

/// `from`: who asks, for `server::safety::Tokens::consume`.
pub(super) fn post(sh: &Arc<Shared>, path: &str, body: &Value, from: std::net::IpAddr) -> Option<Result<(), String>> {
    if let Some(r) = gateway::post(sh, path, body, from).or_else(|| dns::post(sh, path, body, from)).or_else(|| adblock::post(sh, path, body, from)).or_else(|| events::post(sh, path, body)) {
        return Some(r);
    }
    #[cfg(unix)]
    if let Some(a) = drive::post(sh, path, body, from).or_else(|| disks::post(sh, path, body, from)) {
        return Some(a);
    }
    system::post(sh, path, body).or_else(|| hardware::post(sh, path, body, from)).or_else(|| safety::post(sh, path, body)).or_else(|| docker::post(sh, path, body, from)).or_else(|| proxy::post(sh, path, body, from)).or_else(|| autopilot::post(sh, path, body, from))
        .or_else(|| clients::post(sh, path, body, from)).or_else(|| control::post(sh, path, body, from)).or_else(|| zones::post(sh, path, body, from)).or_else(|| speed::post(sh, path, body)).or_else(|| ops::post(sh, path, body, from)).or_else(|| nikki::post(sh, path, body, from)).or_else(|| floorplan::post(sh, path, body, from)).or_else(|| setup::post(sh, path, body, from))
}

#[cfg(unix)]
pub(in crate::server) use disks::watch as watch_disks;
#[cfg(unix)]
pub(in crate::server) use drive::{download, upload};

#[cfg(not(unix))]
pub(super) fn watch_disks(_: &Shared) {}
#[cfg(not(unix))]
pub(super) fn download(_: &Shared, stream: &std::net::TcpStream, _: &str, _: Option<&str>, _: bool) {
    super::http::respond(stream, 404, "text/plain", b"not found", "")
}
#[cfg(not(unix))]
pub(super) fn upload(_: &Shared, _: &str, _: &mut dyn std::io::Read, _: u64) -> Result<(), (u16, String)> {
    Err((404, "unknown request".into()))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One answer, kept for `FRESH`. Failures are kept too. Its own lock is held while the router is
/// asked, so several people asking at once start the command once.
struct Cache<T> {
    kept: Mutex<Option<(Instant, u32, T)>>,
    /// Counts the changes. An answer read before the latest one is not used again.
    round: AtomicU32,
}

impl<T> Default for Cache<T> {
    fn default() -> Self {
        Cache { kept: Mutex::new(None), round: AtomicU32::new(0) }
    }
}

impl<T: Clone> Cache<T> {
    fn get(&self, read: impl FnOnce() -> T) -> T {
        let mut kept = lock(&self.kept);
        let round = self.round.load(Ordering::SeqCst);
        if let Some((at, r, v)) = kept.as_ref() {
            if *r == round && at.elapsed() < FRESH {
                return v.clone();
            }
        }
        *kept = None; // not both the old and the new answer in memory
        let v = read();
        *kept = Some((Instant::now(), round, v.clone()));
        v
    }

    /// Never waits, also while a slow command is being answered.
    fn clear(&self) {
        self.round.fetch_add(1, Ordering::SeqCst);
    }
}

fn unavailable(reason: &str) -> Value {
    json!({"available": false, "reason": reason})
}

/// Why a command gave nothing, without a word of what it printed.
fn reason(error: &str, missing: &'static str) -> &'static str {
    if error.contains("did not finish in time") {
        "The router did not answer in time."
    } else if error.contains("too long") {
        "The router's answer is too long."
    } else {
        missing
    }
}

/// `ubus call`. `missing` is the reason given when the router does not know the object.
fn ubus(host: &Host, object: &str, method: &str, args: Option<&Value>, time: Duration, missing: &'static str) -> Result<Value, &'static str> {
    let text = args.map(Value::to_string);
    let mut list = vec!["call", object, method];
    list.extend(text.as_deref());
    let out = host.runner.run_limited("ubus", &list, time, 1 << 20).map_err(|e| reason(&e, missing))?;
    serde_json::from_str::<Value>(&out).ok().filter(Value::is_object).ok_or("The router's answer could not be read.")
}
