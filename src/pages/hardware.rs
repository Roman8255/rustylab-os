//! Hardware & radio: the front panel with a port inspector and its history, cooling, sensors,
//! machine reports. The parts that are new come from the router agent; what the router itself
//! reports (`router_hw.rs`) and the sample home's charts stay below them.

#[path = "hardware_sample.rs"]
mod sample;
#[path = "hardware_services.rs"]
mod services;

use super::body;
use crate::agent::Reply;
use crate::i18n::{tr, trf};
use crate::sim::{fmt_rate, Sim};
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::{confirm, slider};
use crate::State;
use egui::{pos2, vec2, Align, Layout, Rect, Sense, Ui};
use serde_json::{json, Value};
use std::time::Duration;

const POSTS: [&str; 5] = ["/api/hardware/scan", "/api/hardware/fan", "/api/hardware/governor", "/api/hardware/services", "/api/hardware/services/delete"];
const NONE: &str = "—";
const SOCKET: egui::Vec2 = vec2(66.0, 64.0);

/// What the page remembers between two frames.
#[derive(Default)]
pub struct View {
    port: Option<String>,
    duty: Option<f32>,
    ask: Option<Ask>,
    error: Option<String>,
    services: services::Editor,
    sample: sample::Sample,
}

/// What waits for the user's yes.
#[derive(Clone, PartialEq)]
enum Ask {
    Fan(&'static str, Option<u64>),
    Governor(String),
    Delete(u64, String),
}

/// Something the user pressed.
enum Act {
    Scan,
    Ask(Ask),
    Save(Value),
}

/// The answers the open tab draws. `None`: not there yet.
#[derive(Default)]
struct Data {
    status: Option<Value>,
    history: Option<Value>,
    services: Option<Value>,
    radio: Option<Value>,
    problem: Option<String>,
}

fn word<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn list<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map_or(&[], |a| a.as_slice())
}

fn whole(v: &Value, unit: &str) -> String {
    v.as_i64().map_or_else(|| NONE.into(), |n| format!("{n} {unit}").trim_end().to_string())
}

fn rate(v: &Value) -> String {
    v.as_f64().map_or_else(|| NONE.into(), |r| fmt_rate(r as f32))
}

fn speed(p: &Value) -> String {
    let Some(mbps) = p["speed_mbps"].as_u64() else { return NONE.into() };
    let text = if mbps >= 1000 { format!("{} Gbps", mbps as f32 / 1000.0) } else { format!("{mbps} Mbps") };
    if p["duplex"] == "half" { trf("{}, half duplex", &[&text]) } else { text }
}

/// All errors counted on a port; `None` when none of the counters can be read.
fn errors(p: &Value) -> Option<u64> {
    ["rx_errors", "tx_errors", "rx_crc_errors"].iter().filter_map(|k| p[*k].as_u64()).reduce(u64::saturating_add)
}

fn ask_agent(st: &mut State, path: &str, every: u64, problem: &mut Option<String>) -> Option<Value> {
    match st.agent.get(path, Duration::from_secs(every)) {
        Reply::Ready(v) => Some(v.clone()),
        Reply::Failed(e) => {
            *problem = Some(e.into());
            None
        }
        _ => None,
    }
}

fn fetch(st: &mut State, tab: usize) -> Data {
    let mut d = Data::default();
    let mut problem = None;
    if tab == 1 {
        d.radio = ask_agent(st, "/api/hardware/radio", 10, &mut problem);
    } else {
        d.status = ask_agent(st, "/api/hardware", 3, &mut problem);
        d.services = ask_agent(st, "/api/hardware/services", 30, &mut problem);
        let ports = d.status.as_ref().map_or(&[][..], |s| list(s, "ports"));
        let chosen = st.hardware.port.clone().filter(|c| ports.iter().any(|p| word(p, "name") == c));
        // the port with something plugged in is the one to show first
        let first = ports.iter().find(|p| p["carrier"] == true).or(ports.first()).map(|p| word(p, "name").to_string());
        st.hardware.port = chosen.or(first);
        // a port's name is letters, figures and `_.-`: nothing to escape
        if let Some(port) = st.hardware.port.clone() {
            d.history = ask_agent(st, &format!("/api/hardware/history?port={port}"), 30, &mut problem);
        }
    }
    d.problem = problem;
    d
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State, tab: usize) {
    for path in POSTS {
        while let Some(result) = st.agent.take_result(path) {
            st.hardware.error = result.err();
        }
    }
    let data = if st.sample { st.hardware.sample.data(sim, st.hardware.port.get_or_insert_with(|| "eth0".into())) } else { fetch(st, tab) };
    let mut act = None;
    body(ui, |ui| {
        let p = pal(ui);
        for problem in [&data.problem, &st.hardware.error].into_iter().flatten() {
            ui.label(rt(tr(problem), 13.0, p.bad));
        }
        if tab == 0 {
            ports_tab(ui, sim, st, &data, &mut act);
        } else {
            radio_tab(ui, sim, st, &data, &mut act);
        }
    });
    dialogs(ui, st);
    if let Some(act) = act {
        run(sim, st, act);
    }
}

fn ports_tab(ui: &mut Ui, sim: &Sim, st: &mut State, data: &Data, act: &mut Option<Act>) {
    let p = pal(ui);
    ui.label(rt("Physical ports", 18.0, p.ink).strong());
    ui.add_space(8.0);
    match &data.status {
        None => muted(ui, "Loading…"),
        Some(s) => front_panel(ui, st, s, data),
    }
    // what the router itself says, as before
    if !st.sample && sim.real.is_some() {
        ui.add_space(14.0);
        super::router_hw::content(ui, sim, st, 0);
    }
    if let Some(s) = &data.status {
        ui.add_space(14.0);
        cooling(ui, st, s, act);
        ui.add_space(14.0);
        sensors(ui, sim, s);
    }
    if st.sample {
        ui.add_space(14.0);
        sample::charts(ui, sim);
    }
    ui.add_space(14.0);
    services::card(ui, &mut st.hardware, data.services.as_ref(), act);
}

/// The middle of socket `i` of a row of `n`: the row is centred as a group.
fn socket_x(center: f32, i: usize, n: usize, pitch: f32) -> f32 {
    center + (i as f32 - (n as f32 - 1.0) / 2.0) * pitch
}

/// How many sockets fit side by side.
fn per_row(width: f32, gap: f32) -> usize {
    (((width + gap) / (SOCKET.x + gap)) as usize).max(1)
}

/// One socket of the front panel.
fn socket(ui: &mut Ui, r: Rect, port: &Value, chosen: bool) -> bool {
    let p = pal(ui);
    let resp = ui.interact(r, ui.scope_id().with(("socket", word(port, "name"))), Sense::click());
    let color = match (port["carrier"].as_bool(), port["speed_mbps"].as_u64()) {
        (Some(true), Some(s)) if s >= 2500 => p.blue,
        (Some(true), Some(s)) if s < 1000 => p.warn,
        (Some(true), _) => p.ok,
        _ => p.offline,
    };
    let painter = ui.painter();
    painter.rect_filled(r, 8.0, if chosen { p.subtle } else { egui::Color32::TRANSPARENT });
    let hole = Rect::from_center_size(pos2(r.center().x, r.top() + 24.0), vec2(34.0, 26.0));
    painter.rect_stroke(hole, 4.0, egui::Stroke::new(if chosen { 2.0 } else { 1.0 }, if chosen { p.blue } else { p.ink3 }), egui::StrokeKind::Inside);
    painter.rect_filled(Rect::from_min_max(hole.left_bottom() + vec2(6.0, -9.0), hole.right_bottom() + vec2(-6.0, -4.0)), 1.0, color);
    let name = word(port, "name");
    let label = if port["wan"] == true && name != "wan" { format!("{name} · WAN") } else { name.to_string() };
    painter.text(pos2(r.center().x, r.bottom() - 10.0), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(11.5), p.ink);
    if errors(port).is_some_and(|n| n > 0) {
        painter.circle_filled(pos2(r.right() - 9.0, r.top() + 9.0), 3.0, p.bad);
    }
    focus_ring(ui, r, 8.0, &resp);
    resp.clicked()
}

fn front_panel(ui: &mut Ui, st: &mut State, status: &Value, data: &Data) {
    let p = pal(ui);
    let ports = list(status, "ports");
    if ports.is_empty() {
        return muted(ui, "The router reports no physical ports.");
    }
    card(ui, |ui| {
        title(ui, "Front panel");
        ui.add_space(6.0);
        let gap = ui.spacing().item_spacing.x;
        let width = ui.available_width();
        for row in ports.chunks(per_row(width, gap)) {
            let (area, _) = ui.allocate_exact_size(vec2(width, SOCKET.y), Sense::hover());
            for (i, port) in row.iter().enumerate() {
                let x = socket_x(area.center().x, i, row.len(), SOCKET.x + gap);
                let r = Rect::from_center_size(pos2(x, area.center().y), SOCKET);
                if socket(ui, r, port, st.hardware.port.as_deref() == Some(word(port, "name"))) {
                    st.hardware.port = Some(word(port, "name").into());
                }
            }
        }
    });
    let Some(port) = ports.iter().find(|x| st.hardware.port.as_deref() == Some(word(x, "name"))) else { return };
    ui.add_space(14.0);
    card(ui, |ui| {
        ui.horizontal(|ui| {
            title(ui, word(port, "name"));
            match port["carrier"].as_bool() {
                Some(true) => badge(ui, "Connected", p.ok, p.ok_soft),
                Some(false) => badge(ui, "Nothing connected", p.ink2, p.subtle),
                None => muted(ui, NONE),
            }
        });
        kv(ui, "Negotiated", val(ui, speed(port)));
        kv(ui, "Receiving", raw_val(ui, rate(&port["rx_mbps"])));
        kv(ui, "Sending", raw_val(ui, rate(&port["tx_mbps"])));
        let count = |k: &str| port[k].as_u64().map_or_else(|| NONE.to_string(), |n| n.to_string());
        kv(ui, "Errors received / sent", raw_val(ui, format!("{} / {}", count("rx_errors"), count("tx_errors"))));
        kv(ui, "Checksum errors", raw_val(ui, count("rx_crc_errors")));
        ui.add_space(8.0);
        trend(ui, data.history.as_ref().filter(|h| h["port"] == port["name"]), port["wan"] == true);
    });
}

/// (upload, download) of one sample: what the WAN receives is download, what a home port
/// receives is a device's upload.
fn directions(sample: &Value, wan: bool) -> (Option<f32>, Option<f32>) {
    let (rx, tx) = (sample[0].as_f64().map(|v| v as f32), sample[1].as_f64().map(|v| v as f32));
    if wan { (tx, rx) } else { (rx, tx) }
}

fn trend(ui: &mut Ui, history: Option<&Value>, wan: bool) {
    let p = pal(ui);
    let samples = history.map_or(&[][..], |h| list(h, "samples"));
    if samples.iter().all(Value::is_null) {
        return muted(ui, "No history of this port yet.");
    }
    let step = history.and_then(|h| h["step_s"].as_u64()).unwrap_or(30);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 100.0), Sense::hover());
    let shown = ((r.width() / 3.0) as usize).clamp(1, samples.len());
    let recent = &samples[samples.len() - shown..];
    let top = recent.iter().flat_map(|s| { let (u, d) = directions(s, wan); [u, d] }).flatten().fold(1.0f32, f32::max);
    chart_grid(ui.painter(), ui, r);
    for (i, sample) in recent.iter().rev().enumerate() {
        let x = r.right() - 3.0 * i as f32 - 1.5;
        let (up, down) = directions(sample, wan);
        let (mid, half) = (r.center().y, r.height() / 2.0);
        if let Some(up) = up {
            ui.painter().rect_filled(Rect::from_min_max(pos2(x - 1.0, mid - half * (up / top)), pos2(x + 1.0, mid)), 0.0, p.up);
        }
        if let Some(down) = down {
            ui.painter().rect_filled(Rect::from_min_max(pos2(x - 1.0, mid), pos2(x + 1.0, mid + half * (down / top))), 0.0, p.down);
        }
    }
    if let Some(at) = resp.hover_pos() {
        let back = ((r.right() - at.x) / 3.0).max(0.0) as usize;
        if let Some(sample) = recent.iter().rev().nth(back) {
            let (up, down) = directions(sample, wan);
            chart_marker(ui.painter(), ui, r.right() - 3.0 * back as f32 - 1.5, r);
            chart_tooltip(ui, |ui| chart_tip(ui, None, back as u64 * step, up, down));
        }
    }
    muted(ui, &trf("Last {} minutes", &[&(shown as u64 * step).div_ceil(60).to_string()]));
}

fn cooling(ui: &mut Ui, st: &mut State, status: &Value, act: &mut Option<Act>) {
    let (fan, cpu) = (&status["fan"], &status["cpu"]);
    card(ui, |ui| {
        title(ui, "Cooling & fan");
        if fan["available"] == true {
            kv(ui, "Fan", val(ui, whole(&fan["rpm"], "rpm")));
            kv(ui, "Fan power", val(ui, whole(&fan["duty_pct"], "%")));
            if fan["adjustable"] == true {
                let mut mode = match word(fan, "mode") {
                    "manual" => 1,
                    "full" => 2,
                    _ => 0,
                };
                let min = fan["min_duty_pct"].as_f64().unwrap_or(35.0) as f32;
                let mut duty = st.hardware.duty.unwrap_or_else(|| fan["duty_pct"].as_f64().map_or(min, |d| d as f32)).clamp(min, 100.0);
                if seg(ui, &mut mode, &["Automatic", "Fixed speed", "Full speed"], false) {
                    let wanted = match mode {
                        1 => Ask::Fan("manual", Some(duty as u64)),
                        2 => Ask::Fan("full", None),
                        _ => Ask::Fan("auto", None),
                    };
                    *act = Some(Act::Ask(wanted));
                }
                ui.add_space(4.0);
                if slider(ui, &mut duty, min, 100.0, 5.0, "Fixed speed").changed() {
                    st.hardware.duty = Some(duty);
                }
                muted(ui, &trf("Automatic again from {}°C on. The new speed applies when you press Fixed speed.", &[&whole(&fan["hot_c"].as_f64().map(|c| c as i64).into(), "")]));
            }
        } else {
            muted(ui, "This machine reports no fan.");
        }
        ui.add_space(8.0);
        kv(ui, "CPU frequency", val(ui, whole(&cpu["mhz"], "MHz")));
        let governors: Vec<&str> = list(cpu, "governors").iter().filter_map(Value::as_str).collect();
        if !governors.is_empty() {
            ui.horizontal_wrapped(|ui| {
                muted(ui, "Frequency governor");
                for g in governors {
                    // the system's own names
                    if button(ui, g, cpu["governor"] == g).clicked() && cpu["governor"] != g {
                        *act = Some(Act::Ask(Ask::Governor(g.into())));
                    }
                }
            });
        }
    });
}

fn sensors(ui: &mut Ui, sim: &Sim, status: &Value) {
    let p = pal(ui);
    card(ui, |ui| {
        title(ui, "Compute & sensors");
        kv(ui, "Processor cores", val(ui, whole(&status["cpu"]["cores"], "")));
        let c = &status["conntrack"];
        kv(ui, "Tracked connections", raw_val(ui, format!("{} / {}", whole(&c["count"], ""), whole(&c["max"], ""))));
        if let Some(s) = sim.real.as_ref().map(|r| &r.snap) {
            kv(ui, "Temperature", val(ui, s.temp_c.map_or_else(|| NONE.into(), |t| format!("{t:.0}°C"))));
        }
        let temps = list(status, "temperatures");
        if temps.is_empty() {
            muted(ui, "This machine reports no temperatures.");
        }
        for t in temps {
            let name = [word(t, "chip"), word(t, "label")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
            let celsius = t["celsius"].as_f64();
            ui.horizontal(|ui| {
                ui.add_sized([220.0, 18.0], egui::Label::new(raw(name, 13.0, p.ink2)).truncate());
                ui.add_sized([60.0, 18.0], egui::Label::new(raw(celsius.map_or_else(|| NONE.into(), |c| format!("{c:.0}°C")), 13.0, p.ink)));
                progress(ui, celsius.unwrap_or(0.0) as f32 / 100.0, if celsius.is_some_and(|c| c >= 75.0) { p.bad } else { p.blue }, 6.0);
            });
        }
    });
}

// ---- radio

fn radio_tab(ui: &mut Ui, sim: &Sim, st: &mut State, data: &Data, act: &mut Option<Act>) {
    let p = pal(ui);
    ui.label(rt("Radios & channels", 18.0, p.ink).strong());
    ui.add_space(10.0);
    match &data.radio {
        None => muted(ui, "Loading…"),
        Some(v) if v["available"] != true => muted(ui, word(v, "reason")),
        Some(v) => {
            ui.horizontal(|ui| {
                if v["scanning"] == true {
                    muted(ui, "Scanning…");
                } else if button(ui, "Scan again", false).clicked() {
                    *act = Some(Act::Scan);
                }
                match v["scanned_s"].as_u64() {
                    Some(s) => muted(ui, &trf("Scanned {}", &[&ago(s)])),
                    None => muted(ui, "Not scanned yet. A scan interrupts Wi-Fi for a moment."),
                }
            });
            for r in list(v, "radios") {
                ui.add_space(10.0);
                radio_card(ui, r);
            }
        }
    }
    // the router's networks and their stations, as before
    if st.sample {
        ui.add_space(14.0);
        sample::access_points(ui, sim);
    } else if sim.real.is_some() {
        ui.add_space(14.0);
        super::router_hw::content(ui, sim, st, 1);
    }
}

/// Networks on the radio's own channel; `None` while it was not scanned.
fn same_channel(r: &Value) -> Option<usize> {
    let channel = r["channel"].as_u64()?;
    Some(r["neighbours"].as_array()?.iter().filter(|n| n["channel"].as_u64() == Some(channel)).count())
}

fn radio_card(ui: &mut Ui, r: &Value) {
    let p = pal(ui);
    card(ui, |ui| {
        ui.horizontal(|ui| {
            title(ui, r["band"].as_str().unwrap_or_else(|| word(r, "name")));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| muted(ui, word(r, "name")));
        });
        kv(ui, "Channel", val(ui, whole(&r["channel"], "")));
        kv(ui, "Width", raw_val(ui, r["width"].as_str().unwrap_or(NONE)));
        kv(ui, "Transmit power", val(ui, whole(&r["txpower_dbm"], "dBm")));
        kv(ui, "Noise", val(ui, whole(&r["noise_dbm"], "dBm")));
        kv(ui, "Link rate", val(ui, rate(&r["bitrate_mbps"])));
        kv(ui, "Networks on the same channel", val(ui, same_channel(r).map_or_else(|| NONE.into(), |n| n.to_string())));
        let neighbours = list(r, "neighbours");
        if r["neighbours"].is_null() {
            return;
        }
        if neighbours.is_empty() {
            return muted(ui, "No other networks were heard.");
        }
        ui.add_space(8.0);
        spectrum(ui, r, neighbours);
        ui.add_space(6.0);
        let mut sorted: Vec<&Value> = neighbours.iter().collect();
        sorted.sort_by_key(|n| -n["signal_dbm"].as_i64().unwrap_or(-200));
        egui::Grid::new(("neighbours", word(r, "name"))).num_columns(4).min_col_width(80.0).spacing([20.0, 4.0]).show(ui, |ui| {
            for h in ["Name", "BSSID", "Channel", "Signal"] {
                th(ui, h);
            }
            ui.end_row();
            for n in sorted.into_iter().take(12) {
                let name = word(n, "ssid");
                ui.label(raw(if name.is_empty() { NONE } else { name }, 13.0, p.ink));
                ui.label(raw(word(n, "bssid"), 12.0, p.ink2));
                ui.label(raw(whole(&n["channel"], ""), 13.0, p.ink2));
                ui.label(raw(whole(&n["signal_dbm"], "dBm"), 13.0, p.ink2));
                ui.end_row();
            }
        });
    });
}

/// The networks heard, each a hill over its channel, as high as it is loud.
fn spectrum(ui: &mut Ui, r: &Value, neighbours: &[Value]) {
    let p = pal(ui);
    let own = r["channel"].as_u64();
    let channels = neighbours.iter().filter_map(|n| n["channel"].as_u64()).chain(own);
    let (lo, hi) = channels.fold((u64::MAX, 0), |(lo, hi), c| (lo.min(c), hi.max(c)));
    if lo > hi {
        return;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 110.0), Sense::hover());
    chart_grid(ui.painter(), ui, rect);
    let (lo, hi) = (lo as f32 - 4.0, hi as f32 + 4.0);
    let x = |c: f32| rect.left() + (c - lo) / (hi - lo) * rect.width();
    let base = rect.bottom() - 14.0;
    let hill = |channel: f32, dbm: f32, color: egui::Color32, width: f32| {
        let height = ((dbm + 100.0) / 70.0).clamp(0.05, 1.0) * (base - rect.top());
        let points = vec![pos2(x(channel - 2.0), base), pos2(x(channel - 1.0), base - height), pos2(x(channel + 1.0), base - height), pos2(x(channel + 2.0), base)];
        ui.painter().add(egui::Shape::line(points, egui::Stroke::new(width, color)));
    };
    for n in neighbours {
        if let (Some(c), Some(dbm)) = (n["channel"].as_u64(), n["signal_dbm"].as_f64()) {
            hill(c as f32, dbm as f32, p.ink3, 1.0);
        }
    }
    if let Some(c) = own {
        // ours has no signal of its own to show: full height
        hill(c as f32, -30.0, p.blue, 2.0);
    }
    let mut marked: Vec<u64> = neighbours.iter().filter_map(|n| n["channel"].as_u64()).chain(own).collect();
    marked.sort_unstable();
    marked.dedup();
    let mut last = f32::MIN;
    for c in marked {
        if x(c as f32) - last > 24.0 {
            last = x(c as f32);
            ui.painter().text(pos2(last, base + 8.0), egui::Align2::CENTER_CENTER, c.to_string(), egui::FontId::proportional(10.5), p.ink3);
        }
    }
}

// ---- actions

fn dialogs(ui: &mut Ui, st: &mut State) {
    let (title, text, yes) = match &st.hardware.ask {
        Some(Ask::Fan("auto", _)) => ("Change the fan", tr("Give the fan back to the machine?"), "Automatic"),
        Some(Ask::Fan("full", _)) => ("Change the fan", tr("Run the fan at full speed?"), "Full speed"),
        Some(Ask::Fan(_, duty)) => ("Change the fan", trf("Run the fan at a fixed {}%? It goes back to automatic when the machine gets hot.", &[&duty.unwrap_or(0).to_string()]), "Fixed speed"),
        Some(Ask::Governor(g)) => ("Change the CPU frequency", trf("Use the governor {}? It is not kept after a restart.", &[g]), "Apply"),
        Some(Ask::Delete(_, name)) => ("Delete this service", trf("Delete {} from the list?", &[name]), "Delete"),
        None => ("", String::new(), ""),
    };
    let danger = matches!(st.hardware.ask, Some(Ask::Delete(..)));
    let answer = confirm(ui.ctx(), egui::Id::unique("hardware-confirm"), st.hardware.ask.is_some(), title, &text, yes, danger);
    let Some(answer) = answer else { return };
    let Some(ask) = st.hardware.ask.take() else { return };
    if answer {
        send(st, ask);
    }
}

/// Sends what the user said yes to.
fn send(st: &mut State, ask: Ask) {
    if st.sample {
        st.hardware.sample.apply(&ask);
        return;
    }
    match ask {
        Ask::Fan(mode, duty) => st.agent.post_confirmed("/api/hardware/fan", json!({"mode": mode, "duty": duty}), "hardware.fan", mode),
        Ask::Governor(g) => st.agent.post_confirmed("/api/hardware/governor", json!({"governor": g}), "hardware.governor", &g),
        Ask::Delete(id, _) => st.agent.post_confirmed("/api/hardware/services/delete", json!({"id": id}), "hardware.service.delete", &id.to_string()),
    };
}

fn run(sim: &Sim, st: &mut State, act: Act) {
    st.hardware.error = None;
    match act {
        Act::Ask(ask) => st.hardware.ask = Some(ask),
        Act::Scan if st.sample => st.hardware.sample.scan(sim),
        Act::Scan => {
            st.agent.post("/api/hardware/scan", json!({}));
        }
        Act::Save(service) if st.sample => st.hardware.sample.save(service),
        Act::Save(service) => {
            st.agent.post("/api/hardware/services", service);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_not_measured_is_a_dash() {
        let port = json!({"name": "lan1"});
        assert_eq!((speed(&port), errors(&port), rate(&port["rx_mbps"]), whole(&port["rpm"], "rpm")), ("—".into(), None, "—".into(), "—".into()));
        assert_eq!(speed(&json!({"speed_mbps": 2500, "duplex": "full"})), "2.5 Gbps");
        assert_eq!(same_channel(&json!({"channel": 36, "neighbours": null})), None);
    }

    #[test]
    fn the_ports_are_centred_as_a_group() {
        let row = |n| (0..n).map(|i| socket_x(100.0, i, n, 74.0)).collect::<Vec<_>>();
        assert_eq!(row(1), [100.0]);
        assert_eq!(row(2), [63.0, 137.0]);
        assert_eq!(row(3), [26.0, 100.0, 174.0]);
        // six ports where five fit: a full row and one in the middle below
        assert_eq!((per_row(5.0 * 66.0 + 4.0 * 8.0, 8.0), per_row(10.0, 8.0)), (5, 1));
    }

    #[test]
    fn upload_goes_up_on_every_port() {
        assert_eq!(directions(&json!([1.0, 2.0]), false), (Some(1.0), Some(2.0)));
        assert_eq!(directions(&json!([1.0, 2.0]), true), (Some(2.0), Some(1.0)));
        assert_eq!(directions(&Value::Null, true), (None, None));
    }

    #[test]
    fn the_sample_home_has_every_part() {
        let mut sim = Sim::new();
        sim.time = 100.0;
        let mut s = sample::Sample::default();
        s.scan(&sim);
        let d = s.data(&sim, "eth0");
        assert!(!list(d.status.as_ref().unwrap(), "ports").is_empty());
        assert!(!list(&d.history.unwrap(), "samples").is_empty());
        assert!(!list(&d.radio.unwrap()["radios"][0], "neighbours").is_empty());
    }
}
