//! The speed test beside the router's own: browser or app against the router (LAN), one node of
//!
//! * `GET /api/lan-speed/ping`, `/api/lan-speed/down?bytes=N`; `POST /api/lan-speed/up` (`server::http`)
//! * `GET /api/speed-history`; `POST /api/speed-history` (a result measured by the asker),
//!   `/api/speed-history/delete` `{"id"}` or `{"all":true}`
//! * `GET /api/proxy-speedtest`; `POST /api/proxy-speedtest` `{"node"}`
//!
//! The proxy test uses a selector group kept for it (`RUSTYLAB_SPEED_GROUP`, else one with
//! "speed" in its name): it is switched to the node and switched back. The rules have to send the
//! test server through that group; this is checked on the live connections, else there is no
//! result. No router file but the history is written.

use super::proxy::{self, Mihomo};
use super::{lock, unavailable, Answer};
use crate::server::http::{parse_query, Reply};
use crate::server::Shared;
use crate::speedtest::{self, Part};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::sync::Arc;

const FILE: &str = "etc/rustylab/speed-history.jsonl";
const KEPT: usize = 100;
/// Points of a chart kept with a result.
const TREND: usize = 48;
/// Most sent for one download request: it is held in the router's memory.
const DOWN_MAX: usize = 4 << 20;

const NO_GROUP: &str = "There is no speed test group in the proxy settings.";
const NO_PORT: &str = "The proxy core has no HTTP port for the test.";
const NOT_ROUTED: &str = "The proxy rules do not send the test through the speed test group.";
const NO_NODE: &str = "There is no such group or node.";
const BUSY: &str = "a speed test is already running";

#[derive(Default)]
pub(super) struct State {
    test: Mutex<Test>,
    file: Mutex<()>,
}

#[derive(Default, Clone)]
struct Test {
    node: String,
    running: Option<(Part, Option<f32>)>,
    result: Option<Value>,
    error: Option<String>,
}

fn entries(sh: &Shared) -> Vec<Value> {
    let text = sh.host.read(&format!("/{FILE}")).unwrap_or_default();
    text.lines().filter_map(|l| serde_json::from_str(l).ok()).filter(Value::is_object).collect()
}

fn save(sh: &Shared, all: &[Value]) {
    let text: String = all.iter().skip(all.len().saturating_sub(KEPT)).map(|v| format!("{v}\n")).collect();
    super::proxy_traffic::write(&sh.host, FILE, &text);
}

/// Adds a result, stamped with our clock. Values that are missing stay `null`.
fn add(sh: &Shared, mode: &str, target: &str, v: &Value) -> Result<(), String> {
    let number = |k: &str, most: f64| v[k].as_f64().filter(|n| n.is_finite() && *n >= 0.0 && *n <= most);
    let (down, up) = (number("down", 1e6), number("up", 1e6));
    if down.is_none() && up.is_none() {
        return Err("nothing was measured".into());
    }
    let _held = lock(&sh.api.speed.file);
    let mut all = entries(sh);
    let at = proxy::now();
    let id = all.iter().filter_map(|e| e["id"].as_u64()).max().unwrap_or(0).max(at * 1000) + 1;
    let target: String = target.chars().filter(|c| !c.is_control()).take(80).collect();
    // the course of the test, for the chart of the result
    let trend = |k: &str| v[k].as_array().into_iter().flatten().filter_map(Value::as_f64).take(TREND).map(|n| (n * 10.0).round() / 10.0).collect::<Vec<_>>();
    all.push(json!({"id": id, "at": at, "mode": mode, "target": target, "down": down, "up": up,
        "latency": number("latency", 60_000.0), "jitter": number("jitter", 60_000.0),
        "trend_down": trend("trend_down"), "trend_up": trend("trend_up")}));
    save(sh, &all);
    Ok(())
}

/// The group kept for tests and what it offers.
fn group(core: &Mihomo) -> Result<(String, String, Vec<String>), &'static str> {
    let (groups, _) = proxy::groups(&core.get("/proxies")?);
    // a test never follows whatever is set on the developer's machine
    let wanted = std::env::var("RUSTYLAB_SPEED_GROUP").ok().filter(|_| !cfg!(test));
    let found = groups.iter().filter(|g| g["type"] == "Selector").find(|g| {
        let name = g["name"].as_str().unwrap_or("");
        wanted.as_ref().map_or_else(|| name.to_lowercase().contains("speed"), |w| w == name)
    });
    let g = found.ok_or(NO_GROUP)?;
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    Ok((text(&g["name"]), text(&g["now"]), g["all"].as_array().into_iter().flatten().map(text).collect()))
}

fn state(sh: &Shared) -> Value {
    let t = lock(&sh.api.speed.test).clone();
    let Some(core) = Mihomo::find(sh) else { return unavailable(proxy::NO_CORE) };
    let (name, _, nodes) = match group(&core) {
        Ok(g) => g,
        Err(why) => return unavailable(why),
    };
    let delays = core.get("/proxies").map(|v| proxy::groups(&v).1).unwrap_or_default();
    let nodes: Vec<Value> = nodes.iter().map(|n| json!({"name": n, "delay": delays.get(n)})).collect();
    json!({
        "available": true, "group": name, "nodes": nodes,
        "node": (!t.node.is_empty()).then_some(t.node),
        "running": t.running.map(|(p, live)| json!({"part": p.id(), "mbps": live})),
        "result": t.result, "error": t.error,
    })
}

/// The proxy's own HTTP port, with the sign-in Nikki is set to.
fn proxy_url(sh: &Shared, core: &Mihomo) -> Result<String, &'static str> {
    let config = core.get("/configs")?;
    let port = ["mixed-port", "port"].iter().find_map(|k| config[*k].as_u64().filter(|p| *p > 0 && *p < 65536)).ok_or(NO_PORT)?;
    let uci = |key: &str| sh.host.runner.run_limited("uci", &["-q", "get", key], std::time::Duration::from_secs(5), 4096).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let off = uci("nikki.@authentication[0].enabled").is_some_and(|v| v == "0");
    let auth = (!off).then(|| uci("nikki.@authentication[0].username").zip(uci("nikki.@authentication[0].password"))).flatten();
    let plain = |s: &str| s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    let auth = auth.map_or(String::new(), |(u, p)| format!("{}:{}@", plain(&u), plain(&p)));
    Ok(format!("http://{auth}{}:{port}", core.host()))
}

/// Whether the live connections to the test server go through the group; `None`: none seen.
fn routed(core: &Mihomo, server: &str, group: &str) -> Option<bool> {
    let v = core.get("/connections").ok()?;
    let mut seen = None;
    for c in v["connections"].as_array()? {
        let m = &c["metadata"];
        if ["host", "destinationIP"].iter().any(|k| m[*k].as_str() == Some(server)) {
            let through = c["chains"].as_array().is_some_and(|a| a.iter().any(|n| n == group));
            seen = Some(seen.unwrap_or(true) && through);
        }
    }
    seen
}

fn run(sh: &Shared, core: &Mihomo, group: &str, node: &str, via: &str) -> Result<Value, String> {
    let (url, plan) = {
        let s = sh.speed.lock().unwrap_or_else(|e| e.into_inner());
        (s.url.clone(), s.plan)
    };
    let server = url.split("://").nth(1).unwrap_or("").split(['/', ':']).next().unwrap_or("").to_string();
    let show = |part, live| lock(&sh.api.speed.test).running = Some((part, live));
    show(Part::Latency, None);
    let latency = core.delay(node, proxy::TEST_URL).map_err(str::to_string)?;
    let mut seen = None;
    let mut trend = [Vec::new(), Vec::new()];
    let mut measure = |part| {
        show(part, None);
        speedtest::measure_via(&url, part, plan, Some(via), &mut |e| {
            if let speedtest::Event::Progress(part, live) = e {
                trend[usize::from(part == Part::Upload)].extend(live);
                show(part, live);
                if seen != Some(false) {
                    seen = routed(core, &server, group).or(seen);
                }
            }
        })
    };
    let down = measure(Part::Download);
    let up = measure(Part::Upload);
    if seen != Some(true) {
        return Err(NOT_ROUTED.into());
    }
    let down = down?;
    Ok(json!({"down": down, "up": up.ok(), "latency": latency, "jitter": null, "trend_down": trend[0], "trend_up": trend[1]}))
}

fn start(sh: &Arc<Shared>, node: &str) -> Result<(), String> {
    let core = Mihomo::find(sh).ok_or(proxy::NO_CORE)?;
    let (group, before, nodes) = group(&core)?;
    if !nodes.iter().any(|n| n == node) {
        return Err(NO_NODE.into());
    }
    let via = proxy_url(sh, &core)?;
    {
        // one test at a time, also not beside the router's own: they would share the line
        let wan = sh.speed.lock().unwrap_or_else(|e| e.into_inner()).running.is_some();
        let mut t = lock(&sh.api.speed.test);
        if wan || t.running.is_some() {
            return Err(BUSY.into());
        }
        *t = Test { node: node.into(), running: Some((Part::Latency, None)), result: None, error: None };
    }
    let (other, node) = (sh.clone(), node.to_string());
    let started = crate::server::background(move || {
        let result = core.select(&group, &node).map_err(str::to_string).and_then(|()| run(&other, &core, &group, &node, &via));
        // only if nobody chose something else in the meantime
        if !before.is_empty() && before != node && self::group(&core).is_ok_and(|(_, now, _)| now == node) {
            let _ = core.select(&group, &before);
        }
        if let Ok(v) = &result {
            let _ = add(&other, "proxy", &node, v);
        }
        let mut t = lock(&other.api.speed.test);
        t.running = None;
        (t.result, t.error) = match result {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        };
    });
    if started.is_err() {
        lock(&sh.api.speed.test).running = None;
    }
    started
}

pub(super) fn get(sh: &Arc<Shared>, path: &str, query: &str) -> Option<Answer> {
    Some(Ok(match path {
        "/api/lan-speed/ping" => Reply::json(json!({"ok": true})),
        "/api/lan-speed/down" => {
            let asked = parse_query(query).and_then(|q| q.get("bytes")?.parse::<usize>().ok());
            Reply { ctype: "application/octet-stream", body: vec![0x5a; asked.unwrap_or(DOWN_MAX).min(DOWN_MAX)], extra: String::new() }
        }
        "/api/speed-history" => {
            let mut all = entries(sh);
            all.reverse();
            Reply::json(json!({"items": all}))
        }
        "/api/proxy-speedtest" => Reply::json(state(sh)),
        _ => return None,
    }))
}

pub(super) fn post(sh: &Arc<Shared>, path: &str, body: &Value) -> Option<Result<(), String>> {
    Some(match path {
        "/api/speed-history" => match body["mode"].as_str() {
            Some(mode @ ("wan" | "lan")) => add(sh, mode, body["target"].as_str().unwrap_or(""), body),
            _ => Err("unknown request".into()),
        },
        "/api/speed-history/delete" => {
            let _held = lock(&sh.api.speed.file);
            let mut all = entries(sh);
            match body["id"].as_u64() {
                Some(id) => all.retain(|e| e["id"] != id),
                None if body["all"] == true => all.clear(),
                None => return Some(Err("unknown request".into())),
            }
            save(sh, &all);
            Ok(())
        }
        "/api/proxy-speedtest" => start(sh, body["node"].as_str().unwrap_or("")),
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
