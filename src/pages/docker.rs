//!
//! Three sources: the made-up sample home, the router agent (everything the page can show), and
//! the router's own list over ubus, which is used while there is no agent's answer.
use super::body;
use crate::clock::Instant;
use crate::i18n::{tr, trf};
use crate::openwrt::{protection, Cmd};
use crate::sim::{hash, Sim};
use crate::theme::{pal, Pal};
use crate::widgets::*;
use crate::State;
use egui::{pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, Sense, Ui, UiBuilder};
use serde_json::{json, Value};
use std::time::Duration;

const ACTION_PATH: &str = "/api/docker/action";
/// How long a first press of Stop or Restart waits for the second.
const ARMED: Duration = Duration::from_secs(5);
/// Longer than the agent link waits for an answer.
const BUSY: Duration = Duration::from_secs(65);
/// Steps of the trend: a day in five minutes.
const STEPS: usize = 288;

/// What the page remembers between two frames.
#[derive(Default)]
pub struct View {
    /// 0 all, 1 running, 2 stopped.
    filter: usize,
    /// Name of the container whose details are open.
    open: Option<String>,
    tab: usize,
    armed: Option<(String, &'static str, Instant)>,
    busy: Option<(String, &'static str, Instant)>,
    error: Option<String>,
    paused: bool,
    /// The lines shown, and whose they are.
    logs: (String, Vec<String>),
    host: String,
    upstream: String,
    /// The request for the snippet that was asked for last.
    snippet: Option<String>,
    copied: bool,
}

impl View {
    pub fn open(&mut self, name: &str) {
        *self = View { open: Some(name.into()), filter: 0, ..View::default() };
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Sample,
    Agent,
    Router,
}

#[derive(Clone, Copy, PartialEq)]
enum Run {
    Running,
    Restarting,
    Stopped,
}

struct Row {
    name: String,
    id: String,
    image: String,
    run: Run,
    /// Docker's own words, e.g. `Up 3 hours (healthy)`.
    status: String,
    /// Docker's port list, e.g. `0.0.0.0:8080->80/tcp`.
    ports: String,
    network: String,
    stack: String,
    cpu: Option<f32>,
    /// Bytes.
    mem: Option<u64>,
}

fn rows_of_agent(v: &Value) -> Vec<Row> {
    let word = |c: &Value, k: &str| c[k].as_str().unwrap_or("").to_string();
    v["containers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| Row {
            name: word(c, "name"),
            id: word(c, "id"),
            image: word(c, "image"),
            run: match c["state"].as_str() {
                Some("running") => Run::Running,
                Some("restarting") => Run::Restarting,
                _ => Run::Stopped,
            },
            status: word(c, "status"),
            ports: word(c, "ports"),
            network: word(c, "network"),
            stack: word(c, "stack"),
            cpu: c["cpu"].as_f64().map(|v| v as f32),
            mem: c["mem"].as_u64(),
        })
        .collect()
}

fn rows_of_sim(sim: &Sim, t: f64) -> Vec<Row> {
    sim.containers
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let made_up = !c.live && c.running;
            Row {
                name: c.name.into(),
                id: if c.live { String::new() } else { format!("{:012x}", (hash(i as u64 + 1) * 1.0e12) as u64) },
                image: c.image.into(),
                run: if c.running { Run::Running } else { Run::Stopped },
                status: if c.live { c.uptime.into() } else if c.running { c.uptime.into() } else { String::new() },
                ports: if c.port.is_empty() { String::new() } else if c.live { format!(":{}", c.port) } else { format!("0.0.0.0:{0}->{0}/tcp", c.port) },
                network: if c.live { String::new() } else { "bridge".into() },
                stack: String::new(),
                cpu: made_up.then(|| c.cpu * (0.8 + 0.4 * hash(t as u64 + i as u64))),
                mem: made_up.then(|| c.mem as u64 * 1_048_576),
            }
        })
        .collect()
}

fn mem_text(bytes: Option<u64>) -> String {
    match bytes {
        None => "—".into(),
        Some(b) if b >= 1 << 30 => format!("{:.2} GB", b as f64 / (1u64 << 30) as f64),
        Some(b) => format!("{} MB", b >> 20),
    }
}

fn cpu_text(cpu: Option<f32>) -> String {
    cpu.map_or_else(|| "—".into(), |c| format!("{c:.1}%"))
}

/// The ports to reach it by, the published one where there is one.
fn short_ports(ports: &str) -> String {
    let mut all: Vec<String> = Vec::new();
    for entry in ports.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let (published, inside) = entry.split_once("->").unwrap_or(("", entry));
        let port = if published.is_empty() { inside.split('/').next() } else { published.rsplit(':').next() };
        let port = format!(":{}", port.unwrap_or("").trim_start_matches(':'));
        if !all.contains(&port) {
            all.push(port);
        }
    }
    all.join(" ")
}

/// The first TCP port published to more than the router itself.
fn web_port(ports: &str) -> Option<u16> {
    ports.split(',').find_map(|entry| {
        let (published, inside) = entry.trim().split_once("->")?;
        let (address, port) = published.rsplit_once(':')?;
        let local = address.starts_with("127.") || address == "::1" || address == "[::1]";
        (inside.ends_with("/tcp") && !local).then(|| port.parse().ok()).flatten()
    })
}

/// The name or address of the machine the containers run on.
fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, r)| r).split('/').next()?;
    let rest = rest.rsplit('@').next()?;
    let host = match rest.strip_prefix('[') {
        Some(v6) => format!("[{}]", v6.split(']').next()?),
        None => rest.split(':').next()?.to_string(),
    };
    (!host.is_empty()).then_some(host)
}

fn web_url(st: &State, source: Source, ports: &str) -> Option<String> {
    let port = web_port(ports)?;
    let host = match source {
        Source::Sample => Some("192.0.2.1".to_string()),
        #[cfg(target_arch = "wasm32")]
        Source::Agent if st.web => crate::webapp::address::hostname(),
        Source::Agent => host_of(&st.agent_url),
        Source::Router => None,
    }?;
    Some(format!("http://{host}:{port}/"))
}

fn unit(word: &str) -> Option<String> {
    let u = match word.trim_end_matches('s') {
        "second" => "sec",
        "minute" => "min",
        "hour" => "hr",
        "day" => "d",
        "week" => "wk",
        "month" => "mo",
        "year" => "yr",
        _ => return None,
    };
    Some(tr(u))
}

/// `3 hours`, `About a minute` and the like, translated.
fn span(words: &[&str]) -> Option<(String, String)> {
    let words = words.strip_prefix(&["About"]).unwrap_or(words);
    let [n, u] = words else { return None };
    let n = if *n == "a" || *n == "an" { "1".into() } else { n.parse::<u32>().ok()?.to_string() };
    Some((n, unit(u)?))
}

/// Docker's status as a short time. What is not understood stays as it is.
fn uptime(status: &str) -> String {
    let clean = status.split(" (health").next().unwrap_or("").trim_end_matches(" (healthy)").trim_end_matches(" (unhealthy)").trim();
    let words: Vec<&str> = clean.split_whitespace().collect();
    let text = match words.as_slice() {
        [] => Some("—".into()),
        ["Up", "Less", "than", "a", "second"] => Some(tr("Just now")),
        ["Up", rest @ ..] => span(rest).map(|(n, u)| format!("{n} {u}")),
        ["Exited", _, rest @ .., "ago"] => span(rest).map(|(n, u)| trf("Exited {} {} ago", &[&n, &u])),
        ["Restarting", ..] => Some(tr("Restarting")),
        ["Created"] => Some(tr("Not started")),
        _ => None,
    };
    text.unwrap_or_else(|| clean.into())
}

fn state_text(run: Run) -> &'static str {
    match run {
        Run::Running => "Running",
        Run::Restarting => "Restarting",
        Run::Stopped => "Stopped",
    }
}

fn state_colors(p: &Pal, run: Run) -> (Color32, Color32) {
    match run {
        Run::Running => (p.ok, p.subtle),
        Run::Restarting => (p.warn, p.subtle),
        Run::Stopped => (p.ink3, p.subtle),
    }
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    let t = ui.ctx().input(|i| i.time);
    ui.ctx().request_repaint_after(Duration::from_secs(1));

    let mut problem = None;
    let (rows, source) = if st.sample {
        (Some(rows_of_sim(sim, sim.time)), Source::Sample)
    } else {
        let answer = match st.agent.get("/api/docker/list", Duration::from_secs(4)) {
            crate::agent::Reply::Ready(v) if v["available"] == false => Err(v["reason"].as_str().map(String::from)),
            crate::agent::Reply::Ready(v) => Ok(rows_of_agent(v)),
            crate::agent::Reply::Failed(e) => Err(Some(e.to_string())),
            _ => Err(None),
        };
        match answer {
            Ok(rows) => (Some(rows), Source::Agent),
            Err(why) => {
                problem = why;
                let from_router = sim.real.as_ref().is_some_and(|r| r.snap.containers.is_some());
                (from_router.then(|| rows_of_sim(sim, sim.time)), Source::Router)
            }
        }
    };

    finish_actions(st, t);
    let mut pressed: Option<(String, &'static str)> = None;
    body(ui, |ui| {
        if let Some(why) = &problem {
            ui.label(raw(super::messages::error(why), 13.0, p.bad));
            ui.add_space(6.0);
        }
        let Some(rows) = &rows else {
            muted(ui, if problem.is_some() { "Containers are not being reported right now." } else { "Loading…" });
            return;
        };
        let running = rows.iter().filter(|r| r.run == Run::Running).count();
        let cpu: Vec<f32> = rows.iter().filter_map(|r| r.cpu).collect();
        let mem: Vec<u64> = rows.iter().filter_map(|r| r.mem).collect();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            ui.label(rt(trf("{} / {} running", &[&running.to_string(), &rows.len().to_string()]), 18.0, p.ink).strong());
            if !cpu.is_empty() {
                ui.label(raw(format!("CPU {:.1}%", cpu.iter().sum::<f32>()), 12.5, p.ink2));
                ui.label(rt(trf("Memory {}", &[&mem_text(Some(mem.iter().sum()))]), 12.5, p.ink2));
            }
        });
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            seg(ui, &mut st.docker.filter, &["All", "Running", "Stopped"], false);
            crate::widgets_controls::search_field(ui, &mut st.docker_filter, "Filter containers", 220.0);
        });
        if let Some(e) = &st.docker.error {
            ui.label(raw(e.as_str(), 13.0, p.bad));
        }
        ui.add_space(10.0);
        let q = st.docker_filter.trim().to_lowercase();
        let filter = st.docker.filter;
        let shown: Vec<&Row> = rows
            .iter()
            .filter(|r| (filter != 1 || r.run == Run::Running) && (filter != 2 || r.run != Run::Running))
            .filter(|r| q.is_empty() || format!("{} {} {} {}", r.name, r.image, r.stack, r.ports).to_lowercase().contains(&q))
            .collect();
        card(ui, |ui| {
            if shown.is_empty() {
                muted(ui, "No matching containers");
            } else {
                list(ui, st, source, &shown, &mut pressed);
            }
        });
    });

    if let (Some(rows), Some(name)) = (&rows, st.docker.open.clone()) {
        if let Some(row) = rows.iter().find(|r| r.name == name) {
            details(ui, sim, st, source, row, &mut pressed);
        } else {
            st.docker.open = None;
        }
    }
    if let Some((name, action)) = pressed {
        press(sim, st, source, name, action, t);
    }
}

/// Takes in the agent's answer to an action.
fn finish_actions(st: &mut State, t: f64) {
    if st.docker.armed.as_ref().is_some_and(|a| a.2.elapsed() >= ARMED) {
        st.docker.armed = None;
    }
    let Some((name, action, since)) = st.docker.busy.clone() else { return };
    while let Some(result) = st.agent.take_result(ACTION_PATH) {
        st.docker.busy = None;
        match result {
            Ok(_) => st.notify_toast(t, trf("{}: {} done", &[&name, &tr(label_of(action))])),
            Err(e) => st.docker.error = Some(format!("{} {}", trf("{} was not completed. Try again.", &[&name]), super::messages::error(&e))),
        }
    }
    if st.docker.busy.is_some() && since.elapsed() >= BUSY {
        st.docker.busy = None;
        st.docker.error = Some(trf("{} was not completed. Try again.", &[&name]));
    }
}

fn label_of(action: &str) -> &'static str {
    match action {
        "start" => "Start",
        "stop" => "Stop",
        _ => "Restart",
    }
}

/// A button was pressed. Stop and Restart take a second press.
fn press(sim: &mut Sim, st: &mut State, source: Source, name: String, action: &'static str, t: f64) {
    if action != "start" {
        let second = st.docker.armed.as_ref().is_some_and(|(n, a, _)| *n == name && *a == action);
        if !second {
            st.docker.armed = Some((name, action, Instant::now()));
            return;
        }
    }
    st.docker.armed = None;
    st.docker.error = None;
    let cmd = Cmd::Docker { name: name.clone(), action: action.into() };
    match source {
        Source::Agent => {
            let body = json!({"name": name, "action": action, "confirmed": true});
            let sent = match action {
                "start" => st.agent.post(ACTION_PATH, body),
                _ => st.agent.post_confirmed(ACTION_PATH, body, &format!("docker.{action}"), &name),
            };
            if sent {
                st.docker.busy = Some((name, action, Instant::now()));
            }
        }
        Source::Sample => {
            if let Some(c) = sim.containers.iter_mut().find(|c| c.name == name) {
                c.running = action != "stop";
            }
            st.cmds.push(cmd);
            st.notify_toast(t, trf("{}: {} done", &[&name, &tr(label_of(action))]));
        }
        Source::Router => st.cmds.push(cmd),
    }
}

/// The buttons of one container, from right to left.
fn actions(ui: &mut Ui, st: &State, source: Source, r: &Row, pressed: &mut Option<(String, &'static str)>) {
    let locked = protection(&r.name) == "locked";
    let busy = st.docker.busy.is_some();
    let armed = |a: &str| st.docker.armed.as_ref().is_some_and(|x| x.0 == r.name && x.1 == a);
    let mut one = |ui: &mut Ui, text: &str, action: &'static str, primary: bool, on: bool| {
        let resp = ui.add_enabled_ui(on && !busy, |ui| button(ui, text, primary)).inner;
        let resp = if !on { resp.on_disabled_hover_text(tr("The management entry is protected.")) } else { resp };
        if resp.clicked() {
            *pressed = Some((r.name.clone(), action));
        }
    };
    if r.run == Run::Stopped {
        one(ui, "Start", "start", true, true);
    } else {
        one(ui, if armed("stop") { "Confirm stop" } else { "Stop" }, "stop", false, !locked);
    }
    one(ui, if armed("restart") { "Confirm restart" } else { "Restart" }, "restart", false, !locked);
    if let Some(url) = web_url(st, source, &r.ports) {
        if link(ui, "Open").on_hover_text(tr("Open web UI")).clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
    }
}

/// Text in a cell of the table, cut to fit.
fn cell(ui: &Ui, rect: Rect, text: &str, size: f32, color: Color32) {
    let text = fit(ui, text, size, rect.width() - 8.0);
    ui.painter().text(pos2(rect.left(), rect.center().y), Align2::LEFT_CENTER, text, FontId::proportional(size), color);
}

fn list(ui: &mut Ui, st: &mut State, source: Source, rows: &[&Row], pressed: &mut Option<(String, &'static str)>) {
    let p = pal(ui);
    let width = ui.available_width();
    if width < 860.0 {
        for r in rows {
            ui.horizontal(|ui| {
                dot(ui, state_colors(&p, r.run).0);
                if ui.add(egui::Label::new(raw(r.name.as_str(), 14.0, p.ink).strong()).truncate().sense(Sense::click())).clicked() {
                    st.docker.open(&r.name);
                }
            });
            ui.add(egui::Label::new(raw(r.image.as_str(), 12.0, p.ink3)).truncate());
            let load = if r.run == Run::Running && r.cpu.is_some() { format!("{} · {}", cpu_text(r.cpu), mem_text(r.mem)) } else { tr(state_text(r.run)) };
            ui.label(raw(format!("{load} · {} · {}", short_ports(&r.ports), uptime(&r.status)), 12.0, p.ink2));
            ui.horizontal_wrapped(|ui| {
                actions(ui, st, source, r, pressed);
                if link(ui, "Details").clicked() {
                    st.docker.open(&r.name);
                }
            });
            hline(ui);
        }
        return;
    }
    // shares of the width; the buttons get the rest
    const COLUMNS: [(&str, f32); 6] = [("Name", 0.24), ("Status", 0.09), ("CPU", 0.07), ("Memory", 0.09), ("Port mappings", 0.10), ("Uptime", 0.11)];
    let split = |rect: Rect| {
        let mut x = rect.left();
        COLUMNS.map(|(_, share)| {
            let r = Rect::from_min_size(pos2(x, rect.top()), vec2(width * share, rect.height()));
            x = r.right();
            r
        })
    };
    let (head, _) = ui.allocate_exact_size(vec2(width, 22.0), Sense::hover());
    for (r, (name, _)) in split(head).into_iter().zip(COLUMNS) {
        cell(ui, r, &tr(name), 12.0, p.ink3);
    }
    hline(ui);
    for r in rows {
        let (rect, resp) = ui.allocate_exact_size(vec2(width, 46.0), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(rect, 8.0, p.hover);
        }
        if resp.clicked() {
            st.docker.open(&r.name);
        }
        let [name, state, cpu, mem, ports, up] = split(rect);
        cell(ui, Rect::from_min_max(name.min, pos2(name.right(), name.center().y + 4.0)), &r.name, 13.5, p.ink);
        cell(ui, Rect::from_min_max(pos2(name.left(), name.center().y - 4.0), name.max), &r.image, 11.5, p.ink3);
        cell(ui, state, &tr(state_text(r.run)), 12.5, state_colors(&p, r.run).0);
        let live = r.run == Run::Running;
        cell(ui, cpu, &cpu_text(r.cpu.filter(|_| live)), 12.5, p.ink);
        cell(ui, mem, &mem_text(r.mem.filter(|_| live)), 12.5, p.ink);
        cell(ui, ports, &short_ports(&r.ports), 12.0, p.ink2);
        cell(ui, up, &uptime(&r.status), 12.0, p.ink3);
        let rest = Rect::from_min_max(pos2(up.right(), rect.top()), rect.max);
        let mut child = ui.new_child(UiBuilder::new().id_salt(("docker_actions", &r.name)).max_rect(rest).layout(Layout::right_to_left(Align::Center)));
        actions(&mut child, st, source, r, pressed);
    }
}

fn details(ui: &mut Ui, sim: &Sim, st: &mut State, source: Source, r: &Row, pressed: &mut Option<(String, &'static str)>) {
    let p = pal(ui);
    let screen = ui.ctx().content_rect().size();
    let phone = screen.x < 600.0;
    let width = if phone { screen.x - 24.0 } else { (screen.x - 80.0).min(760.0) };
    let height = if phone { screen.y - 40.0 } else { (screen.y - 80.0).min(620.0) };
    let caddy = r.name.to_lowercase().contains("caddy");
    if st.docker.tab > 2 && !caddy {
        st.docker.tab = 0;
    }
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::unique("docker_details")).show(ui.ctx(), |ui| {
        ui.set_width(width);
        ui.set_height(height);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = button(ui, "Close", false).clicked();
                actions(ui, st, source, r, pressed);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    dot(ui, state_colors(&p, r.run).0);
                    ui.add(egui::Label::new(raw(r.name.as_str(), 17.0, p.ink).strong()).truncate());
                });
            });
        });
        ui.add(egui::Label::new(raw(r.image.as_str(), 12.0, p.ink3)).truncate());
        if protection(&r.name) == "locked" {
            muted(ui, "Management entry. It cannot be stopped or restarted here.");
        } else if protection(&r.name) == "guarded" {
            muted(ui, "Core home service: stopping it affects the household.");
        }
        if let Some(e) = &st.docker.error {
            ui.label(raw(e.as_str(), 13.0, p.bad));
        }
        ui.add_space(6.0);
        let mut tabs = vec!["Trend", "Config", "Logs"];
        if caddy {
            tabs.push("Routes");
        }
        seg(ui, &mut st.docker.tab, &tabs, false);
        if !r.id.is_empty() {
            ui.label(raw(format!("ID {}", r.id), 11.0, p.ink3));
        }
        ui.add_space(6.0);
        if source == Source::Router {
            muted(ui, "Details need the router agent. Set its address in Settings.");
            return;
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(st.docker.tab == 2).show(ui, |ui| match st.docker.tab {
            0 => trend(ui, st, source, r),
            1 => config(ui, st, source, r),
            2 => logs(ui, sim, st, source, r),
            _ => routes(ui, st, source, r),
        });
    });
    if close || modal.should_close() {
        st.docker.open = None;
    }
}

/// The answer of the agent, or what to show instead of it.
fn ask(ui: &mut Ui, st: &mut State, path: &str, every: Duration) -> Option<Value> {
    let p = pal(ui);
    match st.agent.get(path, every) {
        crate::agent::Reply::Ready(v) if v["available"] == false => {
            ui.label(raw(super::messages::error(v["reason"].as_str().unwrap_or("Not available")), 13.0, p.ink3));
            None
        }
        crate::agent::Reply::Ready(v) => Some(v.clone()),
        crate::agent::Reply::Failed(e) => {
            ui.label(raw(super::messages::error(e), 13.0, p.bad));
            None
        }
        _ => {
            muted(ui, "Loading…");
            None
        }
    }
}

/// One bar per step, newest on the right. A step without a measurement stays empty.
fn bars(ui: &mut Ui, values: &[Option<f32>], color: Color32) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
    ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], egui::Stroke::new(1.0, p.hairline));
    let max = values.iter().flatten().fold(0.0f32, |a, b| a.max(*b));
    let step = rect.width() / values.len().max(1) as f32;
    for (i, v) in values.iter().enumerate() {
        let Some(v) = v else { continue };
        let h = if max > 0.0 { (v / max * (rect.height() - 2.0)).max(1.0) } else { 1.0 };
        let x = rect.left() + i as f32 * step;
        ui.painter().rect_filled(Rect::from_min_max(pos2(x, rect.bottom() - h), pos2(x + (step * 0.8).max(1.0), rect.bottom())), 0.0, color);
    }
}

fn trend(ui: &mut Ui, st: &mut State, source: Source, r: &Row) {
    let p = pal(ui);
    let (mut cpu, mut mem) = (vec![None; STEPS], vec![None; STEPS]);
    if source == Source::Sample {
        if let (Some(c), Some(m)) = (r.cpu, r.mem) {
            for i in 0..STEPS {
                let k = i as u64 + r.name.len() as u64 * 31;
                cpu[i] = Some(c * (0.5 + hash(k)));
                mem[i] = Some((m >> 20) as f32 * (0.9 + 0.2 * hash(k / 12)));
            }
        }
    } else {
        let Some(v) = ask(ui, st, &format!("/api/docker/history?name={}", r.name), Duration::from_secs(60)) else { return };
        for point in v["points"].as_array().into_iter().flatten() {
            let Some(i) = point["age_s"].as_u64().and_then(|a| (STEPS - 1).checked_sub((a / 300) as usize)) else { continue };
            cpu[i] = point["cpu"].as_f64().map(|v| v as f32);
            mem[i] = point["mem"].as_u64().map(|v| (v >> 20) as f32);
        }
    }
    ui.label(rt("Resource usage, last 24 hours", 13.5, p.ink).strong());
    muted(ui, "Sampled every 5 min");
    if cpu.iter().all(Option::is_none) {
        muted(ui, "No records yet");
        return;
    }
    let peak = |v: &[Option<f32>]| v.iter().flatten().fold(0.0f32, |a, b| a.max(*b));
    for (name, peak, values, color) in [("CPU", trf("Peak {}%", &[&format!("{:.1}", peak(&cpu))]), &cpu, p.blue), ("Memory", trf("Peak {} MB", &[&format!("{:.0}", peak(&mem))]), &mem, p.ok)] {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(rt(name, 12.5, p.ink2).strong());
            ui.label(raw(peak, 12.0, p.ink3));
        });
        bars(ui, values, color);
    }
    muted(ui, "24 hours ago");
}

fn config(ui: &mut Ui, st: &mut State, source: Source, r: &Row) {
    let p = pal(ui);
    let v = if source == Source::Sample {
        json!({"env_keys": ["APP_SECRET", "PATH", "TZ"], "volumes": [format!("/srv/{}:/config:rw", r.name)], "restart_policy": "unless-stopped", "restart_count": 0, "health": "healthy", "privileged": false, "mem_limit": null, "network": "bridge"})
    } else {
        match ask(ui, st, &format!("/api/docker/inspect?name={}", r.name), Duration::from_secs(30)) {
            Some(v) => v,
            None => return,
        }
    };
    let dash = |s: &str| if s.is_empty() { "—".to_string() } else { s.to_string() };
    let word = |k: &str| dash(v[k].as_str().unwrap_or(""));
    let row = |ui: &mut Ui, label: &str, value: String| {
        ui.horizontal(|ui| {
            ui.add_sized(vec2(150.0, 18.0), egui::Label::new(rt(label, 12.5, p.ink3)).truncate());
            ui.add(egui::Label::new(raw(value, 12.5, p.ink)).wrap());
        });
    };
    let limit = v["mem_limit"].as_u64().map_or_else(|| tr("No limit"), |m| mem_text(Some(m)));
    row(ui, "Image version", r.image.clone());
    row(ui, "Network mode", dash(v["network"].as_str().unwrap_or(&r.network)));
    row(ui, "Port mappings", dash(&r.ports));
    row(ui, "Container role", dash(&r.stack));
    row(ui, "Memory limit", limit);
    row(ui, "Restart policy", word("restart_policy"));
    row(ui, "Restarts", v["restart_count"].as_u64().map_or_else(|| "—".into(), |n| n.to_string()));
    row(ui, "Health check", word("health"));
    row(ui, "Permissions", v["privileged"].as_bool().map_or_else(|| "—".into(), |on| tr(if on { "Privileged" } else { "Not privileged" })));
    let all = |k: &str| v[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>();
    for (title, items) in [("Volumes ({})", all("volumes")), ("Environment ({})", all("env_keys"))] {
        ui.add_space(8.0);
        hline(ui);
        ui.label(rt(trf(title, &[&items.len().to_string()]), 12.5, p.ink2).strong());
        for item in &items {
            ui.add(egui::Label::new(raw(item.as_str(), 12.0, p.ink).monospace()).wrap());
        }
    }
}

fn logs(ui: &mut Ui, sim: &Sim, st: &mut State, source: Source, r: &Row) {
    let p = pal(ui);
    if st.docker.logs.0 != r.name {
        st.docker.logs = (r.name.clone(), Vec::new());
    }
    ui.horizontal(|ui| {
        muted(ui, if st.docker.paused { "Paused" } else { "Follow live" });
        if button(ui, if st.docker.paused { "Resume" } else { "Pause" }, false).clicked() {
            st.docker.paused = !st.docker.paused;
        }
    });
    if !st.docker.paused {
        if source == Source::Sample {
            st.docker.logs.1 = (0..8).rev().map(|k| format!("[{}] {} · request handled in {} ms", sim.clock(-(k as f64) * 37.0), r.name, 4 + (hash(r.name.len() as u64 * 9 + k) * 40.0) as u32)).collect();
        } else if let Some(v) = ask(ui, st, &format!("/api/docker/logs?name={}", r.name), Duration::from_secs(3)) {
            st.docker.logs.1 = v["lines"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
        } else {
            return;
        }
    }
    if st.docker.logs.1.is_empty() {
        muted(ui, "No logs");
    }
    for line in &st.docker.logs.1 {
        ui.add(egui::Label::new(raw(line.as_str(), 11.5, p.ink2).monospace()).wrap());
    }
}

/// For the query of a request.
fn encode(s: &str) -> String {
    s.trim().bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn routes(ui: &mut Ui, st: &mut State, source: Source, r: &Row) {
    let p = pal(ui);
    let v = if source == Source::Sample {
        json!({"routes": [{"hosts": ["media.example.com"], "upstreams": ["192.0.2.10:8096"], "kind": "proxy"}, {"hosts": ["files.example.com"], "upstreams": [], "kind": "static"}]})
    } else {
        match ask(ui, st, &format!("/api/docker/caddy?name={}", r.name), Duration::from_secs(30)) {
            Some(v) => v,
            None => return,
        }
    };
    let all = |v: &Value| v.as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(" / ");
    let list = v["routes"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        muted(ui, "No routes found");
    }
    for route in &list {
        ui.label(raw(all(&route["hosts"]), 13.0, p.ink).strong());
        let to = match route["kind"].as_str() {
            Some("proxy") => all(&route["upstreams"]),
            Some("static") => tr("Static files"),
            Some("redirect") => tr("Redirect"),
            _ => "—".into(),
        };
        ui.label(raw(to, 12.0, p.ink3).monospace());
    }
    ui.add_space(10.0);
    hline(ui);
    ui.label(rt("Generate route snippet", 13.0, p.ink).strong());
    for (value, hint) in [(&mut st.docker.host, "Domain, e.g. nas.example.com"), (&mut st.docker.upstream, "Upstream, e.g. 127.0.0.1:5244")] {
        ui.add(egui::TextEdit::singleline(value).hint_text(tr(hint)).char_limit(253).desired_width(300.0));
    }
    let ready = !st.docker.host.trim().is_empty() && !st.docker.upstream.trim().is_empty();
    if ui.add_enabled_ui(ready, |ui| button(ui, "Generate", false)).inner.clicked() {
        st.docker.copied = false;
        st.docker.snippet = Some(format!("/api/docker/caddy?name={}&host={}&upstream={}", r.name, encode(&st.docker.host), encode(&st.docker.upstream)));
    }
    let Some(path) = st.docker.snippet.clone() else { return };
    let v = if source == Source::Sample {
        json!({"snippet": format!("{} {{\n\treverse_proxy {}\n}}\n", st.docker.host.trim(), st.docker.upstream.trim()), "file": "/srv/caddy/Caddyfile"})
    } else {
        match ask(ui, st, &path, Duration::from_secs(3600)) {
            Some(v) => v,
            None => return,
        }
    };
    let snippet = v["snippet"].as_str().unwrap_or("");
    ui.add(egui::Label::new(raw(snippet, 12.0, p.ink).monospace()).wrap());
    if button(ui, if st.docker.copied { "Copied" } else { "Copy" }, false).clicked() {
        ui.ctx().copy_text(snippet.to_string());
        st.docker.copied = true;
    }
    muted(ui, &trf("Add it to {} yourself and reload Caddy", &[v["file"].as_str().unwrap_or("Caddyfile")]));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_and_times_are_read_from_dockers_words() {
        let ports = "0.0.0.0:8080->80/tcp, :::8080->80/tcp, 9000/tcp";
        assert_eq!((short_ports(ports), web_port(ports)), (":8080 :9000".to_string(), Some(8080)));
        assert_eq!(web_port("127.0.0.1:8080->80/tcp, ::1:81->81/tcp, 0.0.0.0:53->53/udp, 9000/tcp"), None);
        assert_eq!(uptime("Up 3 hours (healthy)"), "3 hr");
        assert_eq!(uptime("Up About an hour"), "1 hr");
        assert_eq!(uptime("Exited (0) 2 days ago"), "Exited 2 d ago");
        assert_eq!(uptime("12d 4h"), "12d 4h");
        assert_eq!(host_of("http://192.0.2.1:4180/").as_deref(), Some("192.0.2.1"));
        assert_eq!(host_of("http://[2001:db8::1]:4180").as_deref(), Some("[2001:db8::1]"));
        assert_eq!(encode("jellyfin:8096"), "jellyfin%3A8096");
    }
}
