//! Reusable building blocks that give every page the same look.
use crate::icons::{self, Icon};
use crate::sim::{fmt_rate, Sim};
use crate::clock::SystemTime;
use crate::theme::{self, fs, pal, Pal};
use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui};

pub fn rt(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(crate::i18n::tr(&s.into())).size(size).color(color)
}

/// Text from outside (names of devices and containers, router answers): shown as it is.
/// `rt` would translate a device that happens to be called "Console".
pub fn raw(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).size(size).color(color)
}

/// Outline of the control that the keyboard would press now.
pub fn focus_ring(ui: &Ui, rect: Rect, radius: f32, resp: &Response) {
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, radius, Stroke::new(2.0, pal(ui).blue), StrokeKind::Outside);
    }
}

pub fn text_width(ui: &Ui, s: &str, size: f32) -> f32 {
    ui.painter().layout_no_wrap(s.into(), FontId::proportional(size), Color32::WHITE).size().x
}

/// The text, cut with `…` when it is wider than `max`.
pub fn fit(ui: &Ui, s: &str, size: f32, max: f32) -> String {
    if text_width(ui, s, size) <= max {
        return s.into();
    }
    let mut cut: Vec<char> = s.chars().collect();
    while cut.len() > 1 {
        cut.pop();
        let short = format!("{}…", cut.iter().collect::<String>().trim_end());
        if text_width(ui, &short, size) <= max {
            return short;
        }
    }
    "…".into()
}

pub fn title(ui: &mut Ui, s: &str) {
    let p = pal(ui);
    ui.label(rt(s, fs::BASE, p.ink).strong());
}

pub fn muted(ui: &mut Ui, s: &str) {
    let p = pal(ui);
    ui.label(rt(s, 12.0, p.ink3));
}

pub fn hline(ui: &mut Ui) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, p.hairline);
}

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.hairline))
        .corner_radius(CornerRadius::same(theme::r::PANEL))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// Label on the left, value on the right.
/// Rows of figures closer together than controls, for a long column of them.
pub fn compact(ui: &mut Ui) {
    let s = ui.spacing_mut();
    s.interact_size.y = 20.0;
    s.item_spacing.y = 4.0;
}

pub fn kv(ui: &mut Ui, label: &str, value: RichText) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        // a column with a smaller row height (`compact`) gets tighter rows
        ui.set_min_height(ui.spacing().interact_size.y.min(24.0));
        ui.label(rt(label, 13.0, p.ink2));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(egui::Label::new(value).truncate());
        });
    });
}

pub fn val(ui: &Ui, s: impl Into<String>) -> RichText {
    rt(s, 13.0, pal(ui).ink)
}

/// Like `val`, for a value that comes from outside.
pub fn raw_val(ui: &Ui, s: impl Into<String>) -> RichText {
    raw(s, 13.0, pal(ui).ink)
}

pub fn link(ui: &mut Ui, s: &str) -> Response {
    let p = pal(ui);
    let r = ui.add(egui::Label::new(rt(s, 13.0, p.blue)).sense(Sense::click()));
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn badge(ui: &mut Ui, s: &str, fg: Color32, bg: Color32) {
    Frame::new().fill(bg).corner_radius(CornerRadius::same(theme::r::XS)).inner_margin(Margin::symmetric(6, 2)).show(ui, |ui| {
        ui.label(rt(s, fs::XS, fg).strong());
    });
}

pub fn dot(ui: &mut Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 3.5, color);
}

// `Danger` and `seg_outline` wait for the pages still to be ported
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Variant {
    Primary,
    Secondary,
    Ghost,
    Danger,
    DangerSolid,
}

/// Fill, text and outline of a button.
fn look(p: &Pal, v: Variant, hovered: bool) -> (Color32, Color32, Color32) {
    let none = Color32::TRANSPARENT;
    match v {
        Variant::Primary => (if hovered { p.blue_hover } else { p.blue }, Color32::WHITE, none),
        Variant::Secondary => (if hovered { p.hover } else { p.surface }, p.ink, p.border),
        Variant::Ghost => (if hovered { p.hover } else { none }, if hovered { p.ink } else { p.ink2 }, none),
        Variant::Danger => (if hovered { p.bad_soft } else { p.surface }, p.bad, p.bad.gamma_multiply(0.32)),
        Variant::DangerSolid => (if hovered { p.bad_hover } else { p.bad }, Color32::WHITE, none),
    }
}

/// A text button, 28 high. A disabled one is what `ui.add_enabled_ui` makes of it: faded and dead.
pub fn button_as(ui: &mut Ui, s: &str, v: Variant) -> Response {
    let text = crate::i18n::tr(s);
    let font = FontId::proportional(fs::SM);
    let w = ui.painter().layout_no_wrap(text.clone(), font.clone(), Color32::WHITE).size().x;
    let (r, resp) = ui.allocate_exact_size(vec2(w + 24.0, theme::CTRL_H), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &text));
    let (bg, fg, line) = look(pal(ui), v, resp.hovered() && ui.is_enabled());
    ui.painter().rect(r, f32::from(theme::r::CTRL), bg, Stroke::new(1.0, line), StrokeKind::Inside);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, font, fg);
    focus_ring(ui, r, f32::from(theme::r::CTRL), &resp);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn button(ui: &mut Ui, s: &str, primary: bool) -> Response {
    button_as(ui, s, if primary { Variant::Primary } else { Variant::Secondary })
}

/// The shadow under the chosen part of a segmented control.
fn thumb(ui: &Ui, r: Rect, fill: Color32) {
    let p = pal(ui);
    let radius = CornerRadius::same(theme::r::SEG);
    let shadow = egui::Shadow { offset: [0, 1], blur: 2, spread: 0, color: Color32::from_black_alpha(p.seg_shadow) };
    ui.painter().add(shadow.as_shape(r, radius));
    ui.painter().rect_filled(r, radius, fill);
}

/// Inset segmented control. Returns true when the selection changed.
pub fn seg(ui: &mut Ui, sel: &mut usize, labels: &[&str], full: bool) -> bool {
    seg_with(ui, sel, labels, full, crate::i18n::tr)
}

/// The same for names from outside (folders, disks), which are not translated.
pub fn seg_raw(ui: &mut Ui, sel: &mut usize, names: &[&str]) -> bool {
    seg_with(ui, sel, names, false, str::to_string)
}

fn seg_with(ui: &mut Ui, sel: &mut usize, labels: &[&str], full: bool, text: fn(&str) -> String) -> bool {
    let p = pal(ui);
    let font = FontId::proportional(fs::SM);
    let widths: Vec<f32> = labels.iter().map(|l| ui.painter().layout_no_wrap(text(l), font.clone(), p.ink).size().x + 20.0).collect();
    let gap = 2.0;
    let n = labels.len() as f32;
    let total = if full { ui.available_width() } else { widths.iter().sum::<f32>() + gap * (n - 1.0) + 4.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(total, theme::CTRL_H), Sense::hover());
    ui.painter().rect(rect, f32::from(theme::r::CTRL), p.track, Stroke::new(1.0, p.ctrl_line), StrokeKind::Inside);
    let inner = rect.shrink(2.0);
    let mut changed = false;
    let mut x = inner.left();
    for (i, l) in labels.iter().enumerate() {
        let w = if full { (inner.width() - gap * (n - 1.0)) / n } else { widths[i] };
        let r = Rect::from_min_size(pos2(x, inner.top()), vec2(w, inner.height()));
        x += w + gap;
        let resp = ui.interact(r, ui.scope_id().with(("seg", i, l)), Sense::click());
        if *sel == i {
            thumb(ui, r, p.seg_on);
        }
        let col = if *sel == i || resp.hovered() { p.ink } else { p.ink2 };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, text(l), font.clone(), col);
        focus_ring(ui, r, f32::from(theme::r::SEG), &resp);
        if resp.clicked() && *sel != i {
            *sel = i;
            changed = true;
        }
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    changed
}

/// The card-inset segmented control (`.u5-seg-outline`): equal parts, the chosen one in blue.
/// Returns true when the selection changed.
#[allow(dead_code)]
pub fn seg_outline(ui: &mut Ui, sel: &mut usize, labels: &[&str]) -> bool {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
    ui.painter().rect(rect, f32::from(theme::r::MD), p.seg_card, Stroke::new(1.0, p.hairline), StrokeKind::Inside);
    let inner = rect.shrink(4.0);
    let n = labels.len().max(1) as f32;
    let w = (inner.width() - 3.0 * (n - 1.0)) / n;
    let mut changed = false;
    for (i, l) in labels.iter().enumerate() {
        let r = Rect::from_min_size(pos2(inner.left() + i as f32 * (w + 3.0), inner.top()), vec2(w, inner.height()));
        let resp = ui.interact(r, ui.scope_id().with(("seg-outline", i, l)), Sense::click());
        if *sel == i {
            ui.painter().rect_filled(r, f32::from(theme::r::SM), p.seg_card_on);
        }
        ui.painter().text(r.center(), Align2::CENTER_CENTER, crate::i18n::tr(l), FontId::proportional(fs::BASE), if *sel == i { p.blue } else { p.ink2 });
        focus_ring(ui, r, f32::from(theme::r::SM), &resp);
        if resp.clicked() && *sel != i {
            *sel = i;
            changed = true;
        }
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    changed
}

/// Text tabs with an underline on the selected one.
pub fn tabs(ui: &mut Ui, sel: &mut usize, labels: &[&str]) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 22.0;
        for (i, l) in labels.iter().enumerate() {
            let on = *sel == i;
            let r = ui.add(egui::Label::new(rt(*l, fs::BASE, if on { p.blue } else { p.ink2 })).sense(Sense::click()));
            if on {
                let y = r.rect.bottom() + 6.0;
                ui.painter().line_segment([pos2(r.rect.left(), y), pos2(r.rect.right(), y)], Stroke::new(2.0, p.blue));
            }
            if r.clicked() {
                *sel = i;
            }
            r.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
    });
}

/// A round 32 px icon button, as in the top bar.
pub fn icon_button(ui: &mut Ui, icon: Icon, active: bool, tip: &str) -> Response {
    let p = pal(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    let text = crate::i18n::tr(tip);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &text));
    if resp.hovered() || active {
        ui.painter().rect_filled(r, 16.0, if active { p.selected } else { p.hover });
    }
    let color = if active { p.blue } else if resp.hovered() { p.ink } else { p.ink2 };
    icons::draw(ui.painter(), icon, r.shrink(8.0), color);
    focus_ring(ui, r.shrink(1.0), 16.0, &resp);
    resp.on_hover_text(text).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A square 28 px button with one icon, in the look of `v`. `tip` names it.
pub fn icon_action(ui: &mut Ui, icon: Icon, v: Variant, tip: &str) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(theme::CTRL_H, theme::CTRL_H), Sense::click());
    let text = crate::i18n::tr(tip);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &text));
    let (bg, fg, line) = look(pal(ui), v, resp.hovered() && ui.is_enabled());
    ui.painter().rect(r, f32::from(theme::r::CTRL), bg, Stroke::new(1.0, line), StrokeKind::Inside);
    icons::draw(ui.painter(), icon, r.shrink(7.0), fg);
    focus_ring(ui, r, f32::from(theme::r::CTRL), &resp);
    resp.on_hover_text(text).on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn progress(ui: &mut Ui, frac: f32, color: Color32, height: f32) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().rect_filled(r, height / 2.0, p.track);
    let mut f = r;
    f.set_width((r.width() * frac.clamp(0.0, 1.0)).max(height));
    ui.painter().rect_filled(f, height / 2.0, color);
}

/// Segmented health strip, e.g. 24 hour line health.
pub fn strip(ui: &mut Ui, n: usize, bad_at: &[usize], color: Color32, warn: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    let gap = 3.0;
    let w = (r.width() - gap * (n as f32 - 1.0)) / n as f32;
    for i in 0..n {
        let x = r.left() + i as f32 * (w + gap);
        let c = if bad_at.contains(&i) { warn } else { color };
        ui.painter().rect_filled(Rect::from_min_size(pos2(x, r.top()), vec2(w, 6.0)), 1.5, c);
    }
}

/// `14:03:21` from the seconds since midnight.
pub fn hms(secs: u32) -> String {
    format!("{:02}:{:02}:{:02}", secs / 3600 % 24, secs / 60 % 60, secs % 60)
}

/// The time of day of a sample here, `None` if the system cannot say.
pub fn wall_clock(t: SystemTime) -> Option<String> {
    crate::clock::time_of_day(t).map(|(h, m, s)| hms(h * 3600 + m * 60 + s))
}

/// How long ago a sample was taken.
pub fn ago(secs: u64) -> String {
    let n = |v: u64| v.to_string();
    match secs {
        0..60 => crate::i18n::trf("{} s ago", &[&n(secs)]),
        60..3600 => crate::i18n::trf("{} min ago", &[&n(secs / 60)]),
        _ => crate::i18n::trf("{} h {} min ago", &[&n(secs / 3600), &n(secs / 60 % 60)]),
    }
}

/// A speed for a tooltip; what was not measured is a dash, never a zero.
pub fn rate_text(mbps: Option<f32>) -> String {
    mbps.map_or_else(|| "—".into(), fmt_rate)
}

/// The quiet grid of a mirrored speed chart: a line in the middle, dashed ones at half height.
pub fn chart_grid(painter: &egui::Painter, ui: &Ui, rect: Rect) {
    let line = Stroke::new(1.0, pal(ui).hairline);
    painter.line_segment([pos2(rect.left(), rect.center().y), pos2(rect.right(), rect.center().y)], line);
    for f in [0.25, 0.75] {
        let y = rect.top() + rect.height() * f;
        painter.extend(egui::Shape::dashed_line(&[pos2(rect.left(), y), pos2(rect.right(), y)], line, 3.0, 4.0));
    }
}

/// The thin line at the hovered bar of a speed chart.
pub fn chart_marker(painter: &egui::Painter, ui: &Ui, x: f32, rect: Rect) {
    painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0, pal(ui).ink3));
}

/// A tooltip at the pointer for the hovered sample of a chart.
pub fn chart_tooltip(ui: &Ui, add: impl FnOnce(&mut Ui)) {
    egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), ui.scope_id().with("chart-tip"), egui::PopupAnchor::Pointer).gap(12.0).show(|ui| {
        // a value stays on one line with its name, also in the longer languages
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        add(ui);
    });
}

/// What a speed chart says about a sample: when it was and both directions.
pub fn chart_tip(ui: &Ui, time: Option<String>, secs_ago: u64, up: Option<f32>, down: Option<f32>) {
    let p = pal(ui);
    chart_tooltip(ui, |ui| {
        if let Some(t) = time {
            ui.label(raw(t, 12.5, p.ink));
        }
        ui.label(rt(ago(secs_ago), 11.5, p.ink3));
        ui.label(rt(crate::i18n::trf("Upload {}", &[&rate_text(up)]), 12.5, p.up).strong());
        ui.label(rt(crate::i18n::trf("Download {}", &[&rate_text(down)]), 12.5, p.down).strong());
    });
}

/// Mirrored two-way throughput chart: one 2 px bar per sample, 1 px gap, newest on the right.
/// Upload goes up in blue, download goes down in green. Returns the plot rect.
pub fn mirror_chart(ui: &mut Ui, sim: &Sim, series: impl Fn(&Sim, f64) -> (f32, f32), height: f32, axis: bool) {
    let p = pal(ui);
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, height), Sense::hover());
    let n = ((w / 3.0).floor() as usize).max(2);
    let mid = rect.center().y;
    let half = height / 2.0 - 3.0;
    let now = sim.time.floor();
    let mut samples: Vec<(f32, f32)> = (0..n).map(|i| series(sim, now - (n - 1 - i) as f64)).collect();
    let peak_u = samples.iter().map(|s| s.0).fold(1.0, f32::max);
    let peak_d = samples.iter().map(|s| s.1).fold(1.0, f32::max);
    let scale = peak_u.max(peak_d * 0.6).max(peak_d * 0.5);
    let _ = scale;
    let mut sorted: Vec<f32> = samples.iter().map(|s| s.0.max(s.1)).collect();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p95 = sorted[(sorted.len() as f32 * 0.96) as usize % sorted.len()];
    let shared = (p95.min(peak_u.max(peak_d)) * 1.1).max(5.0);
    let (max_u, max_d) = (shared, shared);
    let painter = ui.painter_at(rect.expand2(vec2(0.0, 2.0)));
    chart_grid(&painter, ui, rect);
    for (i, s) in samples.iter_mut().enumerate() {
        let x = rect.right() - (n - i) as f32 * 3.0 + 1.0;
        let hu = (s.0 / max_u * half).clamp(1.0, half);
        let hd = (s.1 / max_d * half).clamp(1.0, half);
        painter.rect_filled(Rect::from_min_max(pos2(x, mid - hu - 0.5), pos2(x + 2.0, mid - 0.5)), 0.0, p.up);
        painter.rect_filled(Rect::from_min_max(pos2(x, mid + 0.5), pos2(x + 2.0, mid + hd + 0.5)), 0.0, p.down);
    }
    if axis {
        let y = rect.bottom() + 4.0;
        for k in 0..4 {
            let f = k as f32 / 3.0;
            let secs = -((n as f64 * 3.0) / 3.0) * (1.0 - f as f64);
            let txt = if k == 3 { crate::i18n::tr("Now") } else { sim.clock(secs) };
            let (pos, al) = match k { 0 => (rect.left(), Align2::LEFT_TOP), 3 => (rect.right(), Align2::RIGHT_TOP), _ => (rect.left() + rect.width() * f, Align2::CENTER_TOP) };
            ui.painter().text(pos2(pos, y), al, txt, FontId::proportional(11.5), p.ink3);
        }
        ui.add_space(20.0);
    }
    if let Some(pt) = resp.hover_pos() {
        let idx = ((pt.x - (rect.right() - n as f32 * 3.0)) / 3.0).floor();
        if idx >= 0.0 && (idx as usize) < n {
            let idx = idx as usize;
            chart_marker(&painter, ui, rect.right() - (n - idx) as f32 * 3.0 + 2.0, rect);
            let back = n - 1 - idx;
            // the same clock as the labels under the chart, down to the second
            let now = sim.start_clock as f64 + (sim.time - crate::sim::T0) - back as f64;
            chart_tip(ui, Some(hms(now.max(0.0) as u32)), back as u64, Some(samples[idx].0), Some(samples[idx].1));
        }
    }
}

/// Plain line chart for a single series (thermals, CPU).
pub fn line_chart(ui: &mut Ui, values: &[f32], lo: f32, hi: f32, height: f32, color: Color32) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect);
    for k in 0..=3 {
        let y = rect.top() + rect.height() * k as f32 / 3.0;
        painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0, p.hairline));
    }
    if values.len() < 2 {
        return;
    }
    let pts: Vec<egui::Pos2> = values.iter().enumerate().map(|(i, v)| {
        let x = rect.left() + rect.width() * i as f32 / (values.len() - 1) as f32;
        let y = rect.bottom() - rect.height() * ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
        pos2(x, y)
    }).collect();
    painter.add(egui::Shape::line(pts, Stroke::new(1.8, color)));
}

pub fn arrow_text(ui: &mut Ui, up: f32, down: f32, size: f32) {
    let p = pal(ui);
    ui.spacing_mut().item_spacing.x = 4.0;
    rl(ui, format!("↑ {}", fmt_rate(up)), size, p.up);
    rl(ui, format!("↓ {}", fmt_rate(down)), size, p.down);
}

pub fn th(ui: &mut Ui, s: &str) {
    let p = pal(ui);
    ui.label(rt(s, fs::XS, p.ink3));
}

/// Label that understands ↑ and ↓: the arrows are drawn as bold round-ended shapes
/// (the bundled fonts have no arrow glyphs). Works in any layout direction.
pub fn rl(ui: &mut Ui, s: impl Into<String>, size: f32, color: Color32) -> Response {
    let p = pal(ui);
    let s: String = s.into();
    enum Tok { T(std::sync::Arc<egui::Galley>), A(bool) }
    let font = FontId::proportional(size);
    let mut toks: Vec<Tok> = Vec::new();
    let mut run = String::new();
    let flush = |run: &mut String, toks: &mut Vec<Tok>, ui: &Ui| {
        if !run.is_empty() {
            toks.push(Tok::T(ui.painter().layout_no_wrap(std::mem::take(run), font.clone(), color)));
        }
    };
    for ch in s.chars() {
        if ch == '↑' || ch == '↓' {
            flush(&mut run, &mut toks, ui);
            toks.push(Tok::A(ch == '↑'));
        } else {
            run.push(ch);
        }
    }
    flush(&mut run, &mut toks, ui);
    let aw = size * 0.55;
    let w: f32 = toks.iter().map(|t| match t { Tok::T(g) => g.size().x, Tok::A(_) => aw }).sum();
    let h = size * 1.45;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let mut x = rect.left();
    let cy = rect.center().y;
    for t in toks {
        match t {
            Tok::T(g) => {
                let y = cy - g.size().y / 2.0;
                let wd = g.size().x;
                ui.painter().galley(pos2(x, y), g, color);
                x += wd;
            }
            Tok::A(up) => {
                let col = if up { p.up } else { p.down };
                let cx = x + aw / 2.0;
                let (a, b) = (size * 0.34, size * 0.3);
                let st = Stroke::new((size * 0.14).max(1.6), col);
                let (top, bot) = (cy - a, cy + a);
                ui.painter().line_segment([pos2(cx, top), pos2(cx, bot)], st);
                if up {
                    ui.painter().line_segment([pos2(cx, top), pos2(cx - b * 0.8, top + b)], st);
                    ui.painter().line_segment([pos2(cx, top), pos2(cx + b * 0.8, top + b)], st);
                } else {
                    ui.painter().line_segment([pos2(cx, bot), pos2(cx - b * 0.8, bot - b)], st);
                    ui.painter().line_segment([pos2(cx, bot), pos2(cx + b * 0.8, bot - b)], st);
                }
                ui.painter().circle_filled(pos2(cx, if up { top } else { bot }), st.width / 2.0, col);
                x += aw;
            }
        }
    }
    resp
}
