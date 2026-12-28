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
#[path = "proxy_overview.rs"]
mod overview;
#[path = "proxy_empty.rs"]
mod empty;
#[path = "proxy_parts.rs"]
mod parts;

use super::body;
use crate::agent::Reply;
use crate::i18n::{tr, trf};
use crate::icons::Icon;
use crate::sim::{fmt_rate, Sim};
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::{confirm, empty_state};
use crate::State;
use egui::Ui;
use serde_json::{json, Value};
use std::time::Duration;

const WINDOWS: [&str; 4] = ["24h", "7d", "30d", "90d"];
const DIMS: [&str; 4] = ["domains", "rules", "exits", "clients"];
const MODES: [&str; 3] = ["global", "rule", "direct"];
const POSTS: [&str; 12] = ["/api/nikki/rules", "/api/nikki/action", "/api/nikki/dns", "/api/nikki/dns-sync", "/api/proxy/mode", "/api/proxy/select", "/api/proxy/delay", "/api/proxy/close", "/api/proxy/rules", "/api/autopilot/mode", "/api/autopilot/probe", "/api/autopilot/lock"];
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
    /// The autopilot's card is folded out.
    pilot_open: bool,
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
    /// The agent answers and says that no proxy core does.
    no_core: bool,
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
    d.no_core = d.status.is_none() && matches!(st.agent.get("/api/proxy/status", Duration::from_secs(5)), Reply::Ready(v) if v["available"] == false);
    if d.no_core {
        // said by the page itself, not as an error
        problem = None;
    } else {
        d.flows = fetch(st, "/api/proxy/flows", 3, &mut problem);
    }
    // the agent counts the traffic that goes past the core also without one
    if tab < 2 || d.no_core {
        let window = if tab == 0 { WINDOWS[st.proxy.window] } else { "24h" };
        d.traffic = fetch(st, &format!("/api/proxy/traffic?window={window}"), 30, &mut problem);
    }
    if tab == 1 || d.no_core {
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
    let now = ui.ctx().input(|i| i.time);
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    let data = read(sim, st, tab);
    let mut act = None;
    page(ui, sim, st, tab, &data, &mut act);
    dialog(ui.ctx(), sim, st, now);
    if let Some(act) = act {
        press(sim, st, act, now);
    }
}

/// What went wrong last, above the page's content.
fn trouble(ui: &mut Ui, st: &State, data: &Data) {
    let p = pal(ui);
    if let Some(why) = st.proxy.error.as_ref().or(data.problem.as_ref()) {
        ui.label(raw(super::messages::error(why), 13.0, p.bad));
        ui.add_space(8.0);
    }
}

fn page(ui: &mut Ui, sim: &Sim, st: &mut State, tab: usize, data: &Data, act: &mut Option<Act>) {
    let Some(status) = &data.status else {
        body(ui, |ui| {
            trouble(ui, st, data);
            if data.no_core {
                empty::show(ui, sim, st, tab, data, act);
            } else if data.problem.is_some() {
                card(ui, |ui| {
                    empty_state(ui, Icon::Globe, "The proxy is not being reported right now.", None);
                });
            } else {
                muted(ui, "Loading…");
            }
        });
        return;
    };
    match tab {
        0 => overview::show(ui, st, status, data, act),
        1 => policy::show(ui, st, status, data, act),
        _ => body(ui, |ui| {
            trouble(ui, st, data);
            flows::show(ui, st, status, data.flows.as_ref(), act);
        }),
    }
}

/// The proxy mode as the core has it; another one is asked for first.
fn mode_seg(ui: &mut Ui, status: &Value, act: &mut Option<Act>, full: bool) {
    let current = MODES.iter().position(|m| status["mode"] == *m);
    let mut chosen = current.unwrap_or(MODES.len());
    let changed = ui.push_id("mode", |ui| seg(ui, &mut chosen, &["Global", "Rule", "Direct"], full)).inner;
    if changed && Some(chosen) != current {
        *act = MODES.get(chosen).map(|m| Act::Ask(Ask::Mode(m)));
    }
}

/// Delay of a node in the colour of how good it is.
fn delay_color(p: &crate::theme::Pal, ms: Option<u64>) -> egui::Color32 {
    match ms {
        Some(0) => p.bad,
        Some(d) if d < 100 => p.ok,
        Some(d) if d < 250 => p.warn,
        Some(_) => p.bad,
        None => p.ink3,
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

fn total(row: &Value) -> u64 {
    row["up"].as_u64().unwrap_or(0).saturating_add(row["down"].as_u64().unwrap_or(0))
}

/// Speed of one connection, a dash when it was not measured.
fn speed(v: &Value) -> String {
    mbps(v).map_or_else(|| "—".into(), fmt_rate)
}

#[cfg(test)]
#[path = "proxy_tests.rs"]
mod tests;
