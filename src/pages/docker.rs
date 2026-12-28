//!
//! Three sources: the made-up sample home, the router agent (everything the page can show), and
//! the router's own list over ubus, which is used while there is no agent's answer.
use super::body;
use super::kit;
use crate::clock::Instant;
use crate::i18n::{tr, trf};
use crate::icons::Icon;
use crate::openwrt::{protection, Cmd};
use crate::sim::{hash, Sim};
use crate::theme::{pal, Pal};
use crate::widgets::*;
use crate::State;
use egui::{pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, Response, Sense, Shape, Stroke, Ui, UiBuilder};
use serde_json::{json, Value};
use std::time::Duration;

#[path = "docker_logo.rs"]
mod logo;

const NO_DOCKER: &str = "Docker is not available on this router.";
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
        Run::Running => (p.ok, p.ok_soft),
        Run::Restarting => (p.warn, p.warn_soft),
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
        let Some(rows) = &rows else {
            missing(ui, sim, problem.as_deref());
            return;
        };
        if let Some(why) = &problem {
            ui.label(raw(super::messages::error(why), 13.0, p.bad));
            ui.add_space(6.0);
        }
        head(ui, st, rows);
        if let Some(e) = &st.docker.error {
            ui.label(raw(e.as_str(), 13.0, p.bad));
        }
        ui.add_space(14.0);
        let q = st.docker_filter.trim().to_lowercase();
        let filter = st.docker.filter;
        let shown: Vec<&Row> = rows
            .iter()
            .filter(|r| (filter != 1 || r.run == Run::Running) && (filter != 2 || r.run != Run::Running))
            .filter(|r| q.is_empty() || format!("{} {} {} {}", r.name, r.image, r.stack, r.ports).to_lowercase().contains(&q))
            .collect();
        list(ui, st, source, &shown, &mut pressed);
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

/// Title, the totals, then the filter and the search; the controls go below on a narrow page.
fn head(ui: &mut Ui, st: &mut State, rows: &[Row]) {
    let p = pal(ui);
    let running = rows.iter().filter(|r| r.run == Run::Running).count();
    let cpu: Vec<f32> = rows.iter().filter_map(|r| r.cpu).collect();
    let mem: Vec<u64> = rows.iter().filter_map(|r| r.mem).collect();
    let totals = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        ui.label(rt("Containers", 16.0, p.ink).strong());
        ui.label(raw(trf("{} / {} running", &[&running.to_string(), &rows.len().to_string()]), 12.5, p.ok).strong());
        if !cpu.is_empty() {
            ui.label(raw(format!("CPU {:.1}%", cpu.iter().sum::<f32>()), 12.5, p.ink2));
            ui.label(raw(trf("Memory {}", &[&mem_text(Some(mem.iter().sum()))]), 12.5, p.ink2));
        }
    };
    let labels = ["All", "Running", "Stopped"];
    if ui.available_width() >= 860.0 {
        ui.horizontal(|ui| {
            ui.set_min_height(32.0);
            totals(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                crate::widgets_controls::search_field(ui, &mut st.docker_filter, "Filter containers", 220.0);
                seg(ui, &mut st.docker.filter, &labels, false);
            });
        });
    } else {
        ui.horizontal_wrapped(totals);
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            seg(ui, &mut st.docker.filter, &labels, false);
            crate::widgets_controls::search_field(ui, &mut st.docker_filter, "Filter containers", 220.0);
        });
    }
}

/// Without a list: what is missing, and what the router does tell about itself.
fn missing(ui: &mut Ui, sim: &Sim, problem: Option<&str>) {
    kit::section_head(ui, "Containers", "", |_| {});
    let Some(problem) = problem else {
        card(ui, |ui| muted(ui, "Loading…"));
        return;
    };
    let size = |b: u64| super::router::size(Some(b));
    let free = |free: u64, all: u64| trf("{} free of {}", &[&size(free), &size(all)]);
    let mut facts = Vec::new();
    if let Some(s) = sim.real.as_ref().map(|r| &r.snap) {
        if !s.model.is_empty() {
            facts.push(("Router", s.model.clone()));
        }
        if !s.release.is_empty() {
            facts.push(("System", s.release.clone()));
        }
        if let Some(cpu) = s.metrics.cpu {
            facts.push(("CPU load", format!("{cpu:.0}%")));
        }
        if s.mem_total > 0 {
            facts.push(("Memory", free(s.mem_free, s.mem_total)));
        }
        if let Some((all, left)) = s.metrics.disk {
            facts.push(("Storage", free(left, all)));
        }
    }
    let (title, why) = if problem == NO_DOCKER {
        (NO_DOCKER, tr("Containers show up here once Docker runs on the router."))
    } else {
        ("Containers are not being reported right now.", super::messages::error(problem))
    };
    kit::unavailable(ui, Icon::Box, title, &why, &facts);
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

/// What a button of its own drawing shows.
#[derive(Clone, Copy)]
enum Glyph {
    Refresh,
    Play,
    Stop,
    Open,
}

/// A quiet square button of a table row. `name` is its tooltip and accessible name.
fn row_button(ui: &mut Ui, glyph: Glyph, name: &str) -> Response {
    let p = pal(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
    let text = tr(name);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &text));
    let hot = resp.hovered() && ui.is_enabled();
    let open = matches!(glyph, Glyph::Open);
    if hot {
        ui.painter().rect_filled(r, 6.0, if open { p.blue_soft } else { p.selected });
    }
    let color = if open { p.blue } else if hot { p.ink } else { p.ink2 };
    let c = r.center();
    match glyph {
        Glyph::Refresh => crate::icons::draw(ui.painter(), Icon::Refresh, r.shrink(7.0), color),
        Glyph::Play => crate::icons::draw(ui.painter(), Icon::Play, r.shrink(7.0), color),
        Glyph::Stop => {
            ui.painter().rect_filled(Rect::from_center_size(c, vec2(9.0, 9.0)), 2.0, color);
        }
        Glyph::Open => {
            let stroke = Stroke::new(1.3, color);
            let at = |x: f32, y: f32| pos2(c.x + x, c.y + y);
            ui.painter().add(Shape::line(vec![at(-1.0, -4.0), at(-5.0, -4.0), at(-5.0, 5.0), at(4.0, 5.0), at(4.0, 1.0)], stroke));
            ui.painter().add(Shape::line(vec![at(1.0, -5.0), at(5.0, -5.0), at(5.0, -1.0)], stroke));
            ui.painter().line_segment([at(5.0, -5.0), at(-1.0, 1.0)], stroke);
        }
    }
    focus_ring(ui, r, 6.0, &resp);
    resp.on_hover_text(text).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The buttons of one container, from right to left: icons in the table, words in the details.
/// A press waiting for its second one is always written out.
fn actions(ui: &mut Ui, st: &State, source: Source, r: &Row, icons: bool, pressed: &mut Option<(String, &'static str)>) {
    let locked = protection(&r.name) == "locked";
    let busy = st.docker.busy.is_some();
    let armed = |a: &str| st.docker.armed.as_ref().is_some_and(|x| x.0 == r.name && x.1 == a);
    let url = web_url(st, source, &r.ports);
    let open = |ui: &mut Ui, clicked: bool| {
        if let Some(url) = url.as_ref().filter(|_| clicked) {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
    };
    if icons {
        ui.spacing_mut().item_spacing.x = 4.0;
        // the place stays empty without a web page, so that the other buttons line up
        if url.is_some() {
            let clicked = row_button(ui, Glyph::Open, "Open web UI").clicked();
            open(ui, clicked);
        } else {
            ui.add_space(32.0);
        }
    }
    let mut one = |ui: &mut Ui, text: &str, action: &'static str, glyph: Glyph, look: Variant, on: bool| {
        let resp = ui.add_enabled_ui(on && !busy, |ui| if icons && !armed(action) { row_button(ui, glyph, text) } else { button_as(ui, text, look) }).inner;
        let resp = if !on { resp.on_disabled_hover_text(tr("The management entry is protected.")) } else { resp };
        if resp.clicked() {
            *pressed = Some((r.name.clone(), action));
        }
    };
    let stop = if armed("stop") { Variant::Danger } else { Variant::Secondary };
    let restart = if armed("restart") { Variant::Danger } else { Variant::Secondary };
    if r.run == Run::Stopped {
        one(ui, "Start", "start", Glyph::Play, Variant::Primary, true);
    } else {
        one(ui, if armed("stop") { "Confirm stop" } else { "Stop" }, "stop", Glyph::Stop, stop, !locked);
    }
    one(ui, if armed("restart") { "Confirm restart" } else { "Restart" }, "restart", Glyph::Refresh, restart, !locked);
    if !icons && url.is_some() {
        let clicked = button(ui, "Open", false).on_hover_text(tr("Open web UI")).clicked();
        open(ui, clicked);
    }
}

/// Text in a cell of the table, cut to fit.
fn cell(ui: &Ui, rect: Rect, text: &str, size: f32, color: Color32) {
    let text = fit(ui, text, size, rect.width() - 8.0);
    ui.painter().text(pos2(rect.left(), rect.center().y), Align2::LEFT_CENTER, text, FontId::proportional(size), color);
}

/// The same against the right edge.
fn cell_right(ui: &Ui, rect: Rect, text: &str, size: f32, color: Color32) {
    ui.painter().text(pos2(rect.right(), rect.center().y), Align2::RIGHT_CENTER, text, FontId::proportional(size), color);
}

fn state_badge(ui: &mut Ui, run: Run) {
    let p = pal(ui);
    let (fg, bg) = state_colors(&p, run);
    // painted, so that a taller row does not stretch it as it would `widgets::badge`
    let text = tr(state_text(run));
    let (r, _) = ui.allocate_exact_size(vec2(text_width(ui, &text, 11.0) + 12.0, 19.0), Sense::hover());
    ui.painter().rect_filled(r, 6.0, bg);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, FontId::proportional(11.0), fg);
}

/// The network the ports are on, when there is no list of them.
fn ports_text(r: &Row) -> String {
    let ports = short_ports(&r.ports);
    match ports.as_str() {
        "" if r.network == "host" => r.network.clone(),
        "" => "—".into(),
        _ => ports,
    }
}

/// Picture, name and image, as the first column.
fn name_cell(ui: &Ui, rect: Rect, r: &Row) {
    let p = pal(ui);
    let tile = Rect::from_min_size(pos2(rect.left(), rect.center().y - 15.0), vec2(30.0, 30.0));
    logo::draw(ui.painter(), tile, &r.name, &r.image, &p);
    let text = Rect::from_min_max(pos2(tile.right() + 12.0, rect.top()), rect.max);
    let mid = rect.center().y;
    cell(ui, Rect::from_min_max(pos2(text.left(), mid - 18.0), pos2(text.right(), mid)), &r.name, 13.5, p.ink);
    // a fixed-width face: count how many letters fit
    let letter = ui.painter().layout_no_wrap("0".into(), FontId::monospace(11.0), p.ink3).size().x.max(1.0);
    let room = ((text.width() - 8.0) / letter) as usize;
    let image = if r.image.chars().count() <= room { r.image.clone() } else { r.image.chars().take(room.saturating_sub(1)).chain(['…']).collect() };
    ui.painter().text(pos2(text.left(), mid + 9.0), Align2::LEFT_CENTER, image, FontId::monospace(11.0), p.ink3);
}

fn list(ui: &mut Ui, st: &mut State, source: Source, rows: &[&Row], pressed: &mut Option<(String, &'static str)>) {
    let p = pal(ui);
    let width = ui.available_width();
    let none = |ui: &mut Ui| {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| muted(ui, "No matching containers"));
        ui.add_space(24.0);
    };
    if width < 860.0 {
        card(ui, |ui| {
            if rows.is_empty() {
                none(ui);
            }
            for (i, r) in rows.iter().enumerate() {
                if i > 0 {
                    hline(ui);
                }
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
                if resp.clicked() {
                    st.docker.open(&r.name);
                }
                let figures = Rect::from_min_max(pos2(rect.right() - 68.0, rect.top()), rect.max);
                name_cell(ui, Rect::from_min_max(rect.min, pos2(figures.left(), rect.bottom())), r);
                let live = r.run == Run::Running;
                cell_right(ui, Rect::from_min_max(figures.min, pos2(figures.right(), figures.center().y)), &cpu_text(r.cpu.filter(|_| live)), 12.0, p.ink);
                cell_right(ui, Rect::from_min_max(pos2(figures.left(), figures.center().y), figures.max), &mem_text(r.mem.filter(|_| live)), 11.0, p.ink3);
                ui.horizontal_wrapped(|ui| {
                    state_badge(ui, r.run);
                    ui.label(raw(format!("{} · {}", ports_text(r), uptime(&r.status)), 12.0, p.ink3));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| actions(ui, st, source, r, true, pressed));
                });
            }
        });
        return;
    }
    const COLUMNS: [(&str, f32, bool); 7] = [("Name", 0.32, false), ("Status", 0.10, false), ("CPU", 0.08, true), ("Memory", 0.10, true), ("Port mappings", 0.13, false), ("Uptime", 0.15, false), ("Actions", 0.12, true)];
    let inner = width - 24.0;
    let split = |rect: Rect| {
        let mut x = rect.left() + 12.0;
        COLUMNS.map(|(_, share, right)| {
            // right aligned figures keep clear of the next column
            let gap = if right && share < 0.12 { 20.0 } else { 0.0 };
            let r = Rect::from_min_size(pos2(x, rect.top()), vec2(inner * share - gap, rect.height()));
            x += inner * share;
            r
        })
    };
    let (head, _) = ui.allocate_exact_size(vec2(width, 26.0), Sense::hover());
    for (r, (name, _, right)) in split(head).into_iter().zip(COLUMNS) {
        if right {
            cell_right(ui, r, &tr(name), 11.5, p.ink3);
        } else {
            cell(ui, r, &tr(name), 11.5, p.ink3);
        }
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    hline(ui);
    if rows.is_empty() {
        none(ui);
    }
    for r in rows {
        let (rect, resp) = ui.allocate_exact_size(vec2(width, 52.0), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(rect, 8.0, p.hover);
        }
        if resp.clicked() {
            st.docker.open(&r.name);
        }
        let [name, state, cpu, mem, ports, up, buttons] = split(rect);
        name_cell(ui, name, r);
        let mut child = ui.new_child(UiBuilder::new().id_salt(("docker_state", &r.name)).max_rect(Rect::from_center_size(state.center(), vec2(state.width(), 19.0))).layout(Layout::left_to_right(Align::Min)));
        state_badge(&mut child, r.run);
        let live = r.run == Run::Running;
        cell_right(ui, cpu, &cpu_text(r.cpu.filter(|_| live)), 12.5, p.ink);
        cell_right(ui, mem, &mem_text(r.mem.filter(|_| live)), 12.5, p.ink);
        cell(ui, ports, &ports_text(r), 12.0, p.ink2);
        cell(ui, up, &uptime(&r.status), 12.0, p.ink3);
        // a written-out confirmation may need more than the column
        let room = Rect::from_min_max(pos2(up.center().x, buttons.top()), buttons.max);
        let mut child = ui.new_child(UiBuilder::new().id_salt(("docker_actions", &r.name)).max_rect(room).layout(Layout::right_to_left(Align::Center)));
        actions(&mut child, st, source, r, true, pressed);
        hline(ui);
    }
}

fn details(ui: &mut Ui, sim: &Sim, st: &mut State, source: Source, r: &Row, pressed: &mut Option<(String, &'static str)>) {
    let p = pal(ui);
    let screen = ui.ctx().content_rect().size();
    let phone = screen.x < 600.0;
    let width = if phone { screen.x - 48.0 } else { (screen.x - 112.0).min(760.0) };
    let height = if phone { screen.y - 64.0 } else { (screen.y - 112.0).min(660.0) };
    let caddy = r.name.to_lowercase().contains("caddy");
    if st.docker.tab > 2 && !caddy {
        st.docker.tab = 0;
    }
    let mut close = false;
    let frame = egui::Frame::popup(&ui.ctx().global_style()).inner_margin(egui::Margin::same(16));
    let modal = egui::Modal::new(egui::Id::unique("docker_details")).frame(frame).show(ui.ctx(), |ui| {
        ui.set_width(width);
        ui.set_height(height);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = button(ui, "Close", false).clicked();
                // on a phone the buttons get a row of their own
                if !phone {
                    actions(ui, st, source, r, false, pressed);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let (tile, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                    logo::draw(ui.painter(), tile, &r.name, &r.image, &p);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.horizontal(|ui| {
                            let name = fit(ui, &r.name, 16.0, (ui.available_width() - 90.0).max(60.0));
                            ui.label(raw(name, 16.0, p.ink).strong());
                            state_badge(ui, r.run);
                        });
                        let about = if r.ports.is_empty() { r.image.clone() } else { format!("{}  {}", r.image, r.ports) };
                        ui.add(egui::Label::new(raw(about, 11.5, p.ink3)).truncate());
                    });
                });
            });
        });
        if phone {
            ui.horizontal_wrapped(|ui| actions(ui, st, source, r, false, pressed));
        }
        ui.add_space(6.0);
        if protection(&r.name) == "locked" {
            muted(ui, "Management entry. It cannot be stopped or restarted here.");
        } else if protection(&r.name) == "guarded" {
            muted(ui, "Core home service: stopping it affects the household.");
        }
        if let Some(e) = &st.docker.error {
            ui.label(raw(e.as_str(), 13.0, p.bad));
        }
        ui.add_space(6.0);
        tiles(ui, st, source, r);
        let mut tabs = vec!["Trend", "Config", "Logs"];
        if caddy {
            tabs.push("Routes");
        }
        ui.horizontal(|ui| {
            seg(ui, &mut st.docker.tab, &tabs, false);
            if !r.id.is_empty() && ui.available_width() > 110.0 {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(raw(format!("ID {}", r.id), 11.0, p.ink3)));
            }
        });
        ui.add_space(4.0);
        hline(ui);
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

/// The figures of the chosen container, at the head of its details.
fn tiles(ui: &mut Ui, st: &mut State, source: Source, r: &Row) {
    let live = r.run == Run::Running;
    let limit = match source {
        Source::Sample => Some(tr("No limit")),
        // the same answer the Config tab shows
        Source::Agent => match st.agent.get(&format!("/api/docker/inspect?name={}", r.name), Duration::from_secs(30)) {
            crate::agent::Reply::Ready(v) if v["available"] != false => Some(v["mem_limit"].as_u64().map_or_else(|| tr("No limit"), |m| mem_text(Some(m)))),
            _ => None,
        },
        Source::Router => None,
    };
    let network = if r.network.is_empty() { "—".into() } else { r.network.clone() };
    let ports = if r.ports.is_empty() { "—".into() } else { short_ports(&r.ports) };
    kit::stat_tiles(ui, &[
        ("CPU", cpu_text(r.cpu.filter(|_| live)), String::new()),
        ("Memory", mem_text(r.mem.filter(|_| live)), limit.map(|l| format!("{}: {l}", tr("Memory limit"))).unwrap_or_default()),
        ("Network mode", network, ports),
        ("Uptime", uptime(&r.status), r.stack.clone()),
    ]);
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
            ui.allocate_ui_with_layout(vec2(150.0, 18.0), Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_width(150.0);
                ui.add(egui::Label::new(rt(label, 12.5, p.ink3)).truncate());
            });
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
            egui::Frame::new().fill(p.subtle).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(raw(item.as_str(), 12.0, p.ink).monospace()).wrap());
            });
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
