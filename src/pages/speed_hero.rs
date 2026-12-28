//! The stage of a speed test: the round GO button, the gauge and the live numbers while it runs,

use super::{glide, num};
use crate::clock::SystemTime;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::speedtest::Part;
use crate::theme::{pal, Pal};
use crate::widgets::*;
use egui::{pos2, vec2, Align, Align2, Color32, FontId, Layout, Pos2, Rect, Response, Sense, Shape, Stroke, Ui};

pub const WAN_STOPS: [f32; 9] = [0.0, 5.0, 10.0, 50.0, 100.0, 250.0, 500.0, 750.0, 1000.0];
pub const LAN_STOPS: [f32; 9] = [0.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 1500.0, 2000.0, 2500.0];

pub type Trace = [Vec<(f32, SystemTime)>; 2];

#[derive(Clone, Copy, PartialEq)]
pub enum Run {
    Idle,
    /// The part, and its speed right now.
    Running(Part, Option<f32>),
    Done,
}

#[derive(PartialEq)]
pub enum Press {
    Start,
    Stop,
}

pub struct Shown<'a> {
    pub stops: &'a [f32; 9],
    pub run: Run,
    pub down: Option<f32>,
    pub up: Option<f32>,
    pub latency: Option<f32>,
    pub jitter: Option<f32>,
    /// Download and upload samples, oldest first.
    pub trace: &'a Trace,
    /// Already translated.
    pub error: Option<String>,
    /// Said quietly in the same place: something is not set up, nothing failed.
    pub missing: Option<String>,
    pub ready: bool,
    pub stoppable: bool,
    /// Named under a finished test that has no curve.
    pub target: &'a str,
}

/// How far round the dial a speed sits: the stops are evenly spaced, whatever their values.
pub fn share(v: f32, stops: &[f32; 9]) -> f32 {
    if v <= 0.0 {
        return 0.0;
    }
    stops.windows(2).enumerate().find(|(_, w)| v <= w[1]).map_or(1.0, |(i, w)| (i as f32 + (v - w[0]) / (w[1] - w[0])) / 8.0)
}

/// An arrow up or down around `c`; the fonts have no arrow glyphs.
fn arrow(painter: &egui::Painter, c: Pos2, up: bool, color: Color32) {
    let (s, d) = (Stroke::new(1.6, color), if up { -1.0 } else { 1.0 });
    painter.line_segment([pos2(c.x, c.y - 4.5 * d), pos2(c.x, c.y + 4.5 * d)], s);
    painter.line_segment([pos2(c.x - 3.5, c.y + d), pos2(c.x, c.y + 4.5 * d)], s);
    painter.line_segment([pos2(c.x + 3.5, c.y + d), pos2(c.x, c.y + 4.5 * d)], s);
}

/// Upload and download in large figures with latency under them; before a test an error, or nothing.
fn readout(ui: &mut Ui, s: &Shown) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 82.0), Sense::hover());
    let painter = ui.painter().clone();
    let c = r.center().x;
    let text = |at: Pos2, t: String, size: f32, color: Color32| painter.text(at, Align2::CENTER_CENTER, t, FontId::proportional(size), color);
    if s.run != Run::Idle {
        for (x, up, label, value) in [(c - 90.0, true, "Upload", s.up), (c + 90.0, false, "Download", s.down)] {
            let label = format!("{} Mbps", tr(label));
            let shown = text(pos2(x + 7.0, r.top() + 10.0), label, 11.0, p.ink3);
            arrow(&painter, pos2(shown.left() - 8.0, shown.center().y), up, if up { p.up } else { p.down });
            text(pos2(x, r.top() + 38.0), num(value), 30.0, if value.is_some() { p.ink } else { p.ink3 });
        }
    }
    let ms = |label: &str, v: Option<f32>| v.map(|v| format!("{} {v:.1} ms", tr(label)));
    let mut line: Vec<String> = [ms("Latency", s.latency), ms("Jitter", s.jitter)].into_iter().flatten().collect();
    if let Run::Running(part, _) = s.run {
        line.push(tr(match part {
            Part::Latency => "Testing latency",
            Part::Download => "Testing download",
            Part::Upload => "Testing upload",
        }));
    }
    let y = if s.run == Run::Idle { r.center().y } else { r.top() + 68.0 };
    match s.error.as_ref().map(|e| (e, p.bad)).or(s.missing.as_ref().map(|m| (m, p.ink2))) {
        Some((e, color)) => {
            let galley = painter.layout(e.clone(), FontId::proportional(13.0), color, r.width());
            painter.galley(pos2(c - galley.size().x / 2.0, y - galley.size().y / 2.0), galley, color);
        }
        None => {
            text(pos2(c, y), line.join("    "), 11.5, p.ink3);
        }
    }
}

/// The round button: `GO` with a word under it.
fn go(ui: &mut Ui, size: f32, word: &str, ready: bool) -> bool {
    let p = pal(ui);
    let sense = if ready { Sense::click() } else { Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(vec2(size + 22.0, size + 22.0), sense);
    let word = tr(word);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ready, &word));
    let (c, radius) = (r.center(), size / 2.0);
    let small = size < 120.0;
    let hot = ready && (resp.hovered() || resp.has_focus());
    let halo = if small { 4.0 } else { 7.0 } + if hot { 4.0 } else { 0.0 };
    let accent = if ready { p.blue } else { p.border_strong };
    ui.painter().circle_stroke(c, radius + halo / 2.0, Stroke::new(halo, accent.gamma_multiply(if hot { 0.14 } else { 0.08 })));
    ui.painter().circle(c, radius, p.surface, Stroke::new(if hot { 2.0 } else { 1.5 }, accent.gamma_multiply(if hot { 0.9 } else { 0.65 })));
    let (big, under) = if small { (22.0, 11.0) } else { (44.0, 12.5) };
    ui.painter().text(pos2(c.x, c.y - under * 0.8), Align2::CENTER_CENTER, "GO", FontId::proportional(big), if ready { p.ink } else { p.ink3 });
    ui.painter().text(pos2(c.x, c.y + big * 0.55), Align2::CENTER_CENTER, word, FontId::proportional(under), p.ink3);
    ready && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// The dial with its scale and needle. While the latency is measured a piece of the arc travels.
fn gauge(ui: &mut Ui, stops: &[f32; 9], part: Part, value: Option<f32>) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(340.0, 226.0), Sense::hover());
    let c = pos2(r.center().x, r.top() + 128.0);
    let color = if part == Part::Upload { p.up } else { p.down };
    let at = |share: f32| (-210.0 + 240.0 * share).to_radians();
    let point = |a: f32, radius: f32| pos2(c.x + radius * a.cos(), c.y + radius * a.sin());
    let arc = |from: f32, to: f32, radius: f32| -> Vec<Pos2> { (0..=64).map(|i| point(at(from + (to - from) * i as f32 / 64.0), radius)).collect() };
    let painter = ui.painter().clone();
    painter.add(Shape::line(arc(0.0, 1.0, 112.0), Stroke::new(13.0, p.track)));
    let value = glide(ui, value);
    let now = value.map_or(0.0, |v| share(v, stops));
    if part == Part::Latency {
        ui.ctx().request_repaint();
        let from = ((ui.input(|i| i.time) as f32 * 2.4).sin() * 0.5 + 0.5) * 0.76;
        painter.add(Shape::line(arc(from, from + 0.24, 112.0), Stroke::new(13.0, color.gamma_multiply(0.6))));
    } else if now > 0.004 {
        painter.add(Shape::line(arc(0.0, now, 97.0), Stroke::new(17.0, color.gamma_multiply(0.07))));
        painter.add(Shape::line(arc(0.0, now, 112.0), Stroke::new(13.0, color.gamma_multiply(0.75))));
    }
    for (i, stop) in stops.iter().enumerate() {
        let f = i as f32 / 8.0;
        let passed = now > 0.0 && f <= now + 0.015;
        painter.text(point(at(f), 86.0), Align2::CENTER_CENTER, format!("{stop:.0}"), FontId::proportional(11.0), if passed { p.ink } else { p.ink3 });
    }
    let a = at(now);
    let side = vec2(-a.sin(), a.cos());
    let (tail, tip) = (point(a, 8.0), point(a, 58.0));
    painter.add(Shape::convex_polygon(vec![tail + side * 5.0, tip + side * 2.4, tip - side * 2.4, tail - side * 5.0], p.ink.gamma_multiply(0.45), Stroke::NONE));
    painter.text(pos2(c.x, r.top() + 196.0), Align2::CENTER_CENTER, num(value), FontId::proportional(31.0), p.ink);
    let unit = painter.text(pos2(c.x, r.top() + 221.0), Align2::CENTER_CENTER, "Mbps", FontId::proportional(12.0), p.ink3);
    if part != Part::Latency {
        arrow(&painter, pos2(unit.left() - 8.0, unit.center().y), part == Part::Upload, color);
    }
}

/// Upload and download over the test, each on its own scale, oldest on the left.
fn curve(ui: &mut Ui, trace: &Trace) {
    let p = pal(ui);
    let width = ui.available_width().min(480.0);
    let (r, resp) = ui.allocate_exact_size(vec2(width, 74.0), Sense::hover());
    let painter = ui.painter().clone();
    painter.hline(r.x_range(), r.bottom(), Stroke::new(1.0, p.hairline));
    let x = |i: usize, n: usize| r.left() + r.width() * i as f32 / (n.max(2) - 1) as f32;
    for (samples, color) in [(&trace[0], p.down), (&trace[1], p.up)] {
        if samples.len() < 2 {
            continue;
        }
        let max = samples.iter().fold(0.0f32, |a, s| a.max(s.0)).max(f32::MIN_POSITIVE);
        let points: Vec<Pos2> = samples.iter().enumerate()
            .map(|(i, s)| pos2(x(i, samples.len()), r.bottom() - s.0 / max / 1.06 * (r.height() - 4.0))).collect();
        let mut area = egui::Mesh::default();
        for (i, at) in points.iter().enumerate() {
            area.colored_vertex(*at, color.gamma_multiply(0.09));
            area.colored_vertex(pos2(at.x, r.bottom()), Color32::TRANSPARENT);
            if i > 0 {
                let n = 2 * i as u32;
                area.add_triangle(n - 2, n - 1, n);
                area.add_triangle(n - 1, n + 1, n);
            }
        }
        painter.add(Shape::mesh(area));
        painter.add(Shape::line(points, Stroke::new(1.75, color.gamma_multiply(0.8))));
    }
    let (legend, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
    for (dx, up, label, color) in [(-44.0, true, "Upload", p.up), (52.0, false, "Download", p.down)] {
        let t = painter.text(pos2(legend.center().x + dx, legend.center().y), Align2::CENTER_CENTER, tr(label), FontId::proportional(11.5), p.ink2);
        arrow(&painter, pos2(t.left() - 8.0, t.center().y), up, color);
    }
    let Some(at) = resp.hover_pos() else { return };
    let f = ((at.x - r.left()) / r.width()).clamp(0.0, 1.0);
    // the two directions were measured one after the other: each point has its own time
    let [down, up] = [0, 1].map(|i| trace[i].get((f * trace[i].len().saturating_sub(1) as f32).round() as usize));
    if up.is_none() && down.is_none() {
        return;
    }
    chart_marker(&painter, ui, at.x, r);
    chart_tooltip(ui, |ui| {
        for (sample, text, color) in [(up, "Upload {}", p.up), (down, "Download {}", p.down)] {
            ui.label(rt(trf(text, &[&rate_text(sample.map(|s| s.0))]), 12.5, color).strong());
            if let Some((_, when)) = sample {
                let secs = SystemTime::now().duration_since(*when).unwrap_or_default().as_secs();
                let time = wall_clock(*when).map_or_else(|| ago(secs), |t| format!("{t} · {}", ago(secs)));
                ui.label(raw(time, 11.5, p.ink3));
            }
        }
    });
}

/// The fixed-height stage, so that nothing below moves when a test starts or ends.
pub fn show(ui: &mut Ui, s: &Shown) -> Option<Press> {
    let mut press = None;
    ui.add_space(4.0);
    readout(ui, s);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 270.0), Layout::top_down(Align::Center), |ui| {
        ui.set_min_height(270.0);
        match s.run {
            Run::Idle => {
                ui.add_space(30.0);
                if go(ui, 184.0, "Start test", s.ready) {
                    press = Some(Press::Start);
                }
            }
            Run::Done => {
                ui.add_space(12.0);
                if go(ui, 92.0, "Run again", s.ready) {
                    press = Some(Press::Start);
                }
                ui.add_space(14.0);
                if s.trace.iter().any(|t| t.len() > 1) {
                    curve(ui, s.trace);
                } else {
                    muted(ui, s.target);
                }
            }
            Run::Running(part, live) => {
                gauge(ui, s.stops, part, live);
                if s.stoppable && button(ui, "Stop", false).clicked() {
                    press = Some(Press::Stop);
                }
            }
        }
    });
    press
}

fn chevrons(painter: &egui::Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.3, color);
    for d in [-1.0f32, 1.0] {
        let tip = pos2(c.x, c.y + d * 5.5);
        painter.line_segment([pos2(c.x - 3.0, c.y + d * 2.5), tip], s);
        painter.line_segment([tip, pos2(c.x + 3.0, c.y + d * 2.5)], s);
    }
}

/// One end of the route: a round icon with two lines beside it, mirrored on the left.
fn end(ui: &Ui, p: &Pal, circle: Pos2, left: bool, (icon, title, sub): (Icon, &str, &str), max: f32) -> Rect {
    let painter = ui.painter();
    painter.circle(circle, 20.0, p.surface, Stroke::new(1.0, p.hairline));
    icons::draw(painter, icon, Rect::from_center_size(circle, vec2(17.0, 17.0)), p.ink2);
    let (x, anchor) = if left { (circle.x - 32.0, Align2::RIGHT_CENTER) } else { (circle.x + 32.0, Align2::LEFT_CENTER) };
    let title = painter.text(pos2(x, circle.y - 10.0), anchor, fit(ui, title, 14.0, max), FontId::proportional(14.0), p.ink);
    painter.text(pos2(x, circle.y + 10.0), anchor, fit(ui, sub, 12.0, max), FontId::proportional(12.0), p.ink3);
    title
}

/// The line under the stage: from what to what. With `pick` the right end can be pressed.
/// Texts are shown as they are, so translate them before.
pub fn route(ui: &mut Ui, source: (Icon, &str, &str), target: (Icon, &str, &str), pick: bool) -> Option<Response> {
    let p = pal(ui);
    let width = ui.available_width().min(540.0);
    let (r, _) = ui.allocate_exact_size(vec2(width, 52.0), Sense::hover());
    let c = r.center();
    let max = (width / 2.0 - 84.0).max(40.0);
    ui.painter().line_segment([pos2(c.x, c.y - 14.0), pos2(c.x, c.y + 14.0)], Stroke::new(1.0, p.border));
    end(ui, &p, pos2(c.x - 41.0, c.y), true, source, max);
    let half = Rect::from_min_max(pos2(c.x + 12.0, r.top()), r.right_bottom());
    let resp = pick.then(|| {
        let resp = ui.interact(half, ui.scope_id().with("speed-target"), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, target.1));
        focus_ring(ui, half, 8.0, &resp);
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    });
    let title = end(ui, &p, pos2(c.x + 41.0, c.y), false, target, max);
    if let Some(resp) = &resp {
        chevrons(ui.painter(), pos2(title.right() + 10.0, title.center().y), if resp.hovered() { p.blue } else { p.ink3 });
    }
    resp
}
