//! upright ruler, and what happened, under the day's traffic.

#[path = "timeline_sample.rs"]
mod sample;
#[path = "timeline_side.rs"]
mod side;
#[path = "timeline_stream.rs"]
mod stream;

use super::events::{rows, Row, SPANS};
use super::router_stats::DAY;
use crate::openwrt::{History, Step};
use crate::sim::*;
use crate::theme::pal;
use crate::State;
use egui::{pos2, Color32, Rect, Stroke, Ui, UiBuilder};
use serde_json::Value;
use std::time::Duration;

/// The kinds of event: name, the agent's category and the picture.
const KINDS: [(&str, &str); 7] = [
    ("All", ""),
    ("Devices on/off", "device"),
    ("Roaming & addresses", "address"),
    ("Broadband", "wan"),
    ("Auto routing", "autopilot"),
    ("Operations", "operation"),
    ("System & security", "system"),
];

struct Dev {
    mac: String,
    name: String,
    ip: String,
    /// `None`: the router does not say.
    online: Option<bool>,
    kind: crate::icons::Kind,
}

/// A stretch of the traffic chart: it ended `age` seconds ago and is `len` seconds long.
#[derive(Debug, PartialEq)]
struct Span {
    age: u64,
    len: u64,
    up: Option<f32>,
    down: Option<f32>,
}

/// Everything the three columns show.
struct Data {
    /// Events of the chosen device and span, newest first, of all kinds.
    all: Vec<Row>,
    /// Those of the chosen kind.
    shown: Vec<Row>,
    /// Why there are no events to list.
    why: Option<String>,
    cut: bool,
    devices: Vec<Dev>,
    traffic: Vec<Span>,
    history: Option<History>,
    /// The router is connected, not the sample home.
    real: bool,
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let answer = sample::events(sim);
    let history = sample::history(sim);
    let devices = sim.devices.iter().map(|d| Dev { mac: d.mac.clone(), name: d.name.to_string(), ip: d.ip.to_string(), online: Some(!d.paused), kind: d.kind }).collect();
    let data = data(st, Ok(answer), devices, spans(&history), Some(history), false);
    columns(ui, st, &data);
}

/// The last day of a connected router, from what its agent recorded.
pub fn real(ui: &mut Ui, sim: &Sim, st: &mut State) {
    let mut path = format!("/api/timeline?days={}", SPANS[st.events.span.min(3)]);
    if let Some(mac) = &st.route_mac {
        path += &format!("&mac={mac}");
    }
    let answer = ask(st, &path, 10);
    let history = sim.real.as_ref().and_then(|r| r.snap.history.clone()).filter(measured);
    // a mean per minute, which also outlives a restart of the router, over the five-minute steps
    let minutes = ask(st, "/api/history/wan?secs=86400", 60).ok().map(|v| minutes(&v)).unwrap_or_default();
    let traffic = merged(minutes, history.as_ref().map(spans).unwrap_or_default());
    let devices = devices(sim, st);
    let data = data(st, answer, devices, traffic, history, true);
    columns(ui, st, &data);
}

/// The agent's answer, or why there is none.
fn ask(st: &mut State, path: &str, every: u64) -> Result<Value, String> {
    use crate::agent::Reply;
    match st.agent.get(path, Duration::from_secs(every)) {
        Reply::Ready(v) => Ok(v.clone()),
        Reply::Off => Err("Set the router agent's address in Settings to see this.".to_string()),
        Reply::Loading => Err("Loading…".to_string()),
        Reply::Failed(e) => Err(super::messages::error(e)),
    }
}

fn data(st: &State, answer: Result<Value, String>, devices: Vec<Dev>, traffic: Vec<Span>, history: Option<History>, real: bool) -> Data {
    let category = KINDS[st.events.kind.min(6)].1;
    let (answer, why) = match answer {
        Ok(v) => (v, None),
        Err(e) => (Value::Null, Some(e)),
    };
    // the sample answer is not filtered by the agent
    let mut answer = answer;
    if let (false, Some(mac), Some(entries)) = (real, &st.route_mac, answer["entries"].as_array_mut()) {
        entries.retain(|e| e["mac"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(mac)));
    }
    Data { all: rows(&answer, ""), shown: rows(&answer, category), why, cut: answer["cut"] == true, devices, traffic, history, real }
}

/// The devices for the side column and the names in the list: the agent's, else the leases.
fn devices(sim: &Sim, st: &mut State) -> Vec<Dev> {
    let glyph = super::router::glyph_of;
    let word = |v: &Value| v.as_str().unwrap_or("").to_string();
    if let Ok(v) = ask(st, "/api/clients", 15) {
        if let Some(all) = v["clients"].as_array() {
            return all.iter().map(|c| Dev { mac: word(&c["mac"]), name: word(&c["name"]), ip: word(&c["ip"]), online: c["online"].as_bool(), kind: glyph(&word(&c["name"])) }).collect();
        }
    }
    let leases = sim.real.as_ref().and_then(|r| r.snap.leases.as_ref());
    leases.into_iter().flatten().map(|l| {
        let name = [&l.hostname, &l.ip, &l.mac].into_iter().find(|t| !t.is_empty()).cloned().unwrap_or_default();
        Dev { mac: l.mac.clone(), kind: glyph(&name), name, ip: l.ip.clone(), online: None }
    }).collect()
}

fn columns(ui: &mut Ui, st: &mut State, data: &Data) {
    let area = ui.available_rect_before_wrap();
    let (side_w, ruler_w) = match area.width() {
        w if w >= 1100.0 => (224.0, 208.0),
        w if w >= 640.0 => (184.0, 150.0),
        _ => (0.0, 0.0),
    };
    let p = pal(ui);
    let column = |ui: &mut Ui, left: f32, width: f32, salt: &str| {
        let rect = Rect::from_min_size(pos2(left, area.top()), egui::vec2(width, area.height()));
        let mut child = ui.new_child(UiBuilder::new().id_salt(salt).max_rect(rect));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        (child, rect)
    };
    if side_w > 0.0 {
        ui.painter().rect_filled(Rect::from_min_size(area.min, egui::vec2(side_w + ruler_w, area.height())), 0.0, p.surface);
        for x in [area.left() + side_w, area.left() + side_w + ruler_w] {
            ui.painter().vline(x - 0.5, area.y_range(), Stroke::new(1.0, p.border));
        }
        let (mut child, rect) = column(ui, area.left(), side_w, "tl-side");
        side::devices(&mut child, st, data, rect);
        let (mut child, rect) = column(ui, area.left() + side_w, ruler_w, "tl-ruler");
        side::ruler(&mut child, st, data, rect);
    }
    let (mut child, _) = column(ui, area.left() + side_w + ruler_w, area.width() - side_w - ruler_w, "tl-stream");
    stream::show(&mut child, st, data, side_w == 0.0);
    ui.allocate_rect(area, egui::Sense::hover());
}

/// The colour of an event by how much it matters.
fn tone(ui: &Ui, level: &str) -> Color32 {
    let p = pal(ui);
    match level {
        "critical" => p.bad,
        "warn" => p.warn,
        "notice" => p.blue,
        "ok" => p.ok,
        _ => p.offline,
    }
}

/// Seconds since 1970 on this clock, `ago` seconds back.
fn moment(ago: u64) -> i64 {
    let now = crate::clock::SystemTime::now().duration_since(crate::clock::SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    now.saturating_sub(ago) as i64
}

/// "18:31" of an event `ago` seconds back.
fn clock_of(ago: u64) -> String {
    crate::clock::date_of(moment(ago)).map_or_else(String::new, |(_, _, _, h, m)| format!("{h:02}:{m:02}"))
}

/// "Today 12-28", "Yesterday 12-27" or "12-20".
fn day_name(ago: u64) -> String {
    let date = |ago| crate::clock::date_of(moment(ago));
    let Some((y, m, d, ..)) = date(ago) else { return String::new() };
    let md = format!("{m:02}-{d:02}");
    let same = |other| date(other).is_some_and(|o| (o.0, o.1, o.2) == (y, m, d));
    if same(0) {
        format!("{} {md}", crate::i18n::tr("Today"))
    } else if same(DAY) {
        format!("{} {md}", crate::i18n::tr("Yesterday"))
    } else {
        md
    }
}

/// The device an event is about.
fn device_of<'a>(data: &'a Data, row: &Row) -> Option<&'a Dev> {
    data.devices.iter().find(|d| !row.mac.is_empty() && d.mac.eq_ignore_ascii_case(&row.mac))
}

/// Whether a history holds anything to show.
pub fn measured(h: &History) -> bool {
    h.step_s > 0 && h.steps.iter().any(|s| s.age_s < DAY && (s.rx.is_some() || s.tx.is_some() || s.up.is_some()))
}

/// (seconds long, seconds since it ended) of each time the line was down, newest first. A step
/// without a reading ends one: it is not known what happened there.
fn outages(h: &History) -> Vec<(u64, u64)> {
    let mut all: Vec<(u64, u64)> = Vec::new();
    let mut open = false;
    for s in h.steps.iter().filter(|s| s.age_s < DAY) {
        if s.up != Some(false) {
            open = false;
            continue;
        }
        match all.last_mut().filter(|_| open) {
            Some(o) => *o = (o.0 + u64::from(h.step_s), s.age_s),
            None => all.push((u64::from(h.step_s), s.age_s)),
        }
        open = true;
    }
    all.reverse();
    all
}

/// Average speed over a step.
fn mbps(bytes: Option<u64>, step_s: u32) -> Option<f32> {
    Some(bytes? as f32 * 8.0 / step_s as f32 / 1.0e6)
}

fn spans(h: &History) -> Vec<Span> {
    let len = u64::from(h.step_s);
    h.steps.iter().filter(|s| s.age_s < DAY).map(|s| Span { age: s.age_s, len, up: mbps(s.tx, h.step_s), down: mbps(s.rx, h.step_s) }).collect()
}

/// `/api/history/wan` of a day: a point per minute, (age, upload, download).
fn minutes(v: &Value) -> Vec<Span> {
    let speed = |v: &Value| v.as_f64().map(|n| n as f32);
    let points = v["points"].as_array().filter(|_| v["step"] == 60);
    points.into_iter().flatten().filter_map(|p| Some(Span { age: p[0].as_u64().filter(|a| *a < DAY)?, len: 60, up: speed(&p[1]), down: speed(&p[2]) })).collect()
}

/// The minutes where the line was measured, and the steps for the time they say nothing about.
fn merged(mut minutes: Vec<Span>, steps: Vec<Span>) -> Vec<Span> {
    minutes.retain(|m| m.up.or(m.down).is_some());
    let free = |s: &Span| !minutes.iter().any(|m| m.age < s.age + s.len && s.age < m.age + m.len);
    let rest: Vec<Span> = steps.into_iter().filter(free).collect();
    minutes.extend(rest);
    minutes
}

/// The colour's level of an event: a device that appeared is good news, a changed address is news.
fn level_of(row: &Row) -> &str {
    match row.text.as_str() {
        "Device got an address" => "ok",
        "Device changed its address" => "notice",
        _ => &row.level,
    }
}

/// The history is fetched about once a minute, so the newest step can be that much older.
const REFETCH: u64 = 90;

/// The step that covers the moment `ago` seconds back, or the newest one when it is that close.
fn at(h: &History, ago: u64) -> Option<&Step> {
    let step = u64::from(h.step_s);
    h.steps.iter().find(|s| ago >= s.age_s && ago < s.age_s + step).or_else(|| h.steps.last().filter(|s| ago < s.age_s && s.age_s - ago <= step + REFETCH))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outages_are_runs_of_steps_without_the_line() {
        let step = |age_s, up| Step { age_s, up, ..Default::default() };
        let h = History { step_s: 60, steps: vec![step(360, Some(false)), step(300, Some(false)), step(240, None), step(180, Some(false)), step(120, Some(true)), step(60, Some(false)), step(20, Some(false))] };
        assert_eq!(outages(&h), [(120, 20), (60, 180), (120, 300)]);
        assert_eq!(at(&h, 125).map(|s| s.age_s), Some(120));
        assert_eq!(at(&h, 0).map(|s| s.age_s), Some(20));
        assert_eq!(at(&h, 4000), None);
        assert!(!measured(&History { step_s: 60, steps: vec![step(0, None)] }));
    }

    #[test]
    fn minutes_of_the_line_are_read_only_as_minutes() {
        let v = serde_json::json!({"step": 60, "points": [[120, 1.0, 2.0], [60, null, null], [DAY, 1.0, 1.0]]});
        assert_eq!(minutes(&v), [Span { age: 120, len: 60, up: Some(1.0), down: Some(2.0) }, Span { age: 60, len: 60, up: None, down: None }]);
        assert!(minutes(&serde_json::json!({"step": 1, "points": [[0, 1.0, 1.0]]})).is_empty());
    }

    #[test]
    fn short_hours_at_the_ends_join_their_neighbours() {
        let h = side::hours(60, 1800);
        assert_eq!((h.len(), h[0], h[23]), (24, (0, 3660), (DAY - 3540, DAY)));
        assert_eq!(side::hours(3599, 1800)[23], (DAY - 3601, DAY));
        assert_eq!(side::hours(1800, 1800).len(), 25);
    }

    #[test]
    fn steps_fill_what_the_minutes_do_not_cover() {
        let span = |age, len, up| Span { age, len, up, down: None };
        let all = merged(vec![span(0, 60, Some(1.0)), span(600, 60, None)], vec![span(0, 300, Some(2.0)), span(600, 300, Some(3.0))]);
        assert_eq!(all, [span(0, 60, Some(1.0)), span(600, 300, Some(3.0))]);
    }

    /// A device of the side column filters the list, a row opens its facts.
    #[test]
    fn a_device_filters_and_a_row_opens() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, false);
        let (mut sim, mut st) = (Sim::new(), State::default());
        let draw = |sim: &mut Sim, st: &mut State, events| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1390.0, 1200.0))), events, ..Default::default() };
            let out = crate::draw_frame(&ctx, input, |ui| {
                egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| show(ui, sim, st));
            });
            out.shapes.iter().filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect())),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let mut click = |sim: &mut Sim, st: &mut State, label: &str| {
            draw(sim, st, vec![]);
            let texts = draw(sim, st, vec![]);
            let pos = texts.iter().find(|t| t.0 == label).unwrap_or_else(|| panic!("no {label}: {texts:?}")).1.center();
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            draw(sim, st, vec![egui::Event::PointerMoved(pos)]);
            draw(sim, st, vec![button(true)]);
            draw(sim, st, vec![button(false)]);
            draw(sim, st, vec![])
        };
        let shown = click(&mut sim, &mut st, "Pixel 11");
        let mac = sim.devices.iter().find(|d| d.name == "Pixel 11").unwrap().mac.clone();
        assert_eq!(st.route_mac.as_deref(), Some(mac.as_str()));
        assert!(shown.iter().all(|t| t.0 != "Device paused"), "{shown:?}");
        click(&mut sim, &mut st, "All devices");
        assert_eq!(st.route_mac, None);
        let shown = click(&mut sim, &mut st, "Device paused");
        assert!(st.tl_pos < 1.0 && shown.iter().any(|t| t.0 == "Only this device"), "{shown:?}");
        click(&mut sim, &mut st, "Operations");
        assert_eq!(st.events.kind, 5);
    }

    /// The sample page has rows, and at every width its texts neither overlap nor leave their column.
    #[test]
    fn the_sample_page_fits_narrow_and_wide() {
        for lang in 0..crate::i18n::LANGS.len() {
            crate::i18n::set(lang);
            for width in [560.0, 700.0, 748.0, 1390.0] {
                let ctx = egui::Context::default();
                crate::theme::apply(&ctx, false);
                let (mut sim, mut st) = (Sim::new(), State::default());
                let mut texts = Vec::new();
                for _ in 0..3 {
                    let size = egui::vec2(width, 900.0);
                    let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() };
                    let out = crate::draw_frame(&ctx, input, |ui| {
                        egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| show(ui, &mut sim, &mut st));
                    });
                    texts.clear();
                    for c in &out.shapes {
                        if let egui::Shape::Text(t) = &c.shape {
                            let r = t.visual_bounding_rect();
                            if !t.galley.text().is_empty() && c.clip_rect.contains_rect(r.shrink(1.0)) {
                                texts.push((t.galley.text().to_string(), r));
                            }
                        }
                    }
                }
                assert!(texts.len() > 30, "{width}: {texts:?}");
                let happened = crate::i18n::tr("Got address");
                assert!(texts.iter().any(|t| t.0 == happened), "{lang} {width}: rows do not say what happened: {texts:?}");
                for (i, a) in texts.iter().enumerate() {
                    for b in &texts[i + 1..] {
                        let common = a.1.intersect(b.1);
                        assert!(common.width() < 2.0 || common.height() < 4.0, "{lang} {width}: '{}' lies over '{}'", a.0, b.0);
                    }
                }
            }
        }
        crate::i18n::set(0);
    }
}
