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
#[path = "proxy_map.rs"]
mod map;
#[path = "proxy_nikki.rs"]
mod nikki;

use super::body;
use crate::agent::Reply;
use crate::i18n::{tr, trf};
use crate::sim::{fmt_rate, Sim};
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::{confirm, search_field};
use crate::{Module, State};
use egui::{pos2, vec2, Rect, Sense, Ui};
use serde_json::{json, Value};
use std::time::Duration;

const WINDOWS: [&str; 4] = ["24h", "7d", "30d", "90d"];
const DIMS: [&str; 4] = ["domains", "rules", "exits", "clients"];
const MODES: [&str; 3] = ["global", "rule", "direct"];
const POSTS: [&str; 12] = ["/api/nikki/rules", "/api/nikki/action", "/api/nikki/dns", "/api/nikki/dns-sync", "/api/proxy/mode", "/api/proxy/select", "/api/proxy/delay", "/api/proxy/close", "/api/proxy/rules", "/api/autopilot/mode", "/api/autopilot/probe", "/api/autopilot/lock"];
/// Bars of the live chart.
const SAMPLES: usize = 160;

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
    /// The connection whose details are open.
    open: Option<String>,
    /// Filter of the rankings.
    find: String,
    sample: sample::Sample,
    /// The chosen region of the map, and where its arcs start.
    region: Option<String>,
    home: Option<String>,
    /// Which groups the policy tab lists.
    kind: usize,
    form: nikki::Form,
}

/// What waits for the user's yes.
#[derive(Clone, PartialEq)]
enum Ask {
    Mode(&'static str),
    CloseAll,
    Managed,
    Nikki(&'static str),
    NameAdd(String, String, String),
    NameDelete(String),
}

/// Something the user pressed.
enum Act {
    Select(String, String),
    /// One group, or all with an empty name.
    Delay(String),
    Close(String),
    UpdateRules,
    Ask(Ask),
    Rules(Value),
    SyncNames,
    Pilot(&'static str),
    Probe,
    Lock(String, bool),
}

impl View {
    /// The sample home's core and its last day, for the overview.
    pub(super) fn sample_answers(&self, sim: &Sim) -> (Option<Value>, Option<Value>) {
        let d = self.sample.data(sim, "24h");
        (d.status, d.traffic)
    }
}

/// The answers the open tab draws. `None`: not there yet.
#[derive(Default)]
struct Data {
    status: Option<Value>,
    flows: Option<Value>,
    traffic: Option<Value>,
    pilot: Option<Value>,
    nikki: Option<Value>,
    problem: Option<String>,
}

fn word<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn list<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map_or(&[], |a| a.as_slice())
}

/// A name with flags as their two letters and without other pictures in front, which the fonts
/// here do not have.
fn shown(name: &str) -> String {
    let letters: String = name.chars()
        .map(|c| match c as u32 {
            u @ 0x1F1E6..=0x1F1FF => char::from(b'A' + (u - 0x1F1E6) as u8),
            _ => c,
        })
        .collect();
    let rest = letters.trim_start_matches(|c: char| c.is_whitespace() || (c as u32 >= 0x2000 && !c.is_alphanumeric()));
    if rest.is_empty() { letters } else { rest.to_string() }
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
        return st.proxy.sample.data(sim, if tab == 0 { WINDOWS[st.proxy.window] } else { "24h" });
    }
    let mut d = Data::default();
    let mut problem = None;
    d.status = fetch(st, "/api/proxy/status", 5, &mut problem);
    d.flows = fetch(st, "/api/proxy/flows", 3, &mut problem);
    if tab < 2 {
        let window = if tab == 0 { WINDOWS[st.proxy.window] } else { "24h" };
        d.traffic = fetch(st, &format!("/api/proxy/traffic?window={window}"), 30, &mut problem);
    }
    if tab == 1 {
        // an older agent without it must not hide the groups
        d.pilot = fetch(st, "/api/autopilot", 5, &mut None);
        d.nikki = fetch(st, "/api/nikki", 5, &mut None);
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
        Some(Ask::Nikki(a)) => (tr("Change Nikki?"), trf("Nikki is told to {}. Connections may break.", &[&tr(action_name(a))])),
        Some(Ask::NameAdd(d, ..)) => (tr("Change a local name?"), trf("dnsmasq will answer {} with your address.", &[d])),
        Some(Ask::NameDelete(d)) => (tr("Change a local name?"), trf("The own answer for {} is removed.", &[d])),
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
        Ask::Nikki(a) => st.agent.post_confirmed("/api/nikki/action", json!({"action": a}), "nikki-op", a),
        Ask::NameAdd(d, a, aaaa) => st.agent.post_confirmed("/api/nikki/dns", json!({"op": "add", "domain": d, "a": a, "aaaa": aaaa}), "config.apply", &d),
        Ask::NameDelete(d) => st.agent.post_confirmed("/api/nikki/dns", json!({"op": "delete", "domain": d}), "config.apply", &d),
    };
}

fn action_name(action: &str) -> &'static str {
    match action {
        "start" => "Start",
        "stop" => "Stop",
        "update" => "Update subscription",
        _ => "Restart",
    }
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
        Act::Rules(body) => ("/api/nikki/rules", body),
        Act::SyncNames => ("/api/nikki/dns-sync", json!({})),
        Act::Ask(_) => return,
    };
    st.agent.post(path, body);
}

/// Upload blue upwards, download green downwards, one bar per sample, newest on the right.
fn live_chart(ui: &mut Ui, rates: &[Option<(f32, f32)>], height: f32) {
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
    let mut open = None;
    let width = ui.available_width();
    if width < 820.0 {
        core_card(ui, status, data, &mut open);
        ui.add_space(14.0);
        throughput(ui, data);
        ui.add_space(14.0);
        traffic(ui, st, data, &mut open);
        ui.add_space(14.0);
        latency(ui, status, data, act);
    } else {
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(300.0, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(300.0);
                core_card(ui, status, data, &mut open);
                ui.add_space(14.0);
                latency(ui, status, data, act);
            });
            ui.add_space(6.0);
            ui.vertical(|ui| {
                throughput(ui, data);
                ui.add_space(14.0);
                traffic(ui, st, data, &mut open);
            });
        });
    }
    if let Some(tab) = open {
        st.go(Module::Proxy, tab);
    }
}

fn core_card(ui: &mut Ui, status: &Value, data: &Data, open: &mut Option<usize>) {
    let p = pal(ui);
    let conns = data.flows.as_ref().and_then(|f| f["total"].as_u64());
    card(ui, |ui| {
        ui.horizontal(|ui| {
            title(ui, "Proxy core");
            badge(ui, "Running", p.ok, p.subtle);
        });
        kv(ui, "Core version", raw_val(ui, status["version"].as_str().unwrap_or("—")));
        let memory = status["memory"].as_u64().map_or_else(|| "—".into(), size);
        kv(ui, "Network stack / memory", raw_val(ui, format!("{} / {memory}", status["tun_stack"].as_str().unwrap_or("—"))));
        if let Some(n) = conns {
            if link(ui, &trf("{} connections", &[&n.to_string()])).clicked() {
                *open = Some(2);
            }
        }
        let rules = status["rules"].as_u64().map_or_else(|| "—".into(), |r| r.to_string());
        if link(ui, &trf("{} groups / {} rules", &[&list(status, "groups").len().to_string(), &rules])).clicked() {
            *open = Some(1);
        }
    });
}

fn throughput(ui: &mut Ui, data: &Data) {
    let rates: Vec<Option<(f32, f32)>> = data.flows.as_ref().map_or_else(Vec::new, |f| list(f, "history").iter().map(|r| Some((mbps(&r[0])?, mbps(&r[1])?))).collect());
    card(ui, |ui| {
        ui.horizontal(|ui| {
            title(ui, "Proxy throughput");
            match rates.last().copied().flatten() {
                Some((u, d)) => arrow_text(ui, u, d, 13.0),
                None => muted(ui, "—"),
            }
        });
        muted(ui, "Only traffic attributed to proxy connections");
        ui.add_space(6.0);
        live_chart(ui, &rates, 140.0);
    });
}

/// What kind of traffic the open connections carry, by their number.
fn protocol(c: &Value) -> usize {
    match (word(c, "network"), word(c, "port")) {
        (_, "53" | "853") => 2,
        ("tcp", _) => 0,
        ("udp", "443") => 1,
        _ => 3,
    }
}

fn traffic(ui: &mut Ui, st: &mut State, data: &Data, open: &mut Option<usize>) {
    let p = pal(ui);
    card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            title(ui, "Traffic through the proxy core");
            seg(ui, &mut st.proxy.window, &["24 h", "7 days", "30 days", "90 days"], false);
        });
        let conns = data.flows.as_ref().map_or(&[][..], |f| list(f, "conns"));
        if !conns.is_empty() {
            let mut counts = [0usize; 4];
            conns.iter().for_each(|c| counts[protocol(c)] += 1);
            ui.horizontal_wrapped(|ui| {
                ui.label(rt("Live protocols", 12.5, p.ink2));
                for (name, n) in ["TCP", "QUIC", "DNS", "Other"].into_iter().zip(counts).filter(|(_, n)| *n > 0) {
                    ui.label(rt(format!("{} {}%", tr(name), n * 100 / conns.len()), 12.5, p.ink));
                }
            });
        }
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
        if !t["past"].is_null() {
            let past = t["past"]["up"].as_u64().unwrap_or(0).saturating_add(t["past"]["down"].as_u64().unwrap_or(0));
            kv(ui, "Past the proxy core", raw_val(ui, size(past)));
        }
        map::apps(ui, list(t, "apps"));
        if !list(t, "countries").is_empty() {
            ui.add_space(8.0);
            ui.label(rt("Visited regions", 13.0, p.ink2));
            let View { region, home, .. } = &mut st.proxy;
            map::map(ui, list(t, "countries"), region, home.as_deref());
            let chosen = list(t, "countries").iter().find(|r| Some(word(r, "key")) == region.as_deref());
            if let Some(row) = chosen {
                map::details(ui, row, proxy + direct, region, home);
            }
            for row in list(t, "countries").iter().take(8) {
                let name = match word(row, "key") { "?" => tr("Unknown"), code => code.to_string() };
                share_row(ui, &name, total(row) as f32 / all, if row["proxy"] == true { p.blue } else { p.ok }, &size(total(row)));
            }
        }
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            seg(ui, &mut st.proxy.rank, &["Top domains", "Rule hits", "Exit nodes", "Clients"], false);
            search_field(ui, &mut st.proxy.find, "Filter", 180.0);
        });
        ui.add_space(6.0);
        let q = st.proxy.find.trim().to_lowercase();
        let rank = st.proxy.rank.min(3);
        let rows: Vec<&Value> = list(t, DIMS[rank]).iter().filter(|r| q.is_empty() || format!("{} {}", word(r, "key"), word(r, "name")).to_lowercase().contains(&q)).collect();
        if rows.is_empty() {
            muted(ui, "—");
        }
        for row in rows {
            let name = row["name"].as_str().unwrap_or_else(|| word(row, "key"));
            let line = ui.scope(|ui| share_row(ui, &shown(name), total(row) as f32 / all, if row["proxy"] == true { p.blue } else { p.ok }, &size(total(row))));
            let click = ui.interact(line.response.rect, ui.scope_id().with(("rank", name)), Sense::click());
            if click.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                st.conn_query = name.to_string();
                st.proxy.filter = 0;
                *open = Some(2);
            }
        }
    });
}

fn total(row: &Value) -> u64 {
    row["up"].as_u64().unwrap_or(0).saturating_add(row["down"].as_u64().unwrap_or(0))
}

fn latency(ui: &mut Ui, status: &Value, _data: &Data, act: &mut Option<Act>) {
    let p = pal(ui);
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
}

/// Speed of one connection, a dash when it was not measured.
fn speed(v: &Value) -> String {
    mbps(v).map_or_else(|| "—".into(), fmt_rate)
}
