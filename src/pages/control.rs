//! What the client and policy pages share: asking the agent (or the sample home), the yes/no
//! question, pause controls, the status bar and the editor of a device's limits and schedule.
use crate::agent::Reply;
use crate::i18n::{tr, trf};
use crate::sim::Sim;
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::{confirm, modal, text_input, toggle};
use crate::State;
use egui::{pos2, vec2, Align, Layout, Rect, Sense, Ui};
use serde_json::{json, Value};
use std::time::Duration;

/// Paths a page posts to; their refusals are shown.
const POSTS: [&str; 10] = ["/api/pause", "/api/clients/alias", "/api/clients/static", "/api/clients/wol", "/api/clients/ping", "/api/control/device", "/api/control/policy", "/api/control/trust", "/api/control/clear", "/api/policy/zones"];

pub struct Question {
    pub title: &'static str,
    pub text: String,
    pub yes: &'static str,
    pub path: &'static str,
    pub body: Value,
    pub op: &'static str,
    pub target: String,
}

/// The editor of one device's limits and weekly offline hours.
pub struct Editor {
    pub mac: String,
    name: String,
    down: String,
    up: String,
    enabled: bool,
    week: [u32; 7],
    /// What a drag over the week paints.
    paint: Option<bool>,
}

#[derive(Default)]
pub struct View {
    pub sample: super::control_sample::Sample,
    pub question: Option<Question>,
    pub editor: Option<Editor>,
    pub error: Option<String>,
    pub(super) bar_open: bool,
    /// Which device the text fields of the detail belong to, its name and fixed address.
    pub(super) fields: (String, String, String),
    pub(super) zone_pick: Option<(String, String)>,
    pub(super) new_rule: (String, usize, usize, usize, String),
    pub(super) kind: usize,
    pub(super) search: String,
    pub(super) sort: usize,
    /// The form for a new zone rule is open.
    pub(super) adding: bool,
    /// The device whose limits the policy page shows.
    pub(super) picked: String,
}

/// The answer for `path`: from the sample home, or the agent's latest. `Err(None)`: on its way.
pub fn ask(sim: &Sim, st: &mut State, path: &str, every: Duration) -> Result<Value, Option<String>> {
    if st.sample {
        return Ok(st.control.sample.get(sim, path));
    }
    match st.agent.get(path, every) {
        Reply::Ready(v) if v["available"] == false => Err(Some(v["reason"].as_str().unwrap_or_default().to_string())),
        Reply::Ready(v) => Ok(v.clone()),
        Reply::Failed(e) => Err(Some(e.to_string())),
        _ => Err(None),
    }
}

pub fn send(sim: &mut Sim, st: &mut State, path: &'static str, body: Value) {
    st.control.error = None;
    if st.sample {
        st.control.sample.post(sim, path, &body);
    } else {
        st.agent.post(path, body);
    }
}

/// Asks first; a yes sends it, with the agent's one-use token.
pub fn question(st: &mut State, title: &'static str, text: String, yes: &'static str, path: &'static str, body: Value, op: &'static str, target: &str) {
    st.control.question = Some(Question { title, text, yes, path, body, op, target: target.into() });
}

/// The dialogs and refusals; call once per frame after the page.
pub fn overlays(ctx: &egui::Context, sim: &mut Sim, st: &mut State) {
    for path in POSTS {
        while let Some(result) = st.agent.take_result(path) {
            st.control.error = result.err();
        }
    }
    editor(ctx, sim, st);
    let q = st.control.question.as_ref();
    let (open, title, text, yes) = q.map_or((false, "", "", "Confirm"), |q| (true, q.title, q.text.as_str(), q.yes));
    let answer = confirm(ctx, egui::Id::unique("control_question"), open, title, text, yes, true);
    if let Some(yes) = answer {
        if let Some(q) = st.control.question.take().filter(|_| yes) {
            if st.sample {
                st.control.sample.post(sim, q.path, &q.body);
            } else {
                st.agent.post_confirmed(q.path, q.body, q.op, &q.target);
            }
        }
    }
}

pub fn error_line(ui: &mut Ui, st: &State) {
    let p = pal(ui);
    if let Some(e) = &st.control.error {
        ui.label(raw(super::messages::error(e), 13.0, p.bad));
    }
}

pub fn left_text(seconds: Option<u64>) -> String {
    match seconds {
        None | Some(0) => tr("until restored"),
        Some(s) if s < 3600 => trf("{} min left", &[&s.div_ceil(60).to_string()]),
        Some(s) => trf("{} h {} min left", &[&(s / 3600).to_string(), &(s % 3600 / 60).to_string()]),
    }
}

/// What the status says about one device.
pub fn of<'a>(status: &'a Value, mac: &str) -> Option<&'a Value> {
    status["devices"].as_array()?.iter().find(|d| d["mac"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(mac)))
}

/// Pause, allow and restore for one device.
pub fn pause_controls(ui: &mut Ui, sim: &mut Sim, st: &mut State, status: &Value, mac: &str, name: &str) {
    let p = pal(ui);
    let device = of(status, mac);
    let paused = device.is_some_and(|d| d["paused"] == true);
    let lifted = device.and_then(|d| d["lifted"].as_u64());
    // what holds now at the left, what can be done at the right, like the other settings
    ui.horizontal(|ui| {
        ui.set_min_height(34.0);
        if paused {
            let left = left_text(device.and_then(|d| d["remaining"].as_u64()));
            ui.label(raw(format!("{} · {left}", tr("Paused")), 13.0, p.warn));
        } else if let Some(s) = lifted {
            ui.label(raw(format!("{} · {}", tr("Temporarily allowed"), left_text(Some(s))), 13.0, p.warn));
        } else {
            ui.label(rt(if status["armed"] == true { "Pause internet" } else { "Internet access" }, 13.0, p.ink));
        }
        // laid out from the right edge: the last one first
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // without the switch on the router, the pause as before: a firewall rule until resumed
            if status["armed"] != true {
                if button_as(ui, if paused { "Resume internet" } else { "Pause internet" }, if paused { Variant::Secondary } else { Variant::Danger }).clicked() {
                    send(sim, st, "/api/pause", json!({"mac": mac, "pause": !paused}));
                }
            } else if !paused {
                for (label, duration) in [("Until restored", "forever"), ("1 hour", "1h"), ("15 min", "15m")] {
                    if button_as(ui, label, Variant::Danger).clicked() {
                        question(st, "Pause internet", trf("Pause the internet for {}?", &[name]), "Pause", "/api/control/device", json!({"mac": mac, "action": "pause", "duration": duration}), "client.restrict", &mac.to_uppercase());
                    }
                }
            }
            if status["armed"] == true && (paused || lifted.is_some()) || device.is_some_and(|d| d["policy"]["enabled"] == true) {
                if button(ui, "Restore", false).clicked() {
                    send(sim, st, "/api/control/device", json!({"mac": mac, "action": "release"}));
                }
            }
            if paused && button(ui, "Allow 1 hour", false).clicked() {
                send(sim, st, "/api/control/device", json!({"mac": mac, "action": "allow"}));
            }
        });
    });
    if status["armed"] != true {
        muted(ui, "Timed pauses, limits and schedules are not enabled. Create the file /etc/rustylab/ctl-armed on the router.");
    }
    if let Some(e) = status["error"].as_str() {
        ui.label(raw(super::messages::error(e), 13.0, p.bad));
    }
}

pub fn edit(st: &mut State, mac: &str, name: &str, policy: &Value) {
    let text = |k: &str| policy[k].as_u64().filter(|v| *v > 0).map(|v| v.to_string()).unwrap_or_default();
    let mut week = [0u32; 7];
    for (i, day) in week.iter_mut().enumerate() {
        *day = policy["week"][i].as_u64().unwrap_or(0) as u32;
    }
    st.control.editor = Some(Editor { mac: mac.to_uppercase(), name: name.into(), down: text("down"), up: text("up"), enabled: policy["enabled"] != false, week, paint: None });
}

/// 22:00 to 07:00 before a school day (Monday first).
fn school_nights() -> [u32; 7] {
    let early = 0x7f; // 00:00 to 07:00
    let late = 0b11 << 22;
    std::array::from_fn(|d| (if d < 5 { early } else { 0 }) | (if d < 4 || d == 6 { late } else { 0 }))
}

fn week_grid(ui: &mut Ui, e: &mut Editor) {
    let p = pal(ui);
    let label_w = 34.0;
    let cell = ((ui.available_width() - label_w) / 24.0).clamp(10.0, 20.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(label_w + cell * 24.0, cell * 7.0 + 14.0), Sense::click_and_drag());
    let painter = ui.painter();
    let font = egui::FontId::proportional(10.5);
    for h in (0..24).step_by(6) {
        painter.text(pos2(rect.left() + label_w + h as f32 * cell, rect.top()), egui::Align2::LEFT_TOP, format!("{h:02}"), font.clone(), p.ink3);
    }
    let pointer = resp.interact_pointer_pos();
    // the next press decides anew what it paints
    if pointer.is_none() {
        e.paint = None;
    }
    for (d, day) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].into_iter().enumerate() {
        let y = rect.top() + 14.0 + d as f32 * cell;
        painter.text(pos2(rect.left(), y + cell / 2.0), egui::Align2::LEFT_CENTER, tr(day), font.clone(), p.ink2);
        for h in 0..24 {
            let r = Rect::from_min_size(pos2(rect.left() + label_w + h as f32 * cell, y), vec2(cell - 1.0, cell - 1.0));
            if pointer.is_some_and(|at| r.expand(0.5).contains(at)) {
                let on = *e.paint.get_or_insert(e.week[d] >> h & 1 == 0);
                e.week[d] = if on { e.week[d] | 1 << h } else { e.week[d] & !(1 << h) };
            }
            painter.rect_filled(r, 2.0, if e.week[d] >> h & 1 == 1 { p.bad } else { p.subtle });
        }
    }
}

fn editor(ctx: &egui::Context, sim: &mut Sim, st: &mut State) {
    let Some(mut e) = st.control.editor.take() else { return };
    let mut save = false;
    let mut cancel = false;
    let (_, close) = modal(ctx, egui::Id::unique("device_policy"), 560.0, "Speed limit and schedule", |ui| {
        let p = pal(ui);
        ui.label(raw(e.name.as_str(), 14.0, p.ink).strong());
        ui.horizontal(|ui| {
            toggle(ui, &mut e.enabled, "Active");
            ui.label(rt("Active", 13.0, p.ink));
        });
        ui.horizontal(|ui| {
            ui.label(rt("Download limit (Mbps)", 13.0, p.ink2));
            text_input(ui, &mut e.down, "none", 80.0, false);
            ui.label(rt("Upload limit (Mbps)", 13.0, p.ink2));
            text_input(ui, &mut e.up, "none", 80.0, false);
        });
        ui.add_space(8.0);
        muted(ui, "Offline hours, in the router's time. Click or drag to change.");
        week_grid(ui, &mut e);
        ui.horizontal(|ui| {
            if button(ui, "School nights", false).clicked() {
                e.week = school_nights();
            }
            if button(ui, "Clear schedule", false).clicked() {
                e.week = [0; 7];
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            cancel = button(ui, "Cancel", false).clicked();
            save = button(ui, "Save", true).clicked();
        });
    });
    if save {
        let mbps = |t: &str| if t.trim().is_empty() { Some(0) } else { t.trim().parse::<u32>().ok().filter(|v| *v <= 2500) };
        match (mbps(&e.down), mbps(&e.up)) {
            (Some(down), Some(up)) => {
                let body = json!({"mac": e.mac, "down": down, "up": up, "week": e.week.to_vec(), "enabled": e.enabled});
                st.control.error = None;
                if st.sample {
                    st.control.sample.post(sim, "/api/control/policy", &body);
                } else {
                    st.agent.post_confirmed("/api/control/policy", body, "client.restrict", &e.mac);
                }
                st.route_mac = None;
                return;
            }
            _ => st.control.error = Some("a limit is at most 2500 Mbps".into()),
        }
    }
    if close || cancel {
        st.route_mac = None;
    } else {
        st.control.editor = Some(e);
    }
}

fn count(status: &Value, what: impl Fn(&Value) -> bool) -> usize {
    status["devices"].as_array().into_iter().flatten().filter(|d| what(d)).count()
}

/// The bar of active restrictions above the bottom edge; nothing while there is nothing to say.
pub fn status_bar(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    if !st.sample && !st.agent.is_on() {
        return;
    }
    let Ok(status) = ask(sim, st, "/api/control/status", Duration::from_secs(15)) else { return };
    let paused = count(&status, |d| d["paused"] == true);
    let lifted = count(&status, |d| d["lifted"].is_u64());
    let new: Vec<Value> = status["new"].as_array().cloned().unwrap_or_default();
    let error = status["error"].as_str().map(String::from);
    if paused + lifted + new.len() == 0 && error.is_none() {
        return;
    }
    let p = pal(ui);
    egui::Panel::bottom("control_bar").show_separator_line(false).frame(egui::Frame::new().fill(p.surface).inner_margin(egui::Margin::symmetric(16, 8))).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(rt("Active controls", 13.0, p.ink).strong());
            if paused > 0 {
                badge(ui, &trf("Paused: {}", &[&paused.to_string()]), p.bad, p.bad_soft);
            }
            if lifted > 0 {
                badge(ui, &trf("Temporarily allowed: {}", &[&lifted.to_string()]), p.warn, p.subtle);
            }
            if !new.is_empty() {
                badge(ui, &trf("New devices: {}", &[&new.len().to_string()]), p.warn, p.subtle);
            }
            if let Some(e) = &error {
                ui.label(raw(super::messages::error(e), 12.5, p.bad));
            }
            if link(ui, if st.control.bar_open { "Hide" } else { "Show" }).clicked() {
                st.control.bar_open = !st.control.bar_open;
            }
        });
        if !st.control.bar_open {
            return;
        }
        egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
            let names = ask(sim, st, "/api/clients", Duration::from_secs(15)).unwrap_or_default();
            let name = |mac: &str| names["clients"].as_array().and_then(|a| a.iter().find(|c| c["mac"] == mac)).and_then(|c| c["name"].as_str()).unwrap_or(mac).to_string();
            for d in status["devices"].as_array().into_iter().flatten().filter(|d| d["paused"] == true || d["lifted"].is_u64()) {
                let mac = d["mac"].as_str().unwrap_or("");
                ui.horizontal(|ui| {
                    ui.label(raw(name(mac), 13.0, p.ink));
                    ui.label(raw(left_text(d["remaining"].as_u64().or(d["lifted"].as_u64())), 12.0, p.ink3));
                    if link(ui, "Restore").clicked() {
                        send(sim, st, "/api/control/device", json!({"mac": mac, "action": "release"}));
                    }
                });
            }
            for d in &new {
                let mac = d["mac"].as_str().unwrap_or("");
                ui.horizontal(|ui| {
                    ui.label(raw(name(mac), 13.0, p.ink));
                    ui.label(rt(if d["private"] == true { "New device with a private address" } else { "New device" }, 12.0, p.ink3));
                    if link(ui, "Trust").clicked() {
                        send(sim, st, "/api/control/trust", json!({"mac": mac}));
                    }
                });
            }
            if button_as(ui, "Lift all restrictions", Variant::Danger).clicked() {
                question(st, "Lift all restrictions", tr("Every pause, limit and schedule is switched off."), "Confirm", "/api/control/clear", json!({}), "client.clear", "all");
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn school_nights_and_time_left() {
        let w = school_nights();
        assert!(w[0] & 1 == 1 && w[0] >> 22 & 1 == 1 && w[0] >> 12 & 1 == 0);
        assert!(w[4] >> 23 & 1 == 0 && w[5] == 0 && w[6] >> 23 & 1 == 1);
        assert_eq!(left_text(Some(61)), "2 min left");
    }

    #[test]
    fn the_sample_home_takes_pauses_and_limits() {
        let mut sim = Sim::new();
        let mut st = State { sample: true, ..State::default() };
        let mac = sim.devices[0].mac.to_uppercase();
        send(&mut sim, &mut st, "/api/control/device", json!({"mac": mac, "action": "pause", "duration": "1h"}));
        let status = ask(&sim, &mut st, "/api/control/status", Duration::ZERO).unwrap();
        assert_eq!((of(&status, &mac).unwrap()["paused"].as_bool(), of(&status, &mac).unwrap()["remaining"].as_u64()), (Some(true), Some(3600)));
        send(&mut sim, &mut st, "/api/control/clear", json!({}));
        assert!(!sim.devices[0].paused);
    }
}
