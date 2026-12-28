//! The LAN and proxy tabs of the speed test.

use super::history::record_lan;
use super::lan::{self, Measured, Msg};
use super::{dial, num, trace};
use crate::agent::Reply;
use crate::clock::SystemTime;
use crate::i18n::trf;
use crate::speedtest::Part;
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::search_field;
use crate::State;
use egui::{vec2, Ui};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

type Trace = [Vec<(f32, SystemTime)>; 2];

#[derive(Default)]
pub struct Lan {
    running: Option<(Part, Option<f32>)>,
    rx: Option<Receiver<Msg>>,
    stop: Arc<AtomicBool>,
    result: Option<Result<Measured, String>>,
    trace: Trace,
}

#[derive(Default)]
pub struct Proxy {
    node: String,
    query: String,
    error: Option<String>,
    /// The test seen running, to read the history again when it ends.
    was_running: bool,
    trace: Trace,
}

fn results(ui: &mut Ui, down: Option<f32>, up: Option<f32>, latency: Option<f32>, jitter: Option<Option<f32>>) {
    let p = pal(ui);
    let ms = |v: Option<f32>| v.map_or("–".into(), |v| format!("{v:.1} ms"));
    let speed = |v: Option<f32>| if v.is_some() { format!("{} Mbps", num(v)) } else { num(v) };
    let mut all = vec![("Download", speed(down), p.down), ("Upload", speed(up), p.up), ("Latency", ms(latency), p.ink)];
    all.extend(jitter.map(|j| ("Jitter", ms(j), p.ink)));
    ui.horizontal(|ui| {
        let width = 130.0;
        ui.add_space((ui.available_width() - width * all.len() as f32).max(0.0) / 2.0);
        for (label, value, color) in all {
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.label(rt(label, 12.5, p.ink3));
                ui.label(rt(value, 20.0, color).strong());
            });
        }
    });
}

/// What the dial shows during a part.
fn showing(running: Option<(Part, Option<f32>)>, down: Option<f32>, ui: &Ui) -> (Option<f32>, &'static str, egui::Color32) {
    let p = pal(ui);
    match running {
        Some((Part::Latency, _)) => (None, "Testing latency", p.down),
        Some((Part::Download, live)) => (live, "Testing download", p.down),
        Some((Part::Upload, live)) => (live, "Testing upload", p.up),
        None if down.is_some() => (down, "Download", p.down),
        None => (None, "Ready", p.down),
    }
}

fn sample(trace: &mut Trace, part: Part, v: f32) {
    let i = match part {
        Part::Download => 0,
        Part::Upload => 1,
        Part::Latency => return,
    };
    if trace[i].len() < 600 {
        trace[i].push((v, SystemTime::now()));
    }
}

pub fn lan(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    muted(ui, "Between this device and the router, over your Wi-Fi or cable.");
    ui.add_space(18.0);
    let news: Vec<Msg> = st.speed_page.lan.rx.iter().flat_map(|rx| rx.try_iter()).collect();
    for msg in news {
        let lan = &mut st.speed_page.lan;
        match msg {
            Msg::Progress(part, live) => {
                lan.running = Some((part, live));
                if let Some(v) = live {
                    sample(&mut lan.trace, part, v);
                }
            }
            Msg::Done(result) => {
                (lan.running, lan.rx) = (None, None);
                lan.result = Some(result.clone());
                if let Ok(m) = result {
                    let trend = st.speed_page.lan.trace.clone();
                    record_lan(st, &m, &trend);
                }
            }
        }
    }
    let lan = &st.speed_page.lan;
    let result = lan.result.as_ref().and_then(|r| r.as_ref().ok()).copied();
    let (value, label, color) = showing(lan.running, result.and_then(|r| r.down), ui);
    let running = lan.rx.is_some();
    dial(ui, value, label, color, matches!(lan.running, Some((Part::Latency, _))));
    ui.add_space(8.0);
    if running {
        if button(ui, "Stop", false).clicked() {
            st.speed_page.lan.stop.store(true, Ordering::Relaxed);
            st.speed_page.lan = Lan::default();
        }
        ui.ctx().request_repaint_after(Duration::from_millis(100));
    } else {
        let target = st.agent.target();
        let word = if st.speed_page.lan.result.is_some() { "Run again" } else { "Start test" };
        if ui.add_enabled_ui(target.is_some(), |ui| button(ui, word, true)).inner.clicked() {
            if let Some((url, password)) = target {
                let (tx, rx) = channel();
                let stop = Arc::new(AtomicBool::new(false));
                st.speed_page.lan = Lan { running: Some((Part::Latency, None)), rx: Some(rx), stop: stop.clone(), ..Lan::default() };
                let ctx = ui.ctx().clone();
                lan::start(url, password, lan::Plan::default(), stop, tx, move || ctx.request_repaint());
            }
        }
        if !st.agent.is_on() {
            muted(ui, "Set the router agent's address in Settings.");
        }
    }
    ui.add_space(20.0);
    let lan = &st.speed_page.lan;
    if running || result.is_some() {
        trace(ui, &lan.trace);
        ui.add_space(14.0);
        let r = result.unwrap_or_default();
        results(ui, r.down, r.up, r.latency, Some(r.jitter));
    }
    if let Some(Err(e)) = &lan.result {
        ui.label(raw(crate::pages::messages::error(e), 13.0, p.bad));
    }
}

fn part_of(v: &Value) -> Option<(Part, Option<f32>)> {
    Some((Part::parse(v["part"].as_str()?)?, v["mbps"].as_f64().map(|n| n as f32)))
}

pub fn proxy(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    muted(ui, "One node of the proxy, measured on the router through its speed test group.");
    ui.add_space(14.0);
    let every = Duration::from_secs(if st.speed_page.proxy.was_running { 1 } else { 10 });
    let answer = match st.agent.get("/api/proxy-speedtest", every) {
        Reply::Ready(v) => Ok(v.clone()),
        Reply::Failed(e) => Err(e.to_string()),
        Reply::Off => Err("Set the router agent's address in Settings.".into()),
        Reply::Loading => {
            muted(ui, "Loading…");
            return;
        }
    };
    while let Some(result) = st.agent.take_result("/api/proxy-speedtest") {
        st.speed_page.proxy.error = result.err();
    }
    let v = match answer {
        Ok(v) if v["available"] != false => v,
        other => {
            let why = other.map_or_else(|e| e, |v| v["reason"].as_str().unwrap_or("").to_string());
            ui.label(raw(crate::pages::messages::error(&why), 13.0, p.ink2));
            return;
        }
    };
    let running = part_of(&v["running"]);
    let view = &mut st.speed_page.proxy;
    if view.was_running && running.is_none() {
        st.speed_page.history.reload();
    }
    let view = &mut st.speed_page.proxy;
    if !view.was_running && running.is_some() {
        view.trace = Default::default();
    }
    view.was_running = running.is_some();
    if running.is_some() {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
    if let Some((part, Some(live))) = running {
        // one sample for each new answer, not for each frame
        let last = view.trace[usize::from(part == Part::Upload)].last().map(|s| s.0);
        if last != Some(live) {
            sample(&mut view.trace, part, live);
        }
    }
    let number = |k: &str| v["result"][k].as_f64().map(|n| n as f32);
    let (value, label, color) = showing(running, number("down"), ui);
    dial(ui, value, label, color, matches!(running, Some((Part::Latency, _))));
    ui.add_space(8.0);
    let nodes: Vec<(String, Option<u64>)> = v["nodes"].as_array().into_iter().flatten()
        .map(|n| (n["name"].as_str().unwrap_or("").to_string(), n["delay"].as_u64())).collect();
    if !nodes.iter().any(|n| n.0 == view.node) {
        view.node = nodes.first().map(|n| n.0.clone()).unwrap_or_default();
    }
    let ready = running.is_none() && !view.node.is_empty();
    if ui.add_enabled_ui(ready, |ui| button(ui, if running.is_some() { "Testing…" } else { "Start test" }, true)).inner.clicked() {
        view.error = None;
        view.trace = Default::default();
        st.agent.post("/api/proxy-speedtest", json!({"node": view.node}));
    }
    ui.add_space(14.0);
    if let Some(node) = v["node"].as_str() {
        ui.label(rt(trf("Node: {}", &[node]), 13.0, p.ink2));
        ui.add_space(8.0);
    }
    if running.is_some() || !v["result"].is_null() {
        trace(ui, &view.trace);
        ui.add_space(14.0);
        results(ui, number("down"), number("up"), number("latency"), None);
    }
    for e in view.error.iter().map(String::as_str).chain(v["error"].as_str()) {
        ui.label(raw(crate::pages::messages::error(e), 13.0, p.bad));
    }
    ui.add_space(16.0);
    ui.allocate_ui_with_layout(vec2(420.0, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
        card(ui, |ui| {
            let group = v["group"].as_str().unwrap_or("");
            ui.label(raw(group, 14.0, p.ink).strong());
            search_field(ui, &mut view.query, "Search nodes", 390.0);
            let query = view.query.to_lowercase();
            egui::ScrollArea::vertical().id_salt("speed-nodes").max_height(240.0).show(ui, |ui| {
                for (name, delay) in nodes.iter().filter(|n| n.0.to_lowercase().contains(&query)) {
                    ui.horizontal(|ui| {
                        if ui.selectable_label(view.node == *name, raw(name.as_str(), 13.0, p.ink)).clicked() {
                            view.node = name.clone();
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let delay = delay.filter(|d| *d > 0).map_or("–".into(), |d| format!("{d} ms"));
                            ui.label(raw(delay, 12.0, p.ink3));
                        });
                    });
                }
            });
        });
    });
}
