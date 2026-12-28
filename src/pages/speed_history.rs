//! Stored results of all three tests and the picture of one. The agent keeps them

use super::lan::Measured;
use super::num;
use crate::agent::Reply;
use crate::clock::SystemTime;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::speedtest::Report;
use crate::theme::{pal, pal_for, Pal};
use crate::widgets::*;
use crate::widgets_controls::{table_header, table_row};
use crate::State;
use egui::{pos2, vec2, Align, Align2, FontId, Layout, Rect, Sense, Stroke, Ui};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PATH: &str = "/api/speed-history";
const DELETE: &str = "/api/speed-history/delete";
/// Rows shown before "Show all".
const SHORT: usize = 8;
const FILTERS: [(&str, &str); 4] = [("All", ""), ("Internet", "wan"), ("LAN", "lan"), ("Proxy", "proxy")];

#[derive(Default)]
pub struct View {
    /// The list is folded out.
    shown: bool,
    filter: usize,
    all: bool,
    /// The result whose picture is open.
    open: Option<Value>,
    /// The other theme than the app's.
    flip: bool,
    ask_clear: bool,
    reload: bool,
    error: Option<String>,
    /// What became of the picture; filled when the frame is taken.
    said: Arc<Mutex<Option<String>>>,
}

impl View {
    pub fn reload(&mut self) {
        self.reload = true;
    }
}

/// At most 48 points of a chart, evenly taken.
fn thin(samples: &[(f32, SystemTime)]) -> Vec<f32> {
    let step = samples.len().div_ceil(48).max(1);
    samples.iter().step_by(step).map(|s| s.0).collect()
}

/// Keeps a finished internet test, if there is an agent to keep it.
pub fn record(st: &mut State, router: bool, r: &Report) {
    if r.down_mbps.is_none() && r.up_mbps.is_none() {
        return;
    }
    let target = if router { st.title().to_string() } else { "this computer".into() };
    let body = json!({"mode": "wan", "target": target, "down": r.down_mbps, "up": r.up_mbps, "latency": r.latency_ms,
        "trend_down": thin(&st.speed_trace[0]), "trend_up": thin(&st.speed_trace[1])});
    st.agent.post(PATH, body);
}

pub fn record_lan(st: &mut State, m: &Measured, trace: &[Vec<(f32, SystemTime)>; 2]) {
    let body = json!({"mode": "lan", "target": "", "down": m.down, "up": m.up, "latency": m.latency, "jitter": m.jitter,
        "trend_down": thin(&trace[0]), "trend_up": thin(&trace[1])});
    st.agent.post(PATH, body);
}

/// `2026-01-31 14:05 UTC`.
fn stamp(at: u64) -> String {
    // days since 1970 to the calendar, after Howard Hinnant's `civil_from_days`
    let z = at / 86_400 + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!("{year}-{month:02}-{day:02} {:02}:{:02} UTC", at / 3600 % 24, at / 60 % 60)
}

fn mode_name(mode: &str) -> &'static str {
    FILTERS.iter().find(|f| f.1 == mode).map_or("Internet", |f| f.0)
}

fn value(v: &Value, k: &str) -> Option<f32> {
    v[k].as_f64().map(|n| n as f32)
}

fn target(v: &Value) -> String {
    match v["target"].as_str().unwrap_or("") {
        "this computer" => tr("This computer"),
        t => t.to_string(),
    }
}

/// `12-31 14:05`, or how long ago within a day.
fn short(at: u64) -> String {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    if now.saturating_sub(at) < 86_400 { ago(now.saturating_sub(at)) } else { stamp(at)[5..16].to_string() }
}

fn chevron(ui: &Ui, c: egui::Pos2, down: bool, color: egui::Color32) {
    let d = if down { 2.5 } else { -2.5 };
    let s = Stroke::new(1.4, color);
    ui.painter().line_segment([pos2(c.x - 4.5, c.y - d), pos2(c.x, c.y + d)], s);
    ui.painter().line_segment([pos2(c.x, c.y + d), pos2(c.x + 4.5, c.y - d)], s);
}

/// The line that folds the history out: how many results there are and, while folded, the last one.
fn head(ui: &mut Ui, open: &mut bool, count: &str, last: Option<&Value>) {
    let p = pal(ui);
    hline(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
    let name = tr("Test history");
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
    focus_ring(ui, r, 8.0, &resp);
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        *open = !*open;
    }
    let y = r.center().y;
    icons::draw(ui.painter(), Icon::Clock, Rect::from_center_size(pos2(r.left() + 12.0, y), vec2(15.0, 15.0)), p.ink3);
    let title = ui.painter().text(pos2(r.left() + 28.0, y), Align2::LEFT_CENTER, name, FontId::proportional(13.5), if resp.hovered() { p.blue } else { p.ink });
    let count = ui.painter().text(pos2(title.right() + 8.0, y), Align2::LEFT_CENTER, count, FontId::proportional(12.0), p.ink3);
    chevron(ui, pos2(r.right() - 8.0, y), !*open, p.ink3);
    let Some(v) = last.filter(|_| !*open) else { return };
    let room = Rect::from_min_max(pos2(count.right() + 12.0, r.top()), pos2(r.right() - 24.0, r.bottom()));
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(Layout::right_to_left(Align::Center)));
    ui.spacing_mut().item_spacing.x = 10.0;
    let wide = room.width() > 320.0;
    if wide {
        ui.label(raw(short(v["at"].as_u64().unwrap_or(0)), 11.0, p.ink3));
        if let Some(ms) = value(v, "latency") {
            ui.label(raw(format!("{ms:.0} ms"), 11.0, p.ink2));
        }
    }
    rl(&mut ui, format!("↓ {}", num(value(v, "down"))), 11.5, p.down);
    rl(&mut ui, format!("↑ {}", num(value(v, "up"))), 11.5, p.up);
    if wide {
        ui.label(rt("Last", 11.0, p.ink3));
    }
}

/// The rows as a table; a narrow page leaves out the target and the latency.
/// Returns what is to be deleted.
fn table(ui: &mut Ui, rows: &[&Value], open: &mut Option<Value>) -> Option<Value> {
    let p = pal(ui);
    let room = ui.available_width() - 24.0;
    let columns: &[(usize, &str, f32)] = if room > 520.0 {
        &[(0, "Time", 0.17), (1, "Mode", 0.11), (2, "Target", 0.21), (3, "Upload", 0.12), (4, "Download", 0.12), (5, "Latency", 0.17), (6, "", 0.10)]
    } else {
        &[(0, "Time", 0.28), (1, "Mode", 0.20), (3, "Upload", 0.17), (4, "Download", 0.19), (6, "", 0.16)]
    };
    let head: Vec<(&str, f32)> = columns.iter().map(|c| (c.1, c.2 * room)).collect();
    let widths: Vec<f32> = head.iter().map(|c| c.1).collect();
    table_header(ui, &head);
    let mut delete = None;
    for (n, v) in rows.iter().enumerate() {
        let at = v["at"].as_u64().unwrap_or(0);
        let speed = |k: &str| value(v, k).map_or("–".to_string(), |n| format!("{} Mbps", num(Some(n))));
        let row = table_row(ui, (n, at), &widths, |ui, i| match columns[i].0 {
            0 => { ui.label(raw(short(at), 12.0, p.ink2)).on_hover_text(stamp(at)); }
            // `badge` would grow to the height of the cell
            1 => {
                let name = tr(mode_name(v["mode"].as_str().unwrap_or("")));
                let (r, _) = ui.allocate_exact_size(vec2(text_width(ui, &name, 11.0) + 12.0, 19.0), Sense::hover());
                ui.painter().rect_filled(r, 4.0, p.subtle);
                ui.painter().text(r.center(), Align2::CENTER_CENTER, name, FontId::proportional(11.0), p.ink2);
            }
            2 => { ui.label(raw(Some(target(v)).filter(|t| !t.is_empty()).unwrap_or_else(|| "–".into()), 12.5, p.ink)); }
            3 => { rl(ui, format!("↑ {}", speed("up")), 12.0, p.up); }
            4 => { rl(ui, format!("↓ {}", speed("down")), 12.0, p.down); }
            5 => {
                let ms = |k: &str| value(v, k).map(|n| format!("{n:.1}"));
                let text = match (ms("latency"), ms("jitter")) {
                    (Some(l), Some(j)) => format!("{l} / {j} ms"),
                    (Some(l), None) => format!("{l} ms"),
                    _ => "–".into(),
                };
                ui.label(raw(text, 12.0, p.ink2));
            }
            _ => {
                if link(ui, "Delete").clicked() {
                    delete = Some(json!({"id": v["id"]}));
                }
            }
        });
        if row.on_hover_text(tr("Show the result")).clicked() {
            *open = Some((*v).clone());
        }
    }
    delete
}

pub fn show(ui: &mut Ui, st: &mut State, tab: usize) {
    let p = pal(ui);
    let reload = std::mem::take(&mut st.speed_page.history.reload);
    // a change made here is asked for again at once by the agent link
    let every = if reload { Duration::ZERO } else { Duration::from_secs(20) };
    let answer = match st.agent.get(PATH, every) {
        Reply::Ready(v) => Some(Ok(v["items"].as_array().cloned().unwrap_or_default())),
        Reply::Failed(e) => Some(Err(e.to_string())),
        Reply::Off => None,
        Reply::Loading => Some(Ok(Vec::new())),
    };
    for path in [PATH, DELETE] {
        while let Some(result) = st.agent.take_result(path) {
            st.speed_page.history.error = result.err();
        }
    }
    let mode = ["wan", "lan", "proxy"][tab.min(2)];
    let items = match answer {
        Some(Ok(items)) => items,
        other => {
            head(ui, &mut st.speed_page.history.shown, "–", None);
            match other {
                Some(Err(e)) => { ui.label(raw(crate::pages::messages::error(&e), 13.0, p.bad)); }
                _ => muted(ui, "Results are kept by the router agent. Set its address in Settings."),
            }
            return;
        }
    };
    let view = &mut st.speed_page.history;
    head(ui, &mut view.shown, &items.len().to_string(), items.iter().find(|v| v["mode"] == mode));
    if let Some(e) = &view.error {
        ui.label(raw(crate::pages::messages::error(e), 12.5, p.bad));
    }
    let mut delete = None;
    if view.shown {
        let filter = FILTERS[view.filter.min(3)].1;
        let rows: Vec<&Value> = items.iter().filter(|v| filter.is_empty() || v["mode"] == filter).collect();
        ui.horizontal(|ui| {
            seg(ui, &mut view.filter, &FILTERS.map(|f| f.0), false);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(raw(trf("Results: {}", &[&rows.len().to_string()]), 12.0, p.ink3));
            });
        });
        ui.add_space(8.0);
        if rows.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(14.0);
                muted(ui, "No results yet.");
                ui.add_space(14.0);
            });
        } else {
            let count = if view.all { rows.len() } else { SHORT.min(rows.len()) };
            delete = table(ui, &rows[..count], &mut view.open);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if rows.len() > SHORT && link(ui, if view.all { "Show fewer" } else { "Show all" }).clicked() {
                    view.all = !view.all;
                }
                if link(ui, if view.ask_clear { "Really delete every result?" } else { "Delete history" }).clicked() {
                    if view.ask_clear {
                        delete = Some(json!({"all": true}));
                    }
                    view.ask_clear = !view.ask_clear;
                }
            });
        }
    }
    if let Some(body) = delete {
        st.agent.post(DELETE, body);
    }
    dialog(ui.ctx(), st);
}

enum Keep {
    Copy,
    Save,
}

fn dialog(ctx: &egui::Context, st: &mut State) {
    let view = &mut st.speed_page.history;
    let Some(item) = view.open.clone() else { return };
    let dark = st.dark != view.flip;
    let closed = egui::Modal::new(egui::Id::unique("speed-result")).show(ctx, |ui| {
        let p = pal(ui);
        let rect = picture(ui, &item, pal_for(dark));
        ui.add_space(10.0);
        let mut close = false;
        ui.horizontal(|ui| {
            if button(ui, "Copy image", true).clicked() {
                take(ui.ctx(), rect, Keep::Copy, view.said.clone());
            }
            if button(ui, "Save PNG", false).clicked() {
                take(ui.ctx(), rect, Keep::Save, view.said.clone());
            }
            if button(ui, "Switch theme", false).clicked() {
                view.flip = !view.flip;
            }
            close = button(ui, "Close", false).clicked();
        });
        if let Some(said) = view.said.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            ui.label(raw(said.as_str(), 12.0, p.ink3));
        }
        close
    });
    if closed.inner || closed.should_close() {
        view.open = None;
        view.said = Default::default();
    }
}

/// The card of one result; where it was drawn.
fn picture(ui: &mut Ui, v: &Value, p: &Pal) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(380.0, 330.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, p.bg);
    painter.rect(rect.shrink(12.0), 14.0, p.surface, Stroke::new(1.0, p.hairline), egui::StrokeKind::Inside);
    let inner = rect.shrink(30.0);
    let text = |x: f32, y: f32, anchor: Align2, s: String, size: f32, color| {
        painter.text(pos2(x, inner.top() + y), anchor, s, FontId::proportional(size), color);
    };
    let mode = v["mode"].as_str().unwrap_or("");
    text(inner.left(), 0.0, Align2::LEFT_TOP, trf("Speed test · {}", &[&tr(mode_name(mode))]), 16.0, p.ink);
    text(inner.right(), 2.0, Align2::RIGHT_TOP, "RustyLab OS".into(), 12.0, p.ink3);
    text(inner.left(), 24.0, Align2::LEFT_TOP, stamp(v["at"].as_u64().unwrap_or(0)), 12.0, p.ink3);
    text(inner.right(), 24.0, Align2::RIGHT_TOP, target(v), 12.0, p.ink2);
    for (x, label, k, color) in [(inner.left(), "Download", "down", p.down), (inner.center().x + 10.0, "Upload", "up", p.up)] {
        text(x, 56.0, Align2::LEFT_TOP, tr(label), 12.0, p.ink3);
        text(x, 72.0, Align2::LEFT_TOP, num(value(v, k)), 40.0, color);
        text(x, 118.0, Align2::LEFT_TOP, "Mbps".into(), 12.0, p.ink2);
    }
    let ms = |k: &str| value(v, k).map_or("–".to_string(), |n| format!("{n:.1} ms"));
    text(inner.left(), 144.0, Align2::LEFT_TOP, format!("{}  {}", tr("Latency"), ms("latency")), 13.0, p.ink2);
    text(inner.right(), 144.0, Align2::RIGHT_TOP, format!("{}  {}", tr("Jitter"), ms("jitter")), 13.0, p.ink2);
    // the course: download green, upload blue, one bar for each point, newest on the right
    let trends = ["trend_down", "trend_up"].map(|k| v[k].as_array().into_iter().flatten().filter_map(Value::as_f64).collect::<Vec<_>>());
    let top = trends.iter().flatten().fold(1.0f64, |a, b| a.max(*b));
    let mid = inner.top() + 220.0;
    if trends.iter().all(Vec::is_empty) {
        text(inner.center().x, 215.0, Align2::CENTER_CENTER, tr("No samples"), 12.0, p.ink3);
    } else {
        painter.hline(inner.x_range(), mid, Stroke::new(1.0, p.track));
        for (samples, color, way) in [(&trends[0], p.down, 1.0f32), (&trends[1], p.up, -1.0)] {
            for (n, s) in samples.iter().rev().take(48).enumerate() {
                let x = inner.right() - 2.0 - n as f32 * 6.0;
                let h = (s / top) as f32 * 36.0;
                painter.line_segment([pos2(x, mid + way), pos2(x, mid + way * (1.0 + h.max(1.0)))], Stroke::new(2.0, color));
            }
        }
    }
    rect
}

/// Asks for the frame as drawn and keeps the part with the card.
fn take(ctx: &egui::Context, rect: Rect, keep: Keep, said: Arc<Mutex<Option<String>>>) {
    let (ctx2, scale) = (ctx.clone(), ctx.pixels_per_point());
    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
        let cut = crop(&img, rect, scale);
        let text = match keep {
            Keep::Copy => {
                ctx2.copy_image(cut);
                tr("The picture is copied.")
            }
            Keep::Save => save(&cut).map_or_else(|e| trf("Not saved: {}", &[&tr(&e)]), |name| trf("Saved {}", &[&name])),
        };
        *said.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
        ctx2.request_repaint();
    })));
    ctx.request_repaint();
}

fn crop(img: &egui::ColorImage, rect: Rect, scale: f32) -> egui::ColorImage {
    let [w, h] = img.resolution();
    let at = |v: f32, max: usize| ((v * scale).round().max(0.0) as usize).min(max);
    let (x0, y0, x1, y1) = (at(rect.left(), w), at(rect.top(), h), at(rect.right(), w), at(rect.bottom(), h));
    let pixels = (y0..y1).flat_map(|y| img.pixels()[y * w + x0..y * w + x1].iter().copied()).collect();
    egui::ColorImage::new([x1 - x0, y1 - y0], pixels)
}

/// A PNG without compression, so that the browser build needs no image library.
fn png(img: &egui::ColorImage) -> Vec<u8> {
    fn crc(data: &[u8]) -> u32 {
        !data.iter().fold(!0u32, |c, b| (0..8).fold(c ^ u32::from(*b), |c, _| (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())))
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let from = out.len();
        out.extend(kind);
        out.extend(data);
        let sum = crc(&out[from..]);
        out.extend(sum.to_be_bytes());
    }
    let [w, h] = img.resolution();
    let mut rows = Vec::with_capacity(h * (w * 4 + 1));
    for row in img.pixels().chunks(w.max(1)) {
        rows.push(0);
        rows.extend(row.iter().flat_map(|c| [c.r(), c.g(), c.b(), 255]));
    }
    // zlib with stored blocks
    let mut z = vec![0x78, 0x01];
    let mut blocks = rows.chunks(65_535).peekable();
    while let Some(block) = blocks.next() {
        z.push(u8::from(blocks.peek().is_none()));
        z.extend((block.len() as u16).to_le_bytes());
        z.extend((!(block.len() as u16)).to_le_bytes());
        z.extend(block);
    }
    let (a, b) = rows.iter().fold((1u32, 0u32), |(a, b), x| {
        let a = (a + u32::from(*x)) % 65_521;
        (a, (b + a) % 65_521)
    });
    z.extend(((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let head = [&(w as u32).to_be_bytes()[..], &(h as u32).to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
    chunk(&mut out, b"IHDR", &head);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

const NAME: &str = "rustylab-speed";

#[cfg(target_arch = "wasm32")]
fn save(img: &egui::ColorImage) -> Result<String, String> {
    let name = format!("{NAME}.png");
    crate::webapp::files::download(&name, "image/png", &png(img)).map(|()| name)
}

/// Into the Downloads folder, never over an existing file.
#[cfg(not(target_arch = "wasm32"))]
fn save(img: &egui::ColorImage) -> Result<String, String> {
    use std::io::Write;
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).ok_or("no home folder")?;
    let dir = std::path::PathBuf::from(home).join("Downloads");
    let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let path = dir.join(format!("{NAME}-{secs}.png"));
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(&dir)?;
        std::fs::OpenOptions::new().write(true).create_new(true).open(&path)?.write_all(&png(img))
    };
    write().map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_is_a_png_of_the_card_alone() {
        let pixels = (0..300 * 100).map(|i| egui::Color32::from_rgb((i % 251) as u8, 7, 9)).collect();
        let img = egui::ColorImage::new([300, 100], pixels);
        let cut = crop(&img, Rect::from_min_size(pos2(5.0, 5.0), vec2(200.0, 80.0)), 1.0);
        assert_eq!(cut.resolution(), [200, 80]);
        let back = image::load_from_memory(&png(&img)).unwrap().to_rgba8();
        assert_eq!((back.width(), back.height()), (300, 100));
        assert_eq!(back.get_pixel(299, 99).0, [((300 * 100 - 1) % 251) as u8, 7, 9, 255]);
    }

    #[test]
    fn dates() {
        assert_eq!(stamp(0), "1970-01-01 00:00 UTC");
        assert_eq!(stamp(1_709_251_199), "2024-02-29 23:59 UTC");
        assert_eq!(thin(&[(1.0, SystemTime::now()); 600]).len(), 47);
    }
}
