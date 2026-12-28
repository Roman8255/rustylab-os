//! Cards both overviews draw (sample and connected router): the probes of the line, the proxy
//! core and its share, Tailscale and weak Wi-Fi devices. A value nobody measured shows "—".

use crate::agent::Reply;
use crate::i18n::tr;
use crate::sim::Sim;
use crate::theme::pal;
use crate::widgets::*;
use crate::State;
use egui::{vec2, Align, Layout, Sense, Ui};
use serde_json::{json, Value};
use std::time::Duration;

/// What the overview shows beyond the router's own reading. `None`: not known.
#[derive(Default)]
pub(super) struct Extra {
    /// There is somebody to ask: an agent, or the sample home.
    pub asked: bool,
    /// The agent's `/api/overview`.
    pub overview: Option<Value>,
    pub proxy: Option<Value>,
    pub traffic: Option<Value>,
    pub autopilot: Option<Value>,
    pub zones: Option<Value>,
    pub disks: Option<Value>,
    pub logs: Option<Value>,
}

fn fetch(st: &mut State, path: &str, every: u64) -> Option<Value> {
    match st.agent.get(path, Duration::from_secs(every)) {
        Reply::Ready(v) if v["available"] != false => Some(v.clone()),
        _ => None,
    }
}

pub(super) fn read(sim: &Sim, st: &mut State) -> Extra {
    if st.sample {
        let (proxy, traffic) = st.proxy.sample_answers(sim);
        return Extra { asked: true, overview: Some(sample(sim)), proxy, traffic, ..Extra::default() };
    }
    if !st.agent.is_on() {
        return Extra::default();
    }
    Extra {
        asked: true,
        overview: fetch(st, "/api/overview", 15),
        proxy: fetch(st, "/api/proxy/status", 5),
        traffic: fetch(st, "/api/proxy/traffic?window=24h", 30),
        autopilot: fetch(st, "/api/autopilot", 15),
        zones: fetch(st, "/api/policy/zones", 60),
        disks: fetch(st, "/api/disks", 60),
        logs: fetch(st, "/api/logs?level=err&limit=3", 30),
    }
}

/// The sample home as `/api/overview` would tell it.
fn sample(sim: &Sim) -> Value {
    let t = sim.time;
    let hosts = ["dns.example.net", "resolver.example.org", "cdn.example.com", "search.example.net", "code.example.org"];
    let probes: Vec<Value> = hosts.iter().enumerate().map(|(i, h)| json!({"host": h, "ms": sim.latency(i, t), "lost": 0, "readings": 20, "state": "normal"})).collect();
    json!({"probes": probes, "tailscale": {"available": true, "online": true, "version": "1.80.0", "addresses": ["100.64.12.7"], "routes": ["192.0.2.0/24"], "peers": 4, "direct": 2, "relay": 1}})
}

/// The share of the bytes the proxy core carried that went through a proxy, in percent.
pub(super) fn share(traffic: &Value) -> Option<f64> {
    let n = |k: &str| traffic[k].as_u64();
    let proxy = n("proxy_up")?.saturating_add(n("proxy_down")?);
    let all = proxy.saturating_add(n("direct_up")?).saturating_add(n("direct_down")?);
    (all > 0).then(|| proxy as f64 * 100.0 / all as f64)
}

/// The core's mode and its share of the traffic. True: open the proxy page.
pub(super) fn proxy(ui: &mut Ui, extra: &Extra) -> bool {
    let p = pal(ui);
    if !extra.asked {
        return false;
    }
    let mode = extra.proxy.as_ref().and_then(|v| match v["mode"].as_str()? {
        "global" => Some("Global"),
        "rule" => Some("Rule"),
        "direct" => Some("Direct"),
        _ => None,
    });
    let mut open = false;
    ui.horizontal(|ui| {
        ui.label(rt("Proxy core", 13.0, p.ink2));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| match mode {
            Some(m) => open = link(ui, m).clicked(),
            None => {
                ui.label(raw("—", 13.0, p.ink3));
            }
        });
    });
    let share = extra.traffic.as_ref().and_then(share).map_or_else(|| "—".to_string(), |s| format!("{s:.1}%"));
    kv(ui, "Proxy share (24 h)", raw_val(ui, share));
    open
}

fn probe_list(extra: &Extra) -> &[Value] {
    extra.overview.as_ref().and_then(|v| v["probes"].as_array()).map_or(&[], Vec::as_slice)
}

/// The ping hosts in one row, each with its time. False: there is none to show.
pub(super) fn probes(ui: &mut Ui, extra: &Extra) -> bool {
    let p = pal(ui);
    let all = probe_list(extra);
    if all.is_empty() {
        return false;
    }
    ui.add_space(8.0);
    for row in all.chunks(5) {
        ui.columns(row.len().max(3), |cols| {
            for (ui, probe) in cols.iter_mut().zip(row) {
                ui.vertical_centered(|ui| {
                    let ms = probe["ms"].as_f64();
                    let (state, color) = match probe["state"].as_str() {
                        Some("down") => (Some("no answer"), p.bad),
                        Some("unstable") => (Some("unstable"), p.warn),
                        _ => (None, if ms.is_some_and(|m| m < 250.0) { p.ok } else { p.warn }),
                    };
                    let (r, _) = ui.allocate_exact_size(vec2(15.0, 15.0), Sense::hover());
                    crate::icons::draw(ui.painter(), crate::icons::Icon::Globe, r, p.ink2);
                    let text = ms.map_or_else(|| "—".to_string(), |ms| if ms < 10.0 { format!("{ms:.1} ms") } else { format!("{ms:.0} ms") });
                    ui.label(raw(text, 11.5, color));
                    // an unnamed time tells nothing
                    let host = probe["host"].as_str().unwrap_or("");
                    ui.label(raw(fit(ui, host, 10.0, ui.available_width()), 10.0, p.ink3)).on_hover_text(host);
                    if let Some(state) = state {
                        ui.label(rt(state, 10.0, color));
                    }
                });
            }
        });
    }
    true
}

/// Tailscale, when the agent found it.
pub(super) fn tailscale(extra: &Extra) -> Option<&Value> {
    extra.overview.as_ref().map(|v| &v["tailscale"]).filter(|t| t["available"] == true)
}

pub(super) fn tailscale_rows(ui: &mut Ui, ts: &Value) {
    let p = pal(ui);
    let list = |k: &str| {
        let all: Vec<&str> = ts[k].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if all.is_empty() { "—".to_string() } else { all.join("  ") }
    };
    let number = |k: &str| ts[k].as_u64().map_or_else(|| "—".to_string(), |n| n.to_string());
    ui.horizontal(|ui| {
        ui.label(raw("Tailscale", 13.0, p.ink2));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let online = ts["online"] == true;
            ui.label(rt(if online { "Online" } else { "Offline" }, 13.0, if online { p.ok } else { p.bad }));
        });
    });
    kv(ui, "Tailnet address", raw_val(ui, list("addresses")));
    kv(ui, "Subnet routes", raw_val(ui, list("routes")));
    kv(ui, "Version", raw_val(ui, ts["version"].as_str().unwrap_or("—")));
    kv(ui, "Machines online", raw_val(ui, number("peers")));
    kv(ui, "Direct / relayed", raw_val(ui, format!("{} / {}", number("direct"), number("relay"))));
}

/// Devices whose signal is not good, weakest first. `all` is (name, dBm).
pub(super) fn weak_clients(ui: &mut Ui, mut all: Vec<(String, i32)>) {
    let p = pal(ui);
    all.retain(|(_, dbm)| *dbm < -65);
    if all.is_empty() {
        return;
    }
    all.sort_by_key(|(_, dbm)| *dbm);
    ui.add_space(4.0);
    ui.label(raw(format!("{}: {}", tr("Weak signal"), all.len()), 12.0, p.ink3));
    for (name, dbm) in all.into_iter().take(4) {
        ui.horizontal(|ui| {
            ui.label(raw(fit(ui, &name, 13.0, ui.available_width() - 90.0), 13.0, p.ink));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(raw(format!("{dbm} dBm"), 12.5, super::overview_view::signal_color(ui, dbm))));
        });
    }
}

/// The lanes of the autopilot as (icon, group, node in use), and the word for its mode.
pub(super) fn lanes(extra: &Extra) -> (&'static str, Vec<(crate::icons::Icon, String, String)>) {
    let v = extra.autopilot.as_ref().filter(|v| v["configured"] == true);
    let mode = match v.and_then(|v| v["mode"].as_str()) {
        Some("managed") => "Managed",
        Some("observe") => "Observing",
        Some("paused") => "Paused",
        _ => "—",
    };
    let lanes = v.and_then(|v| v["lanes"].as_array()).into_iter().flatten().take(6)
        .map(|l| (crate::icons::Icon::Globe, l["group"].as_str().unwrap_or("").to_string(), l["now"].as_str().unwrap_or("—").to_string()))
        .collect();
    (mode, lanes)
}

/// Bytes of the last day per device address, as far as the proxy core carried them.
pub(super) fn day_bytes(extra: &Extra) -> std::collections::HashMap<&str, u64> {
    let rows = extra.traffic.as_ref().and_then(|v| v["clients"].as_array());
    rows.into_iter().flatten().filter_map(|r| Some((r["key"].as_str()?, r["up"].as_u64()?.saturating_add(r["down"].as_u64()?)))).collect()
}

/// Each disk with its size, and whether it sleeps.
pub(super) fn disks(extra: &Extra) -> Option<String> {
    let all = extra.disks.as_ref()?["disks"].as_array()?;
    let one = |d: &Value| {
        let name = d["name"].as_str().unwrap_or("?");
        let state = if d["state"] == "standby" { tr("asleep") } else { super::router::size(d["size"].as_u64()) };
        format!("{name} {state}")
    };
    Some(all.iter().take(3).map(one).collect::<Vec<_>>().join("  "))
}

/// The newest errors of the system log as (text, time of day, worse than an error).
pub(super) fn alerts(extra: &Extra) -> Option<Vec<(String, String, bool)>> {
    let all = extra.logs.as_ref()?["lines"].as_array()?;
    Some(all.iter().rev().take(3).map(|l| {
        let time = l["time"].as_str().unwrap_or("");
        let clock = time.split_whitespace().find(|w| w.matches(':').count() == 2).map_or(time, |w| &w[..w.len().min(5)]);
        (l["text"].as_str().unwrap_or("").to_string(), clock.to_string(), matches!(l["level"].as_str(), Some("emerg" | "alert" | "crit" | "err")))
    }).collect())
}

/// How many zones and rules between them the firewall has.
pub(super) fn zone_counts(extra: &Extra) -> (Option<usize>, Option<usize>) {
    let n = |k: &str| extra.zones.as_ref().and_then(|v| v[k].as_array()).map(Vec::len);
    (n("zones"), n("rules"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_agent_did_not_say_is_not_told() {
        let none = Extra::default();
        assert!(lanes(&none).0 == "—" && lanes(&none).1.is_empty());
        assert_eq!((disks(&none), alerts(&none), zone_counts(&none)), (None, None, (None, None)));
        let some = Extra {
            autopilot: Some(json!({"configured": true, "mode": "managed", "lanes": [{"group": "Main", "now": null}]})),
            disks: Some(json!({"disks": [{"name": "sda", "size": 500_000_000_000u64, "state": "standby"}]})),
            logs: Some(json!({"lines": [{"time": "Mon Jan  5 10:11:12 2026", "level": "err", "text": "broke"}]})),
            zones: Some(json!({"zones": [1, 2], "rules": []})),
            ..Extra::default()
        };
        assert_eq!(lanes(&some).0, "Managed");
        assert_eq!(lanes(&some).1[0].2, "—");
        assert_eq!(disks(&some).as_deref(), Some("sda asleep"));
        assert_eq!(alerts(&some), Some(vec![("broke".to_string(), "10:11".to_string(), true)]));
        assert_eq!(zone_counts(&some), (Some(2), Some(0)));
        let traffic = Extra { traffic: Some(json!({"clients": [{"key": "192.0.2.10", "up": 1, "down": 2}]})), ..Extra::default() };
        assert_eq!(day_bytes(&traffic).get("192.0.2.10"), Some(&3));
        assert!(day_bytes(&none).is_empty());
        let paused = Extra { autopilot: Some(json!({"configured": true, "mode": "paused", "lanes": []})), ..Extra::default() };
        assert_eq!(lanes(&paused).0, "Paused");
    }

    #[test]
    fn the_share_is_only_told_when_something_was_counted() {
        let t = |p: u64, d: u64| json!({"proxy_up": 0, "proxy_down": p, "direct_up": 0, "direct_down": d});
        assert_eq!(share(&t(1, 3)), Some(25.0));
        assert_eq!(share(&t(0, 0)), None);
        assert_eq!(share(&json!({})), None);
    }
}
