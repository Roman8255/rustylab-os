//!
//! Data comes from the router agent (`/api/floorplan`); the sample home keeps everything here
//! and sends nothing.

#[path = "floorplan_rf.rs"]
mod rf;

use super::body;
use crate::agent::Reply;
use crate::floorplan::{inside, parse, pin, Layout, Point, Wall, MAX_BYTES};
use crate::i18n::{tr, trf};
use crate::sim::{Band, Sim};
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::{confirm, select, text_input};
use crate::State;
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, Ui};
use rf::{Field, Survey};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

const PATH: &str = "/api/floorplan";
/// Bytes of the file sent at once: quoting can double them, and a request takes 8 KiB.
const PART: usize = 3000;

/// A made-up flat for the sample home.
const SAMPLE: &str = r#"{"version":1,"widthMm":10000,"heightMm":8000,
"outline":[[0,0],[10000,0],[10000,8000],[0,8000]],
"rooms":[
{"id":"living","name":"Living room","area":"26 m²","poly":[[0,0],[5200,0],[5200,4600],[0,4600]],"labelPos":[2600,2200],"probePos":[2600,3200],"adjacent":["hall"]},
{"id":"hall","name":"Hall","poly":[[0,4600],[6400,4600],[6400,5800],[2600,5800],[2600,8000],[0,8000]],"labelPos":[1300,6600],"probePos":[1300,7000],"tint":"hall","adjacent":["living","study","bedroom"]},
{"id":"study","name":"Study","area":"15 m²","poly":[[5200,0],[10000,0],[10000,4600],[5200,4600]],"labelPos":[7600,2200],"probePos":[7600,3000]},
{"id":"bath","name":"Bathroom","poly":[[6400,4600],[10000,4600],[10000,8000],[6400,8000]],"labelPos":[8200,6200],"probePos":[8200,6800],"tint":"wet"},
{"id":"bedroom","name":"Bedroom","area":"14 m²","poly":[[2600,5800],[6400,5800],[6400,8000],[2600,8000]],"labelPos":[4500,6800],"probePos":[4500,7200],"adjacent":["hall"]}],
"walls":[
{"x1":0,"y1":0,"x2":10000,"y2":0,"kind":"exterior"},{"x1":10000,"y1":0,"x2":10000,"y2":8000,"kind":"exterior"},
{"x1":10000,"y1":8000,"x2":0,"y2":8000,"kind":"exterior"},{"x1":0,"y1":8000,"x2":0,"y2":0,"kind":"exterior"},
{"x1":5200,"y1":0,"x2":5200,"y2":3600,"kind":"load-bearing"},{"x1":0,"y1":4600,"x2":3800,"y2":4600,"kind":"partition"},
{"x1":5200,"y1":4600,"x2":10000,"y2":4600,"kind":"partition"},{"x1":6400,"y1":4600,"x2":6400,"y2":8000,"kind":"load-bearing"},
{"x1":2600,"y1":5800,"x2":2600,"y2":8000,"kind":"partition"},{"x1":2600,"y1":5800,"x2":5000,"y2":5800,"kind":"glass"}],
"defaultApPins":{"router":{"x":1500,"y":1200},"Bedroom AP":{"x":5200,"y":7200}},"gatewayPin":{"x":600,"y":7400}}"#;

#[derive(Clone, PartialEq)]
struct Client {
    mac: String,
    name: String,
    band: String,
    signal: Option<i64>,
}

#[derive(Clone, PartialEq)]
struct Presence {
    room: String,
    name: String,
    occupied: Option<bool>,
    changed_at: Option<u64>,
}

/// What one frame draws from.
#[derive(Default)]
struct Data {
    layout_text: String,
    pins: BTreeMap<String, Point>,
    surveys: Vec<Survey>,
    clients: Vec<Client>,
    presence: Vec<Presence>,
}

#[derive(Default)]
pub struct View {
    /// 0 = 5 GHz, 1 = 2.4 GHz, 2 = no heat map.
    band: usize,
    measuring: bool,
    /// Text and whether it is good news.
    note: Option<(String, bool)>,
    /// Requests still to send, and whether one is on its way.
    queue: VecDeque<Value>,
    sending: bool,
    /// Positions moved here that the router has not confirmed yet.
    moved: Option<BTreeMap<String, Point>>,
    dragging: Option<String>,
    device: usize,
    choose_device: bool,
    ask_clear: bool,
    path: String,
    texture: Option<(u64, egui::TextureHandle)>,
    sample: Option<SampleHome>,
    #[cfg(target_arch = "wasm32")]
    picked: Option<std::sync::mpsc::Receiver<Result<Vec<u8>, String>>>,
}

/// What the user changed in the sample home.
#[derive(Clone)]
struct SampleHome {
    layout: String,
    pins: BTreeMap<String, Point>,
    surveys: Vec<Survey>,
}

impl Default for SampleHome {
    fn default() -> Self {
        SampleHome { layout: SAMPLE.into(), pins: BTreeMap::new(), surveys: Vec::new() }
    }
}

fn pins_of(v: &Value) -> BTreeMap<String, Point> {
    v.as_object().into_iter().flatten().filter_map(|(k, p)| Some((k.clone(), pin(p)?))).collect()
}

fn survey_of(v: &Value) -> Option<Survey> {
    let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
    Some(Survey {
        id: text("id"), at: (v["xMm"].as_f64()? as f32, v["yMm"].as_f64()? as f32), band: text("band"), ap: text("uplinkNode"),
        rssi: v["rssiDbm"].as_f64()? as f32, tx_power: v["txPowerDbm"].as_f64().map(|n| n as f32),
        ap_at: v["apXMm"].as_f64().zip(v["apYMm"].as_f64()).map(|(x, y)| (x as f32, y as f32)),
        stale: v["stale"] == true, name: text("clientName"),
    })
}

/// `living` is the file's old name for the main router.
fn access_points(layout: &Layout, pins: &BTreeMap<String, Point>) -> Vec<(String, Point)> {
    let named = |n: &str| layout.default_pins.iter().find(|p| p.0 == n).map(|p| p.1);
    let main = named("router").or_else(|| named("living")).or(layout.gateway).or_else(|| layout.rooms.first().map(|r| r.probe)).unwrap_or((layout.width / 2.0, layout.height / 2.0));
    let mut all = vec![("router".to_string(), main)];
    all.extend(layout.default_pins.iter().filter(|p| p.0 != "router" && p.0 != "living").cloned());
    for (id, at) in &mut all {
        let p = pins.get(id).copied().unwrap_or(*at);
        *at = (p.0.clamp(0.0, layout.width), p.1.clamp(0.0, layout.height));
    }
    all
}

/// The file cut into pieces on whole characters.
fn parts(text: &str, id: &str) -> Vec<Value> {
    let mut cut = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let mut n = PART.min(rest.len());
        while !rest.is_char_boundary(n) {
            n -= 1;
        }
        let (a, b) = rest.split_at(n);
        cut.push(a);
        rest = b;
    }
    cut.iter().enumerate().map(|(i, t)| json!({"action": "layout-part", "id": id, "index": i, "count": cut.len(), "text": t})).collect()
}

/// Takes a chosen file: the sample home keeps it, else it goes to the router.
fn import(v: &mut View, sample: bool, bytes: Result<Vec<u8>, String>) {
    let text = bytes.ok().filter(|b| b.len() <= MAX_BYTES).and_then(|b| String::from_utf8(b).ok());
    let json = text.and_then(|t| serde_json::from_str::<Value>(&t).ok()).filter(|j| parse(j).is_some());
    let Some(json) = json else {
        v.note = Some(("Invalid floor plan JSON. It needs version, widthMm, heightMm, outline, rooms and walls.".into(), false));
        return;
    };
    // without the spaces, so that less has to be sent
    let text = json.to_string();
    if sample {
        v.sample = Some(SampleHome { layout: text, ..SampleHome::default() });
        v.note = Some(("Floor plan imported".into(), true));
    } else {
        let id = format!("{}", crate::clock::SystemTime::now().duration_since(crate::clock::SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis()));
        v.queue.extend(parts(&text, &id));
    }
}

/// Sends the next request once the one before was answered.
fn send(st: &mut State) {
    let v = &mut st.floorplan;
    if v.sending {
        let Some(result) = st.agent.take_result(PATH) else { return };
        v.sending = false;
        match result {
            Ok(_) => v.note = v.queue.is_empty().then(|| ("Saved".to_string(), true)),
            Err(e) => {
                v.choose_device |= e.starts_with("Your device was not found");
                v.note = Some((e, false));
                v.queue.clear();
                v.moved = None;
            }
        }
    }
    if let Some(next) = v.queue.front() {
        if st.agent.post(PATH, next.clone()) {
            v.queue.pop_front();
            v.sending = true;
        }
    }
}

fn sample_data(sim: &Sim, v: &mut View) -> Data {
    let home = v.sample.get_or_insert_with(SampleHome::default);
    let clients = sim.devices.iter().filter(|d| d.band != Band::Wired).map(|d| Client {
        mac: d.seed.to_string(), name: d.name.to_string(), band: if d.band == Band::G24 { "2.4g" } else { "5g" }.into(), signal: Some(d.dbm as i64),
    }).collect();
    let room = |room: &str, name: &str, occupied| Presence { room: room.into(), name: name.into(), occupied: Some(occupied), changed_at: None };
    Data {
        layout_text: home.layout.clone(), pins: home.pins.clone(), surveys: home.surveys.clone(), clients,
        presence: vec![room("living", "Living room sensor", true), room("bedroom", "Bedroom sensor", false)],
    }
}

fn agent_data(st: &mut State) -> Result<Data, String> {
    let presence = match st.agent.get("/api/floorplan/presence", Duration::from_secs(5)) {
        Reply::Ready(v) => v["sensors"].as_array().into_iter().flatten().map(|s| Presence {
            room: s["roomId"].as_str().unwrap_or("").into(), name: s["name"].as_str().unwrap_or("").into(),
            occupied: s["occupied"].as_bool(), changed_at: s["changedAt"].as_u64(),
        }).collect(),
        _ => Vec::new(),
    };
    let v = match st.agent.get(PATH, Duration::from_secs(10)) {
        Reply::Ready(v) => v,
        Reply::Failed(e) => return Err(e.to_string()),
        Reply::Loading => return Err("Loading floor plan…".into()),
        Reply::Off => return Err("Set the router agent's address in Settings.".into()),
    };
    Ok(Data {
        layout_text: if v["layout"].is_object() { v["layout"].to_string() } else { String::new() },
        pins: pins_of(&v["pins"]),
        surveys: v["surveys"].as_array().into_iter().flatten().filter_map(survey_of).collect(),
        clients: v["clients"].as_array().into_iter().flatten().map(|c| Client {
            mac: c["mac"].as_str().unwrap_or("").into(), name: c["name"].as_str().unwrap_or("").into(),
            band: c["band"].as_str().unwrap_or("").into(), signal: c["signal"].as_i64(),
        }).collect(),
        presence,
    })
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let sample = st.sample;
    #[cfg(target_arch = "wasm32")]
    if let Some(Ok(read)) = st.floorplan.picked.as_ref().map(|r| r.try_recv()) {
        st.floorplan.picked = None;
        import(&mut st.floorplan, sample, read);
    }
    if !sample {
        send(st);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(path) = ui.ctx().input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())) {
        import(&mut st.floorplan, sample, read_file(&path));
    }
    let data = if sample { Ok(sample_data(sim, &mut st.floorplan)) } else { agent_data(st) };
    let data = match data {
        Ok(d) => d,
        Err(why) => return body(ui, |ui| muted(ui, &tr(&why))),
    };
    let layout = serde_json::from_str::<Value>(&data.layout_text).ok().and_then(|v| parse(&v));
    body(ui, |ui| {
        let Some(layout) = layout else {
            card(ui, |ui| {
                title(ui, "No floor plan yet");
                muted(ui, "Import a floor plan JSON file, or drop it on this window.");
                importer(ui, &mut st.floorplan, sample);
                note(ui, &st.floorplan);
            });
            return;
        };
        plan(ui, st, &layout, &data);
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn read_file(path: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes)
}

fn importer(ui: &mut Ui, v: &mut View, sample: bool) {
    #[cfg(not(target_arch = "wasm32"))]
    ui.horizontal_wrapped(|ui| {
        text_input(ui, &mut v.path, "Path to a floor plan JSON file", 260.0, false);
        if button(ui, "Import floor plan (JSON)", false).clicked() {
            let path = std::path::PathBuf::from(v.path.trim());
            import(v, sample, read_file(&path));
        }
    });
    #[cfg(target_arch = "wasm32")]
    if button(ui, "Import floor plan (JSON)", false).clicked() {
        let _ = (sample, text_input);
        let (tx, rx) = std::sync::mpsc::channel();
        v.picked = Some(rx);
        let ctx = ui.ctx().clone();
        let _ = crate::webapp::files::pick(".json,application/json", move |file| {
            crate::webapp::files::read(file, MAX_BYTES as u64, move |_, data| {
                let _ = tx.send(data);
                ctx.request_repaint();
            });
        });
    }
}

fn note(ui: &mut Ui, v: &View) {
    let p = pal(ui);
    if let Some((text, good)) = &v.note {
        ui.label(rt(tr(text), 12.5, if *good { p.ok } else { p.bad }));
    }
}

fn grade(ui: &Ui, dbm: f32) -> Color32 {
    let p = pal(ui);
    if dbm >= -65.0 { p.ok } else if dbm >= -72.0 { p.warn } else { p.bad }
}

fn heat_color(rssi: f32) -> [f32; 4] {
    const STOPS: [(f32, [f32; 4]); 7] = [
        (-35.0, [16.0, 185.0, 129.0, 148.0]), (-48.0, [34.0, 197.0, 94.0, 140.0]), (-58.0, [132.0, 204.0, 22.0, 134.0]),
        (-66.0, [250.0, 204.0, 21.0, 136.0]), (-73.0, [249.0, 115.0, 22.0, 144.0]), (-80.0, [239.0, 68.0, 68.0, 148.0]), (-88.0, [99.0, 102.0, 241.0, 132.0]),
    ];
    if rssi >= STOPS[0].0 {
        return STOPS[0].1;
    }
    for w in STOPS.windows(2) {
        let ((a, ca), (b, cb)) = (w[0], w[1]);
        if rssi >= b {
            let t = (a - rssi) / (a - b);
            return std::array::from_fn(|i| ca[i] + (cb[i] - ca[i]) * t);
        }
    }
    STOPS[6].1
}

fn over(below: Color32, color: [f32; 4]) -> Color32 {
    let a = color[3] / 255.0;
    let mix = |b: u8, c: f32| (b as f32 * (1.0 - a) + c * a) as u8;
    Color32::from_rgb(mix(below.r(), color[0]), mix(below.g(), color[1]), mix(below.b(), color[2]))
}

/// Rooms and signal as one picture: egui cannot fill the L-shapes rooms often have.
fn picture(layout: &Layout, field: Option<&Field>, presence: &[Presence], surface: Color32, width: usize) -> egui::ColorImage {
    let height = ((width as f32 * layout.height / layout.width) as usize).clamp(1, width * 4);
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let p = ((x as f32 + 0.5) / width as f32 * layout.width, (y as f32 + 0.5) / height as f32 * layout.height);
            if !inside(p, &layout.outline) {
                pixels.push(Color32::TRANSPARENT);
                continue;
            }
            let mut color = surface;
            if let Some(room) = layout.rooms.iter().find(|r| inside(p, &r.poly)) {
                if presence.iter().any(|s| s.room == room.id && s.occupied == Some(true)) {
                    color = over(color, [16.0, 185.0, 129.0, 60.0]);
                } else if room.tint == "wet" {
                    color = over(color, [56.0, 189.0, 248.0, 24.0]);
                } else if room.tint == "balcony" || room.tint == "hall" {
                    color = over(color, [148.0, 163.0, 184.0, 20.0]);
                }
            }
            if let Some(s) = field.and_then(|f| f.at(p)) {
                color = over(color, heat_color(s.rssi));
            }
            pixels.push(color);
        }
    }
    egui::ColorImage::new([width, height], pixels)
}

fn key(layout: &str, aps: &[(String, Point)], surveys: &[Survey], presence: &[Presence], band: usize, surface: Color32, width: usize) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (layout, band, surface, width).hash(&mut h);
    for (id, p) in aps {
        (id, p.0 as i32, p.1 as i32).hash(&mut h);
    }
    for s in surveys {
        (&s.id, s.stale).hash(&mut h);
    }
    for s in presence {
        (&s.room, s.occupied).hash(&mut h);
    }
    h.finish()
}

fn ap_name(id: &str) -> String {
    if id == "router" { tr("Main router") } else { id.to_string() }
}

fn plan(ui: &mut Ui, st: &mut State, layout: &Layout, data: &Data) {
    let sample = st.sample;
    let v = &mut st.floorplan;
    // a position moved here stays until the router says the same
    if v.moved.as_ref().is_some_and(|m| *m == data.pins) {
        v.moved = None;
    }
    let pins = v.moved.clone().unwrap_or_else(|| data.pins.clone());
    let aps = access_points(layout, &pins);
    let five = Field::new(layout, true, &aps, &data.surveys);
    let two = Field::new(layout, false, &aps, &data.surveys);

    ui.horizontal_wrapped(|ui| {
        if !v.measuring {
            seg(ui, &mut v.band, &["5G", "2.4G", "Flat"], false);
            if pins != BTreeMap::new() && button(ui, "Reset positions", false).clicked() {
                move_pins(v, sample, BTreeMap::new());
                if let Some(h) = v.sample.as_mut() {
                    h.pins.clear();
                }
            }
            if button(ui, "Measure", false).clicked() {
                v.measuring = true;
                v.band = v.band.min(1);
                v.note = None;
            }
            if button(ui, "Remove floor plan", false).clicked() {
                if sample {
                    v.sample = Some(SampleHome { layout: String::new(), ..SampleHome::default() });
                } else {
                    v.queue.push_back(json!({"action": "layout-remove"}));
                }
            }
        } else {
            muted(ui, if v.sending { "Measuring…" } else { "Tap the plan where you are standing" });
            if !data.surveys.is_empty() {
                if button(ui, &trf("Clear ({})", &[&data.surveys.len().to_string()]), false).clicked() {
                    v.ask_clear = true;
                }
                if button(ui, "Routers were moved", false).clicked() {
                    if let Some(h) = v.sample.as_mut() {
                        h.surveys.iter_mut().for_each(|s| s.stale = true);
                    } else {
                        v.queue.push_back(json!({"action": "mark-moved"}));
                    }
                }
            }
            if button(ui, "Done", true).clicked() {
                v.measuring = false;
                v.choose_device = false;
            }
            if v.choose_device && !sample {
                let mut names = vec![tr("Detect this device")];
                names.extend(data.clients.iter().map(|c| {
                    let name = if c.name.is_empty() { &c.mac } else { &c.name };
                    format!("{name} ({})", c.band)
                }));
                let labels: Vec<&str> = names.iter().map(String::as_str).collect();
                v.device = v.device.min(data.clients.len());
                select(ui, "floorplan device", &mut v.device, &labels, 220.0);
            }
        }
    });
    if let Some(yes) = confirm(ui.ctx(), egui::Id::unique("floorplan clear"), v.ask_clear, "Remove all measurements?", "The signal map goes back to the model estimate.", "Remove", true) {
        v.ask_clear = false;
        if yes {
            if let Some(h) = v.sample.as_mut() {
                h.surveys.clear();
            } else {
                v.queue.push_back(json!({"action": "clear"}));
            }
        }
    }
    note(ui, v);
    ui.add_space(8.0);

    let band = v.band;
    if ui.available_width() > 960.0 {
        ui.columns(2, |c| {
            stage(&mut c[0], v, sample, layout, data, &aps, &pins, &five, &two);
            cards(&mut c[1], band, layout, data, &five, &two);
        });
    } else {
        stage(ui, v, sample, layout, data, &aps, &pins, &five, &two);
        cards(ui, band, layout, data, &five, &two);
    }
}

fn dbm(s: Option<rf::Sample>) -> String {
    s.map_or("—".to_string(), |s| format!("{:.0} dBm", s.rssi))
}

#[allow(clippy::too_many_arguments)]
fn stage(ui: &mut Ui, v: &mut View, sample: bool, layout: &Layout, data: &Data, aps: &[(String, Point)], pins: &BTreeMap<String, Point>, five: &Field, two: &Field) {
    let p = pal(ui);
    // the plan, as large as the page allows
    let scale = (ui.available_width().min(720.0) / layout.width).min(640.0 / layout.height);
    let (area, resp) = ui.allocate_exact_size(vec2(layout.width * scale, layout.height * scale), Sense::click_and_drag());
    let to = |q: Point| pos2(area.left() + q.0 * scale, area.top() + q.1 * scale);
    let back = |q: egui::Pos2| (((q.x - area.left()) / scale).clamp(0.0, layout.width), ((q.y - area.top()) / scale).clamp(0.0, layout.height));
    let field = match v.band { 0 => Some(five), 1 => Some(two), _ => None };
    let width = if v.dragging.is_some() { 80 } else { 220 };
    let now = key(&data.layout_text, aps, &data.surveys, &data.presence, v.band, p.surface, width);
    if v.texture.as_ref().is_none_or(|t| t.0 != now) {
        let image = picture(layout, field, &data.presence, p.surface, width);
        v.texture = Some((now, ui.ctx().load_texture("floorplan", image, egui::TextureOptions::LINEAR)));
    }
    let painter = ui.painter_at(area.expand(8.0));
    if let Some((_, t)) = &v.texture {
        painter.image(t.id(), area, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
    for &(a, b, kind) in &layout.walls {
        let stroke = match kind {
            Wall::LoadBearing => Stroke::new(6.0, p.ink),
            Wall::Exterior => Stroke::new(6.0, p.ink2),
            Wall::Partition => Stroke::new(3.0, p.ink3),
            Wall::Glass => Stroke::new(2.0, p.blue),
        };
        painter.line_segment([to(a), to(b)], stroke);
    }
    for room in &layout.rooms {
        painter.text(to(room.label), Align2::CENTER_CENTER, &room.name, FontId::proportional(13.0), p.ink);
        if let Some(a) = &room.area {
            painter.text(to(room.label) + vec2(0.0, 15.0), Align2::CENTER_CENTER, a, FontId::proportional(11.0), p.ink2);
        }
        if data.presence.iter().any(|s| s.room == room.id && s.occupied == Some(true)) {
            painter.text(to(room.label) + vec2(0.0, 30.0), Align2::CENTER_CENTER, tr("Occupied"), FontId::proportional(11.0), p.ok);
        }
    }
    let mark = |at: egui::Pos2, text: &str, kind: crate::icons::Kind| {
        crate::icons::device_glyph(&painter, Rect::from_center_size(at, vec2(28.0, 28.0)), kind, p.surface.r() < 128);
        painter.text(at + vec2(0.0, 22.0), Align2::CENTER_CENTER, text, FontId::proportional(11.0), p.ink);
    };
    if let Some(g) = layout.gateway {
        mark(to(g), &tr("Gateway"), crate::icons::Kind::Nas);
    }
    for (id, at) in aps {
        mark(to(*at), &ap_name(id), crate::icons::Kind::Ap);
    }
    let five_now = v.band != 1;
    let mut markers = Vec::new();
    if v.measuring {
        for s in data.surveys.iter().filter(|s| !s.stale) {
            let dbm = rf::downlink(s.rssi, s.tx_power, s.band == "5g");
            let at = to(s.at);
            painter.circle_filled(at, 11.0, grade(ui, dbm));
            painter.text(at, Align2::CENTER_CENTER, format!("{dbm:.0}"), FontId::proportional(10.0), p.surface);
            markers.push((at, s.id.clone()));
        }
    }

    // drag an access point; tap to measure or to remove a measurement
    if resp.drag_started() {
        let from = ui.input(|i| i.pointer.press_origin());
        v.dragging = from.and_then(|q| aps.iter().find(|a| to(a.1).distance(q) < 24.0)).map(|a| a.0.clone());
    }
    if let (Some(id), Some(q)) = (v.dragging.clone(), resp.interact_pointer_pos()) {
        let mut next = pins.clone();
        next.insert(id, back(q));
        v.moved = Some(next.clone());
        if resp.drag_stopped() {
            v.dragging = None;
            move_pins(v, sample, next);
        }
    } else if resp.drag_stopped() {
        v.dragging = None;
    }
    if v.measuring && resp.clicked() && !v.sending && v.queue.is_empty() {
        if let Some(q) = resp.interact_pointer_pos() {
            let here = back(q);
            if let Some((_, id)) = markers.iter().find(|m| m.0.distance(q) < 12.0) {
                if let Some(h) = v.sample.as_mut() {
                    h.surveys.retain(|s| &s.id != id);
                } else {
                    v.queue.push_back(json!({"action": "delete", "id": id}));
                }
            } else if inside(here, &layout.outline) {
                if let Some(h) = v.sample.as_mut() {
                    let field = if five_now { five } else { two };
                    let n = h.surveys.len();
                    if let Some(s) = field.at(here) {
                        h.surveys.push(Survey {
                            id: format!("sample {n} {} {}", here.0, here.1), at: here, band: if five_now { "5g" } else { "2.4g" }.into(),
                            ap: field.ap_id(s.ap).into(), rssi: s.rssi - 4.0 + (n % 3) as f32 * 3.0, tx_power: None, ap_at: None, stale: false, name: String::new(),
                        });
                    }
                } else {
                    let mac = v.device.checked_sub(1).and_then(|i| data.clients.get(i)).map(|c| c.mac.as_str());
                    v.queue.push_back(json!({"action": "capture", "x": here.0.round(), "y": here.1.round(), "mac": mac}));
                    v.note = None;
                }
            }
        }
    }
    if let Some(q) = resp.hover_pos() {
        let here = back(q);
        ui.label(rt(format!("5G {}  /  2.4G {}", dbm(five.at(here)), dbm(two.at(here))), 12.0, p.ink2));
    } else {
        ui.label(rt(format!("{}: ≥-65 · -72 · <-72 dBm", tr("Signal")), 12.0, p.ink3));
    }
    importer(ui, v, sample);
}

fn cards(ui: &mut Ui, band: usize, layout: &Layout, data: &Data, five: &Field, two: &Field) {
    let p = pal(ui);
    ui.add_space(12.0);
    card(ui, |ui| {
        let shown = if band == 1 { two } else { five };
        ui.horizontal(|ui| {
            title(ui, "Room signal");
            let badge_text = if shown.used > 0 { trf("Calibrated with {} points", &[&shown.used.to_string()]) } else { tr("Model estimate") };
            muted(ui, &badge_text);
        });
        egui::Grid::new("floorplan rooms").num_columns(4).spacing(vec2(16.0, 6.0)).show(ui, |ui| {
            for head in ["Room", "Access point / walls", "5 GHz", "2.4 GHz"] {
                th(ui, head);
            }
            ui.end_row();
            for (i, room) in layout.rooms.iter().enumerate().filter(|r| !r.1.excluded) {
                let ((a, n5), (b, _)) = (five.room(i), two.room(i));
                ui.label(raw(&room.name, 13.0, p.ink));
                let through = a.map_or("—".to_string(), |s| {
                    let walls = if s.walls.load > 0 { trf("{} load-bearing", &[&s.walls.load.to_string()]) } else if s.walls.other > 0 { trf("{} walls", &[&s.walls.other.to_string()]) } else { tr("direct") };
                    let source = if n5 > 0 { trf("measured {}", &[&n5.to_string()]) } else if s.calibrated { tr("calibrated") } else { tr("estimated") };
                    format!("{} · {walls} · {source}", ap_name(five.ap_id(s.ap)))
                });
                ui.label(raw(through, 12.0, p.ink2));
                for s in [a, b] {
                    let color = s.map_or(p.ink3, |s| grade(ui, s.rssi));
                    ui.label(raw(dbm(s), 13.0, color));
                }
                ui.end_row();
            }
        });
    });
    if !data.presence.is_empty() {
        ui.add_space(12.0);
        card(ui, |ui| {
            title(ui, "Presence");
            let now = crate::clock::SystemTime::now().duration_since(crate::clock::SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            for s in &data.presence {
                let room = layout.rooms.iter().find(|r| r.id == s.room).map_or(s.room.as_str(), |r| r.name.as_str());
                let state = match s.occupied { Some(true) => tr("Occupied"), Some(false) => tr("Empty"), None => "—".into() };
                let age = s.changed_at.map_or(String::new(), |t| format!(" · {}", ago(now.saturating_sub(t))));
                ui.horizontal(|ui| {
                    ui.label(raw(room, 13.0, p.ink));
                    ui.label(raw(format!("{state} · {}{age}", s.name), 12.0, p.ink2));
                });
            }
        });
    }
    ui.add_space(12.0);
    card(ui, |ui| {
        let mut weak: Vec<&Client> = data.clients.iter().filter(|c| c.signal.is_some_and(|s| s < -65)).collect();
        weak.sort_by_key(|c| c.signal);
        title(ui, "Weak signal devices");
        if weak.is_empty() {
            muted(ui, if data.clients.is_empty() { "No Wi-Fi devices are known." } else { "All connected devices have a good signal." });
        }
        for c in weak {
            ui.horizontal(|ui| {
                ui.label(raw(if c.name.is_empty() { &c.mac } else { &c.name }, 13.0, p.ink));
                ui.label(raw(format!("{} · {} dBm", c.band, c.signal.unwrap_or(0)), 12.0, p.warn));
            });
        }
    });
}

fn move_pins(v: &mut View, sample: bool, pins: BTreeMap<String, Point>) {
    if sample {
        if let Some(h) = v.sample.as_mut() {
            h.pins = pins;
        }
        v.moved = None;
    } else {
        let all: serde_json::Map<String, Value> = pins.iter().map(|(k, p)| (k.clone(), json!({"x": p.0.round(), "y": p.1.round()}))).collect();
        v.moved = Some(pins.iter().map(|(k, p)| (k.clone(), (p.0.round(), p.1.round()))).collect());
        v.queue.push_back(json!({"action": "pins", "pins": all}));
    }
}

#[cfg(test)]
#[path = "floorplan_tests.rs"]
mod tests;
