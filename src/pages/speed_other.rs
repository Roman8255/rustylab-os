//! The LAN and proxy tabs of the speed test.

use super::history::record_lan;
use super::lan::{self, Measured, Msg};
use super::hero::{self, Press, Run, Shown, Trace};
use super::internet_address;
use crate::agent::Reply;
use crate::clock::SystemTime;
use crate::i18n::{tr, trf};
use crate::icons::Icon;
use crate::sim::Sim;
use crate::speedtest::Part;
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::search_field;
use crate::State;
use egui::Ui;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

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

pub fn lan(ui: &mut Ui, sim: &Sim, st: &mut State) {
    let p = pal(ui);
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
    let run = match lan.running {
        _ if lan.rx.is_some() => {
            let (part, live) = lan.running.unwrap_or((Part::Latency, None));
            Run::Running(part, live)
        }
        _ if result.is_some() => Run::Done,
        _ => Run::Idle,
    };
    if lan.rx.is_some() {
        ui.ctx().request_repaint_after(Duration::from_millis(100));
    }
    let error = match &lan.result {
        Some(Err(e)) => Some(crate::pages::messages::error(e)),
        _ => None,
    };
    let missing = (!st.agent.is_on()).then(|| tr("Set the router agent's address in Settings."));
    let name = st.title().to_string();
    let model = sim.real.as_ref().map(|r| r.snap.model.clone()).filter(|m| !m.is_empty()).unwrap_or_else(|| "LAN".into());
    let target = st.agent.target();
    let r = result.unwrap_or_default();
    // the download is over once the upload runs: its last figure is the result
    let down = r.down.or_else(|| lan.trace[0].last().filter(|_| matches!(run, Run::Running(Part::Upload, _))).map(|s| s.0));
    let shown = Shown { stops: &hero::LAN_STOPS, run, down, up: r.up, latency: r.latency, jitter: r.jitter, trace: &lan.trace, error, missing, ready: target.is_some(), stoppable: true, target: &name };
    match hero::show(ui, &shown) {
        Some(Press::Stop) => {
            st.speed_page.lan.stop.store(true, Ordering::Relaxed);
            st.speed_page.lan = Lan::default();
        }
        Some(Press::Start) => {
            if let Some((url, password)) = target {
                let (tx, rx) = channel();
                let stop = Arc::new(AtomicBool::new(false));
                st.speed_page.lan = Lan { running: Some((Part::Latency, None)), rx: Some(rx), stop: stop.clone(), ..Lan::default() };
                let ctx = ui.ctx().clone();
                lan::start(url, password, lan::Plan::default(), stop, tx, move || ctx.request_repaint());
                ui.ctx().request_repaint();
            }
        }
        None => {}
    }
    hero::route(ui, (Icon::Laptop, &tr("This device"), &tr("Wi-Fi or cable")), (Icon::Disk, &name, &model), false);
    ui.add_space(14.0);
    ui.label(rt("Between this device and the router, over your Wi-Fi or cable.", 12.0, p.ink3));
}

/// The stage of a proxy test that cannot run: why, and what the router does know.
fn no_proxy(ui: &mut Ui, sim: &Sim, st: &State, why: String) {
    let trace = Trace::default();
    let shown = Shown { stops: &hero::WAN_STOPS, run: Run::Idle, down: None, up: None, latency: None, jitter: None, trace: &trace, error: None, missing: Some(why), ready: false, stoppable: false, target: "" };
    hero::show(ui, &shown);
    hero::route(ui, (Icon::Globe, &tr("Internet"), &internet_address(sim, st)), (Icon::Disk, &tr("No node available"), &tr("Proxy")), false);
    ui.add_space(14.0);
    muted(ui, "One node of the proxy, measured on the router through its speed test group.");
}

fn part_of(v: &Value) -> Option<(Part, Option<f32>)> {
    Some((Part::parse(v["part"].as_str()?)?, v["mbps"].as_f64().map(|n| n as f32)))
}

pub fn proxy(ui: &mut Ui, sim: &Sim, st: &mut State) {
    let p = pal(ui);
    let every = Duration::from_secs(if st.speed_page.proxy.was_running { 1 } else { 10 });
    let answer = match st.agent.get("/api/proxy-speedtest", every) {
        Reply::Ready(v) => Ok(v.clone()),
        Reply::Failed(e) => Err(e.to_string()),
        Reply::Off => Err("Set the router agent's address in Settings.".into()),
        Reply::Loading => return no_proxy(ui, sim, st, tr("Loading…")),
    };
    while let Some(result) = st.agent.take_result("/api/proxy-speedtest") {
        st.speed_page.proxy.error = result.err();
    }
    let v = match answer {
        Ok(v) if v["available"] != false => v,
        other => {
            let why = other.map_or_else(|e| e, |v| v["reason"].as_str().unwrap_or("").to_string());
            return no_proxy(ui, sim, st, crate::pages::messages::error(&why));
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
    let nodes: Vec<(String, Option<u64>)> = v["nodes"].as_array().into_iter().flatten()
        .map(|n| (n["name"].as_str().unwrap_or("").to_string(), n["delay"].as_u64())).collect();
    if !nodes.iter().any(|n| n.0 == view.node) {
        view.node = nodes.first().map(|n| n.0.clone()).unwrap_or_default();
    }
    let run = match running {
        Some((part, live)) => Run::Running(part, live),
        None if !v["result"].is_null() => Run::Done,
        None => Run::Idle,
    };
    let error = view.error.as_deref().or_else(|| v["error"].as_str()).map(crate::pages::messages::error);
    let ready = running.is_none() && !view.node.is_empty();
    // the node the numbers belong to, which is not always the one chosen for the next test
    let tested = v["node"].as_str().unwrap_or("");
    let shown = Shown { stops: &hero::WAN_STOPS, run, down: number("down"), up: number("up"), latency: number("latency"), jitter: None, trace: &view.trace, error, missing: None, ready, stoppable: false, target: tested };
    if hero::show(ui, &shown) == Some(Press::Start) {
        view.error = None;
        view.trace = Default::default();
        st.agent.post("/api/proxy-speedtest", json!({"node": view.node}));
    }
    let count = trf("Nodes available: {}", &[&nodes.len().to_string()]);
    let chosen = if view.node.is_empty() { tr("No node available") } else { view.node.clone() };
    let resp = hero::route(ui, (Icon::Globe, &tr("Proxy"), &count), (Icon::Disk, &chosen, &tr("Target node")), !nodes.is_empty());
    if let Some(resp) = resp {
        egui::Popup::menu(&resp).width(340.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(340.0);
            let group = v["group"].as_str().unwrap_or("");
            ui.label(raw(group, 14.0, p.ink).strong());
            search_field(ui, &mut view.query, "Search nodes", 340.0);
            let query = view.query.to_lowercase();
            egui::ScrollArea::vertical().id_salt("speed-nodes").max_height(240.0).show(ui, |ui| {
                for (name, delay) in nodes.iter().filter(|n| n.0.to_lowercase().contains(&query)) {
                    ui.horizontal(|ui| {
                        if ui.selectable_label(view.node == *name, raw(name.as_str(), 13.0, p.ink)).clicked() {
                            view.node = name.clone();
                            ui.close();
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let delay = delay.filter(|d| *d > 0).map_or("–".into(), |d| format!("{d} ms"));
                            ui.label(raw(delay, 12.0, p.ink3));
                        });
                    });
                }
            });
        });
    }
    ui.add_space(14.0);
    if !tested.is_empty() {
        ui.label(rt(trf("Node: {}", &[&tested]), 13.0, p.ink2));
    }
    muted(ui, "One node of the proxy, measured on the router through its speed test group.");
}
