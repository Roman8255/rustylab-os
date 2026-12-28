//! Hardware & radio: the front panel with a port inspector and its history, cooling, sensors,
//! machine reports. The parts that are new come from the router agent; what the router itself
//! reports (`router_hw.rs`) and the sample home's charts stay below them.

#[path = "hardware_sample.rs"]
mod sample;
#[path = "hardware_services.rs"]
mod services;
#[path = "hardware_ports.rs"]
mod ports;
#[path = "hardware_radio.rs"]
mod radio;

use super::body;
use crate::agent::Reply;
use crate::i18n::{tr, trf};
use crate::sim::Sim;
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::{confirm, slider};
use crate::State;
use egui::{pos2, vec2, Align, Layout, Rect, Sense, Ui};
use serde_json::{json, Value};
use std::time::Duration;

const POSTS: [&str; 5] = ["/api/hardware/scan", "/api/hardware/fan", "/api/hardware/governor", "/api/hardware/services", "/api/hardware/services/delete"];
const NONE: &str = "—";

/// What the page remembers between two frames.
#[derive(Default)]
pub struct View {
    port: Option<String>,
    duty: Option<f32>,
    ask: Option<Ask>,
    /// The band of the spectrum and the filter of the clients.
    band: usize,
    filter: usize,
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
        notices(ui, st, data.problem.as_deref());
        if tab == 0 {
            let why = missing(sim, st, &data);
            ports::show(ui, sim, st, ports::Tab { status: data.status.as_ref(), history: Some(data.history.as_ref()), missing: why }, &mut act);
            if st.sample {
                ui.add_space(14.0);
                sample::charts(ui, sim);
            }
            ui.add_space(14.0);
            services::card(ui, &mut st.hardware, data.services.as_ref(), &mut act);
        } else {
            radio::show(ui, sim, st, data.radio.as_ref(), &mut act);
        }
    });
    dialogs(ui, st);
    if let Some(act) = act {
        run(sim, st, act);
    }
}

/// The same page of a router without the agent: what the window app reads itself.
pub(super) fn without_agent(ui: &mut Ui, sim: &Sim, st: &mut State, tab: usize) {
    body(ui, |ui| {
        notices(ui, st, None);
        let none = Data::default();
        if sim.real.as_ref().is_none_or(|r| r.snap.hw.is_none()) {
            muted(ui, missing(sim, st, &none));
        } else if tab == 0 {
            let why = missing(sim, st, &none);
            ports::show(ui, sim, st, ports::Tab { status: None, history: None, missing: why }, &mut None);
        } else {
            radio::show(ui, sim, st, None, &mut None);
        }
        if !st.agent.is_on() {
            ui.add_space(14.0);
            muted(ui, "Port history, sensors, fan control, Wi-Fi scan and host services need the router agent. Set its address in Settings.");
        }
    });
}

fn notices(ui: &mut Ui, st: &State, problem: Option<&str>) {
    let p = pal(ui);
    for problem in [problem, st.hardware.error.as_deref()].into_iter().flatten() {
        ui.label(rt(tr(problem), 13.0, p.bad));
    }
    if let Some(e) = st.rt.as_ref().filter(|_| !st.sample).and_then(|(_, live)| live.error.as_ref()) {
        ui.label(rt(trf("Router problem: {}", &[e]), 13.0, p.bad));
    }
}

/// Why there are no ports to show.
fn missing(sim: &Sim, st: &State, data: &Data) -> &'static str {
    let real = sim.real.as_ref().filter(|_| !st.sample);
    match real.and_then(|r| r.snap.hw.as_ref()) {
        Some(hw) => match &hw.ports {
            Err(m) => super::router_hw::why(*m, "The router did not answer this question."),
            Ok(_) => "The router reports no physical ports.",
        },
        None if data.status.is_some() => "The router reports no physical ports.",
        None if real.is_some_and(|r| r.had_hw) => "Ports and Wi-Fi are not being reported right now.",
        None => "Waiting for the first reading…",
    }
}

/// another one.
fn section<R>(ui: &mut Ui, line: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    if line {
        hline(ui);
        ui.add_space(12.0);
    }
    let r = add(ui);
    ui.add_space(8.0);
    r
}

/// Two columns side by side, one under the other where the page is narrow.
fn two(ui: &mut Ui, st: &mut State, left: impl FnOnce(&mut Ui, &mut State), right: impl FnOnce(&mut Ui, &mut State)) {
    let gap = 14.0;
    if ui.available_width() < 900.0 {
        left(ui, st);
        ui.add_space(gap);
        return right(ui, st);
    }
    let width = (ui.available_width() - gap) / 2.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.x = 8.0;
            left(ui, st);
        });
        ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.x = 8.0;
            right(ui, st);
        });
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
    let shown = ((ui.available_width() / 3.0) as usize).clamp(1, samples.len());
    let recent = &samples[samples.len() - shown..];
    let peak = |upload: bool| recent.iter().filter_map(|s| { let (u, d) = directions(s, wan); if upload { u } else { d } }).reduce(f32::max);
    ui.horizontal(|ui| {
        ui.label(rt("Port traffic trend", 12.0, p.ink2));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            rl(ui, format!("↓ {}", rate_text(peak(false))), 11.0, p.down);
            rl(ui, format!("↑ {}", rate_text(peak(true))), 11.0, p.up);
            ui.label(rt("Peak", 11.0, p.ink3));
        });
    });
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 110.0), Sense::hover());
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

fn cooling(ui: &mut Ui, st: &mut State, status: &Value, sim: &Sim, act: &mut Option<Act>) {
    let (fan, cpu) = (&status["fan"], &status["cpu"]);
    section(ui, true, |ui| {
        title(ui, "Cooling & fan");
        ui.add_space(4.0);
        let fitted = fan["available"] == true;
        let hottest = list(status, "temperatures").iter().filter_map(|t| t["celsius"].as_f64()).reduce(f64::max).or_else(|| sim.real.as_ref().filter(|_| !st.sample).and_then(|r| r.snap.temp_c.map(f64::from)));
        let mut figures = vec![("Temperature", hottest.map_or_else(|| NONE.into(), |t| format!("{t:.0}°C"))), ("CPU frequency", whole(&cpu["mhz"], "MHz"))];
        if fitted {
            figures.push(("Fan", whole(&fan["rpm"], "rpm")));
            figures.push(("Fan power", whole(&fan["duty_pct"], "%")));
        }
        ui.columns(figures.len(), |cols| {
            for (ui, (label, value)) in cols.iter_mut().zip(figures) {
                let p = pal(ui);
                ui.vertical_centered(|ui| {
                    ui.add(egui::Label::new(rt(label, 11.0, p.ink3)).truncate());
                    ui.add(egui::Label::new(raw(value, 16.0, p.ink).strong()).truncate());
                });
            }
        });
        ui.add_space(10.0);
        if !fitted {
            muted(ui, "This machine reports no fan.");
        } else if fan["adjustable"] == true {
            let mut mode = match word(fan, "mode") {
                "manual" => 1,
                "full" => 2,
                _ => 0,
            };
            let min = fan["min_duty_pct"].as_f64().unwrap_or(35.0) as f32;
            let mut duty = st.hardware.duty.unwrap_or_else(|| fan["duty_pct"].as_f64().map_or(min, |d| d as f32)).clamp(min, 100.0);
            if seg(ui, &mut mode, &["Automatic", "Fixed speed", "Full speed"], true) {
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
        let governors: Vec<&str> = list(cpu, "governors").iter().filter_map(Value::as_str).collect();
        if !governors.is_empty() {
            ui.add_space(6.0);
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
        assert_eq!(whole(&port["rpm"], "rpm"), "—");
    }

    #[test]
    fn with_the_agent_the_page_stays_open_before_the_first_reading_of_the_ports() {
        let mut st = State::default();
        st.agent.connect("http://127.0.0.1:1", "pw");
        st.go(crate::Module::Hardware, 0);
        crate::pages::router::leave_empty_page(&Sim::empty(), &mut st);
        assert_eq!(st.module, crate::Module::Hardware);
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
