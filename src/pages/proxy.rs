//! Proxy & routing: overview, policy groups with the autopilot, live connections. Laid out after
//!
//! Everything comes from the router agent. The sample home is turned into the same answers
//! (`proxy_sample.rs`), so there is one way of drawing.

#[path = "proxy_sample.rs"]
mod sample;
#[path = "proxy_policy.rs"]
mod policy;
#[path = "proxy_flows.rs"]
mod flows;

use super::body;
use crate::agent::Reply;
use crate::clock::Instant;
use crate::i18n::{tr, trf};
use crate::sim::{fmt_rate, Sim};
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::confirm;
use crate::{Module, State};
use egui::{pos2, vec2, Rect, Sense, Ui};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::time::Duration;

const WINDOWS: [&str; 4] = ["24h", "7d", "30d", "90d"];
const DIMS: [&str; 4] = ["domains", "rules", "exits", "clients"];
const MODES: [&str; 3] = ["global", "rule", "direct"];
const POSTS: [&str; 8] = ["/api/proxy/mode", "/api/proxy/select", "/api/proxy/delay", "/api/proxy/close", "/api/proxy/rules", "/api/autopilot/mode", "/api/autopilot/probe", "/api/autopilot/lock"];
/// Samples of the live chart, one every `STEP`.
const SAMPLES: usize = 160;
const STEP: Duration = Duration::from_secs(3);

/// What the page remembers between two frames.
#[derive(Default)]
pub struct View {
    window: usize,
    rank: usize,
    filter: usize,
    group: Option<String>,
    query: String,
    ask: Option<Ask>,
    error: Option<String>,
    /// Upload and download through the proxy in Mbps; `None`: not measured.
    rates: VecDeque<Option<(f32, f32)>>,
    sampled: Option<Instant>,
    sample: sample::Sample,
}

/// What waits for the user's yes.
#[derive(Clone, PartialEq)]
enum Ask {
    Mode(&'static str),
    CloseAll,
    Managed,
}

/// Something the user pressed.
enum Act {
    Select(String, String),
    /// One group, or all with an empty name.
    Delay(String),
    Close(String),
    UpdateRules,
    Ask(Ask),
    Pilot(&'static str),
    Probe,
    Lock(String, bool),
}

/// The answers the open tab draws. `None`: not there yet.
#[derive(Default)]
struct Data {
    status: Option<Value>,
    flows: Option<Value>,
    traffic: Option<Value>,
    pilot: Option<Value>,
    problem: Option<String>,
}

fn word<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn list<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map_or(&[], |a| a.as_slice())
}

/// A name without the pictures in front, which the fonts here do not have.
fn shown(name: &str) -> &str {
    let rest = name.trim_start_matches(|c: char| c.is_whitespace() || (c as u32 >= 0x2000 && !c.is_alphanumeric()));
    if rest.is_empty() { name } else { rest }
}

fn size(bytes: u64) -> String {
    let b = bytes as f64;
    match b {
        _ if b >= 1e12 => format!("{:.2} TB", b / 1e12),
        _ if b >= 1e9 => format!("{:.2} GB", b / 1e9),
        _ if b >= 1e6 => format!("{:.1} MB", b / 1e6),
        _ => format!("{:.0} kB", b / 1e3),
    }
}

fn mbps(bytes_per_second: &Value) -> Option<f32> {
    bytes_per_second.as_u64().map(|b| b as f32 * 8.0 / 1e6)
}

fn fetch(st: &mut State, path: &str, every: u64, problem: &mut Option<String>) -> Option<Value> {
    match st.agent.get(path, Duration::from_secs(every)) {
        Reply::Ready(v) if v["available"] == false => {
            *problem = Some(word(v, "reason").to_string());
            None
        }
        Reply::Ready(v) => Some(v.clone()),
        Reply::Failed(e) => {
            *problem = Some(e.to_string());
            None
        }
        Reply::Off => {
            *problem = Some("Set the router agent's address in Settings.".into());
            None
        }
        Reply::Loading => None,
    }
}

fn read(sim: &Sim, st: &mut State, tab: usize) -> Data {
    if st.sample {
        return st.proxy.sample.data(sim, WINDOWS[st.proxy.window]);
    }
    let mut d = Data::default();
    let mut problem = None;
    d.status = fetch(st, "/api/proxy/status", 5, &mut problem);
    d.flows = fetch(st, "/api/proxy/flows", 3, &mut problem);
    if tab == 0 {
        d.traffic = fetch(st, &format!("/api/proxy/traffic?window={}", WINDOWS[st.proxy.window]), 30, &mut problem);
    }
    if tab == 1 {
        // an older agent without it must not hide the groups
        d.pilot = fetch(st, "/api/autopilot", 5, &mut None);
    }
    d.problem = problem;
    for path in POSTS {
        while let Some(result) = st.agent.take_result(path) {
            st.proxy.error = result.err();
        }
    }
    d
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State, tab: usize) {
    let p = pal(ui);
    let now = ui.ctx().input(|i| i.time);
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    let data = read(sim, st, tab);
    // the sample home has a past
    if st.sample && st.proxy.rates.is_empty() {
        let at = |i: usize| 0.6 + crate::sim::hash(i as u64 + 1) * 0.8;
        let flows = data.flows.as_ref();
        let (up, down) = flows.and_then(|f| Some((mbps(&f["proxy_up_rate"])?, mbps(&f["proxy_down_rate"])?))).unwrap_or_default();
        st.proxy.rates = (0..SAMPLES).map(|i| Some((up * at(i), down * at(i + SAMPLES)))).collect();
    }
    if st.proxy.sampled.is_none_or(|t| t.elapsed() >= STEP) {
        st.proxy.sampled = Some(Instant::now());
        let rate = data.flows.as_ref().and_then(|f| Some((mbps(&f["proxy_up_rate"])?, mbps(&f["proxy_down_rate"])?)));
        st.proxy.rates.push_back(rate);
        while st.proxy.rates.len() > SAMPLES {
            st.proxy.rates.pop_front();
        }
    }
    let mut act = None;
    body(ui, |ui| {
        if let Some(why) = st.proxy.error.as_ref().or(data.problem.as_ref()) {
            ui.label(raw(super::messages::error(why), 13.0, p.bad));
            ui.add_space(8.0);
        }
        let Some(status) = &data.status else {
            muted(ui, if data.problem.is_some() { "The proxy is not being reported right now." } else { "Loading…" });
            return;
        };
        ui.horizontal(|ui| {
            ui.label(rt("Proxy mode", 13.0, p.ink2));
            let current = MODES.iter().position(|m| status["mode"] == *m);
            let mut chosen = current.unwrap_or(MODES.len());
            if seg(ui, &mut chosen, &["Global", "Rule", "Direct"], false) && Some(chosen) != current {
                act = MODES.get(chosen).map(|m| Act::Ask(Ask::Mode(m)));
            }
        });
        ui.add_space(14.0);
        match tab {
            0 => overview(ui, st, status, &data, &mut act),
            1 => policy::show(ui, st, status, &data, &mut act),
            _ => flows::show(ui, st, data.flows.as_ref(), &mut act),
        }
    });
    dialog(ui.ctx(), sim, st, now);
    if let Some(act) = act {
        press(sim, st, act, now);
    }
}

fn dialog(ctx: &egui::Context, sim: &mut Sim, st: &mut State, now: f64) {
    let ask = st.proxy.ask.clone();
    let (title, text) = match &ask {
        Some(Ask::Mode(m)) => (tr("Switch the proxy mode?"), trf("All traffic is routed anew in {} mode. Open connections may break.", &[&tr(mode_name(m))])),
        Some(Ask::CloseAll) => (tr("Close all connections?"), tr("Every connection through the proxy core is cut. Programs open new ones.")),
        Some(Ask::Managed) => (tr("Let the autopilot switch nodes?"), tr("It changes the node of its groups by itself when one stops answering.")),
        None => (String::new(), String::new()),
    };
    let Some(yes) = confirm(ctx, egui::Id::unique("proxy_ask"), ask.is_some(), &title, &text, "Confirm", ask == Some(Ask::CloseAll)) else { return };
    st.proxy.ask = None;
    let Some(ask) = ask.filter(|_| yes) else { return };
    if st.sample {
        st.proxy.sample.confirmed(sim, &ask);
        st.notify_toast(now, tr("Done in the sample home"));
        return;
    }
    match ask {
        Ask::Mode(mode) => st.agent.post_confirmed("/api/proxy/mode", json!({"mode": mode}), "proxy-mode", mode),
        Ask::CloseAll => st.agent.post_confirmed("/api/proxy/close", json!({"all": true}), "nikki-op", "close-all"),
        Ask::Managed => st.agent.post_confirmed("/api/autopilot/mode", json!({"mode": "managed"}), "nikki-op", "autopilot-managed"),
    };
}

fn mode_name(mode: &str) -> &'static str {
    match mode {
        "global" => "Global",
        "direct" => "Direct",
        _ => "Rule",
    }
}

fn press(sim: &mut Sim, st: &mut State, act: Act, now: f64) {
    if let Act::Ask(ask) = act {
        st.proxy.ask = Some(ask);
        return;
    }
    st.proxy.error = None;
    if st.sample {
        if let Act::Select(group, node) = &act {
            st.notify_toast(now, format!("{group} → {node}"));
        }
        st.proxy.sample.press(sim, &act);
        return;
    }
    let (path, body) = match act {
        Act::Select(group, name) => ("/api/proxy/select", json!({"group": group, "name": name})),
        Act::Delay(group) if group.is_empty() => ("/api/proxy/delay", json!({})),
        Act::Delay(group) => ("/api/proxy/delay", json!({"group": group})),
        Act::Close(id) => ("/api/proxy/close", json!({"id": id})),
        Act::UpdateRules => ("/api/proxy/rules", json!({})),
        Act::Pilot(mode) => ("/api/autopilot/mode", json!({"mode": mode})),
        Act::Probe => ("/api/autopilot/probe", json!({})),
        Act::Lock(group, locked) => ("/api/autopilot/lock", json!({"group": group, "locked": locked})),
        Act::Ask(_) => return,
    };
    st.agent.post(path, body);
}

/// Upload blue upwards, download green downwards, one bar per sample, newest on the right.
fn live_chart(ui: &mut Ui, rates: &VecDeque<Option<(f32, f32)>>, height: f32) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let top = rates.iter().flatten().flat_map(|(u, d)| [*u, *d]).fold(1.0f32, f32::max);
    chart_grid(ui.painter(), ui, r);
    let step = r.width() / SAMPLES as f32;
    for (i, rate) in rates.iter().rev().enumerate() {
        let x = r.right() - step * (i as f32 + 0.5);
        if let Some((up, down)) = *rate {
            let (mid, half) = (r.center().y, r.height() / 2.0);
            ui.painter().rect_filled(Rect::from_min_max(pos2(x - 1.0, mid - half * (up / top)), pos2(x + 1.0, mid)), 0.0, p.up);
            ui.painter().rect_filled(Rect::from_min_max(pos2(x - 1.0, mid), pos2(x + 1.0, mid + half * (down / top))), 0.0, p.down);
        }
    }
}

/// A name, a bar and a figure in one line.
fn share_row(ui: &mut Ui, name: &str, frac: f32, color: egui::Color32, figure: &str) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        let width = (ui.available_width() * 0.4).clamp(90.0, 300.0);
        let cell = fit(ui, name, 13.0, width - 4.0);
        ui.allocate_ui_with_layout(vec2(width, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(width);
            ui.label(raw(cell, 13.0, p.ink)).on_hover_text(name);
        });
        ui.allocate_ui(vec2((ui.available_width() - 90.0).max(40.0), 18.0), |ui| progress(ui, frac, color, 6.0));
        ui.label(raw(figure, 12.5, p.ink2));
    });
}

fn overview(ui: &mut Ui, st: &mut State, status: &Value, data: &Data, act: &mut Option<Act>) {
    let p = pal(ui);
    let conns = data.flows.as_ref().and_then(|f| f["total"].as_u64());
    let mut open = None;
    card(ui, |ui| {
        ui.horizontal(|ui| {
            title(ui, "Proxy core");
            badge(ui, "Running", p.ok, p.subtle);
        });
        kv(ui, "Core version", raw_val(ui, status["version"].as_str().unwrap_or("—")));
        let memory = status["memory"].as_u64().map_or_else(|| "—".into(), size);
        kv(ui, "Network stack / memory", raw_val(ui, format!("{} / {memory}", status["tun_stack"].as_str().unwrap_or("—"))));
        ui.horizontal(|ui| {
            if let Some(n) = conns {
                if link(ui, &trf("{} connections", &[&n.to_string()])).clicked() {
                    open = Some(2);
                }
            }
            let rules = status["rules"].as_u64().map_or_else(|| "—".into(), |r| r.to_string());
            if link(ui, &trf("{} groups / {} rules", &[&list(status, "groups").len().to_string(), &rules])).clicked() {
                open = Some(1);
            }
        });
    });
    ui.add_space(14.0);
    card(ui, |ui| {
        ui.horizontal(|ui| {
            title(ui, "Proxy throughput");
            match st.proxy.rates.back().copied().flatten() {
                Some((u, d)) => arrow_text(ui, u, d, 13.0),
                None => muted(ui, "—"),
            }
        });
        muted(ui, "Only traffic attributed to proxy connections");
        ui.add_space(6.0);
        live_chart(ui, &st.proxy.rates, 140.0);
    });
    ui.add_space(14.0);
    card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            title(ui, "Traffic through the proxy core");
            seg(ui, &mut st.proxy.window, &["24 h", "7 days", "30 days", "90 days"], false);
        });
        let Some(t) = data.traffic.as_ref().filter(|t| t["window"] == WINDOWS[st.proxy.window]) else {
            muted(ui, "Loading…");
            return;
        };
        let Some(since) = t["since_s"].as_u64() else {
            muted(ui, "Nothing has been counted yet.");
            return;
        };
        muted(ui, &trf("Counted since {}", &[&ago(since)]));
        let n = |k: &str| t[k].as_u64().unwrap_or(0);
        let (proxy, direct) = (n("proxy_up") + n("proxy_down"), n("direct_up") + n("direct_down"));
        let all = (proxy + direct).max(1) as f32;
        share_row(ui, &tr("Proxy"), proxy as f32 / all, p.blue, &size(proxy));
        share_row(ui, &tr("Direct"), direct as f32 / all, p.ok, &size(direct));
        if !list(t, "countries").is_empty() {
            ui.add_space(8.0);
            ui.label(rt("Visited regions", 13.0, p.ink2));
            for row in list(t, "countries").iter().take(8) {
                let bytes = row["up"].as_u64().unwrap_or(0) + row["down"].as_u64().unwrap_or(0);
                let name = match word(row, "key") { "?" => tr("Unknown"), code => code.to_string() };
                share_row(ui, &name, bytes as f32 / all, if row["proxy"] == true { p.blue } else { p.ok }, &size(bytes));
            }
        }
        ui.add_space(10.0);
        seg(ui, &mut st.proxy.rank, &["Top domains", "Rule hits", "Exit nodes", "Clients"], false);
        ui.add_space(6.0);
        let rows = list(t, DIMS[st.proxy.rank.min(3)]);
        if rows.is_empty() {
            muted(ui, "—");
        }
        for row in rows {
            let bytes = row["up"].as_u64().unwrap_or(0) + row["down"].as_u64().unwrap_or(0);
            let name = shown(row["name"].as_str().unwrap_or_else(|| word(row, "key")));
            share_row(ui, name, bytes as f32 / all, if row["proxy"] == true { p.blue } else { p.ok }, &size(bytes));
        }
    });
    ui.add_space(14.0);
    card(ui, |ui| {
        ui.horizontal(|ui| {
            title(ui, "Node latency");
            if link(ui, "Test again").clicked() {
                *act = Some(Act::Delay(String::new()));
            }
        });
        let mut nodes: Vec<(&str, u64)> = status["delays"].as_object().into_iter().flatten()
            .filter(|(n, _)| !["DIRECT", "REJECT", "PASS"].contains(&n.as_str()) && !list(status, "groups").iter().any(|g| g["name"] == n.as_str()))
            .filter_map(|(n, d)| Some((n.as_str(), d.as_u64().filter(|d| *d > 0)?)))
            .collect();
        nodes.sort_by_key(|n| n.1);
        if nodes.is_empty() {
            muted(ui, "No node has been measured yet.");
        }
        for (name, delay) in nodes.into_iter().take(6) {
            ui.horizontal(|ui| {
                ui.label(raw(shown(name), 13.0, p.ink));
                ui.label(raw(format!("{delay} ms"), 12.5, p.ink2));
            });
        }
    });
    if let Some(tab) = open {
        st.go(Module::Proxy, tab);
    }
}

/// Speed of one connection, a dash when it was not measured.
fn speed(v: &Value) -> String {
    mbps(v).map_or_else(|| "—".into(), fmt_rate)
}
