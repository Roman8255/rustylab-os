//! The blocks of the overview, fed with plain values so that the sample home and a connected
//! router look the same. A value nobody measured shows "—".

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon, Kind};
use crate::openwrt::Missing;
use crate::sim::fmt_rate;
use crate::theme::pal;
use crate::widgets::*;
use egui::{pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, Sense, Stroke, Ui};

pub(super) const NONE: &str = "—";

const GOOD: i32 = -65;
const FAIR: i32 = -72;

pub(super) fn signal_color(ui: &Ui, dbm: i32) -> Color32 {
    let p = pal(ui);
    if dbm >= GOOD { p.ok } else if dbm >= FAIR { p.warn } else { p.bad }
}

fn text(ui: &Ui, at: egui::Pos2, align: Align2, s: impl ToString, size: f32, color: Color32) {
    ui.painter().text(at, align, s, FontId::proportional(size), color);
}

/// A title with a link at the right end of its line. True: the link was followed.
pub(super) fn head(ui: &mut Ui, name: &str, action: Option<&str>) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        title(ui, name);
        if let Some(a) = action {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| clicked = link(ui, a).clicked());
        }
    });
    clicked
}

/// One device in the strip over the lists.
pub(super) struct Tile {
    pub name: String,
    pub kind: Kind,
    pub under: String,
}

/// The strip of device pictures. The index of the one clicked.
pub(super) fn tiles(ui: &mut Ui, all: &[Tile]) -> Option<usize> {
    let p = pal(ui);
    let dark = ui.visuals().dark_mode;
    let n = ((ui.available_width() / 96.0) as usize).clamp(3, 8);
    let cw = ui.available_width() / n as f32;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 82.0), Sense::hover());
    let mut chosen = None;
    for (k, t) in all.iter().take(n).enumerate() {
        let cx = row.left() + cw * (k as f32 + 0.5);
        let tile = Rect::from_center_size(pos2(cx, row.top() + 21.0), vec2(40.0, 40.0));
        icons::device_glyph(ui.painter(), tile, t.kind, dark);
        text(ui, pos2(cx, row.top() + 53.0), Align2::CENTER_CENTER, fit(ui, &t.name, 12.0, cw - 8.0), 12.0, p.ink);
        text(ui, pos2(cx, row.top() + 71.0), Align2::CENTER_CENTER, fit(ui, &t.under, 11.0, cw - 8.0), 11.0, p.ink3);
        let area = Rect::from_min_max(pos2(cx - cw / 2.0, row.top()), pos2(cx + cw / 2.0, row.bottom()));
        let hit = ui.interact(area, ui.scope_id().with(("tile", k)), Sense::click());
        if hit.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            chosen = Some(k);
        }
    }
    chosen
}

/// The bands to choose from and the signal of the devices on the chosen one.
pub(super) struct Wifi {
    /// (name, dBm) of the devices whose signal is known.
    pub signals: Vec<(String, i32)>,
    /// Devices on the chosen band and on any.
    pub on_band: usize,
    pub wireless: usize,
    pub band: String,
    /// Why the list of connected devices of an access point on the chosen band is missing.
    pub missing: Option<Missing>,
}

/// Counts, the bar and the line under it. True: open the radios.
pub(super) fn experience(ui: &mut Ui, wifi: &Wifi, sel: &mut usize, bands: &[&str]) -> bool {
    let p = pal(ui);
    let mut radios = false;
    ui.horizontal(|ui| {
        title(ui, "Wireless experience");
        ui.add_space(8.0);
        if bands.len() > 1 {
            seg(ui, sel, bands, false);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| radios = link(ui, "View radios").clicked());
    });
    ui.add_space(8.0);
    let count = |from: i32, to: i32| wifi.signals.iter().filter(|s| (from..to).contains(&s.1)).count();
    let parts = [("Good {}", count(GOOD, 100), p.ok), ("Fair {}", count(FAIR, GOOD), p.warn), ("Poor {}", count(-300, FAIR), p.bad)];
    let total = wifi.signals.len();
    if total > 0 {
        ui.columns(3, |cols| {
            for (i, (ui, (label, n, color))) in cols.iter_mut().zip(parts).enumerate() {
                let side = [Align::Min, Align::Center, Align::Max][i];
                ui.with_layout(Layout::top_down(side), |ui| ui.label(rt(trf(label, &[&n.to_string()]), 12.0, color)));
            }
        });
    }
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 10.0), Sense::hover());
    if total == 0 {
        ui.painter().rect_filled(bar, 4.0, p.subtle);
    } else {
        let shown: Vec<_> = parts.iter().filter(|s| s.1 > 0).collect();
        let room = bar.width() - 3.0 * (shown.len() - 1) as f32;
        let mut x = bar.left();
        for (_, n, color) in shown {
            let w = room * *n as f32 / total as f32;
            ui.painter().rect_filled(Rect::from_min_size(pos2(x, bar.top()), vec2(w, bar.height())), 4.0, *color);
            x += w + 3.0;
        }
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        muted(ui, &trf("{}: {} sampled / {} wireless", &[&wifi.band, &total.to_string(), &wifi.wireless.to_string()]));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let weak = count(-300, GOOD);
            if total == 0 {
                muted(ui, "No signal samples");
            } else if weak > 0 {
                ui.label(rt(trf("{} with a weak signal", &[&weak.to_string()]), 11.5, p.warn));
            } else {
                ui.label(rt("Good coverage on this band", 11.5, p.ok));
            }
        });
    });
    radios
}

pub(super) struct Zones {
    /// Three numbers with their names; `true` paints the number blue.
    pub metrics: Vec<(&'static str, String, bool)>,
    /// What answers names, already as it is to be shown.
    pub line: String,
}

/// True: open the policy page.
pub(super) fn zones(ui: &mut Ui, z: &Zones, action: bool) -> bool {
    let p = pal(ui);
    let open = head(ui, "Zones & transparent DNS", action.then_some("Policy center"));
    ui.add_space(8.0);
    ui.columns(z.metrics.len().max(1), |cols| {
        for (ui, (label, value, blue)) in cols.iter_mut().zip(&z.metrics) {
            ui.label(raw(fit(ui, &tr(label), 11.0, ui.available_width()), 11.0, p.ink3));
            ui.label(raw(value.as_str(), 16.0, if *blue { p.blue } else { p.ink }).strong());
        }
    });
    ui.add_space(2.0);
    ui.label(raw(fit(ui, &z.line, 11.0, ui.available_width()), 11.0, p.ink3));
    open
}

/// The two halves side by side, or one under the other when there is no room.
pub(super) fn halves(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    let w = ui.available_width();
    if w < 620.0 {
        left(ui);
        ui.add_space(16.0);
        right(ui);
        return;
    }
    let half = (w - 24.0) / 2.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 24.0;
        for (add, i) in [(Box::new(left) as Box<dyn FnOnce(&mut Ui) + '_>, 0), (Box::new(right), 1)] {
            ui.push_id(i, |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.set_width(half);
                    add(ui);
                })
            });
        }
    });
}

/// An access point, or the link of one to another.
pub(super) struct Ap {
    pub name: String,
    pub under: String,
    /// The word at the right and whether it is good news.
    pub state: Option<(String, bool)>,
    pub count: String,
    /// The link between two points, drawn as a router with antennas.
    pub mesh: bool,
}

/// Up to three in a row. The index of the one clicked.
pub(super) fn aps(ui: &mut Ui, all: &[Ap]) -> Option<usize> {
    let p = pal(ui);
    let per = ((ui.available_width() / 240.0) as usize).clamp(1, 3);
    let mut chosen = None;
    for (line, chunk) in all.chunks(per).enumerate() {
        let cw = (ui.available_width() - 24.0 * (per - 1) as f32) / per as f32;
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        for (i, a) in chunk.iter().enumerate() {
            let left = row.left() + (cw + 24.0) * i as f32;
            let area = Rect::from_min_size(pos2(left, row.top()), vec2(cw, 40.0));
            let art = Rect::from_min_size(pos2(left, row.top() + 4.0), vec2(32.0, 32.0));
            if a.mesh {
                let white = Color32::from_rgb(0xe8, 0xeb, 0xf0);
                for dx in [6.0, 12.5, 19.5, 26.0] {
                    ui.painter().line_segment([pos2(art.left() + dx, art.top() + 4.0), pos2(art.left() + dx, art.top() + 22.0)], Stroke::new(2.0, white));
                }
                ui.painter().rect_filled(Rect::from_min_max(pos2(art.left() + 2.0, art.top() + 19.0), pos2(art.right() - 2.0, art.bottom() - 4.0)), 2.5, white);
                ui.painter().circle_filled(pos2(art.center().x, art.bottom() - 8.0), 1.2, p.blue);
            } else {
                icons::device_art(ui.painter(), art, Kind::Ap);
            }
            let state = a.state.as_ref().map_or_else(|| NONE.to_string(), |s| s.0.clone());
            let right = text_width(ui, &state, 12.0).max(text_width(ui, &a.count, 11.0));
            let room = (cw - 44.0 - right - 8.0).max(30.0);
            text(ui, pos2(left + 42.0, row.top() + 12.0), Align2::LEFT_CENTER, fit(ui, &a.name, 12.5, room), 12.5, p.ink);
            text(ui, pos2(left + 42.0, row.top() + 29.0), Align2::LEFT_CENTER, fit(ui, &a.under, 11.0, room), 11.0, p.ink3);
            let color = match &a.state { Some((_, true)) => p.ok, _ => p.ink3 };
            text(ui, pos2(area.right(), row.top() + 12.0), Align2::RIGHT_CENTER, state, 12.0, color);
            text(ui, pos2(area.right(), row.top() + 29.0), Align2::RIGHT_CENTER, &a.count, 11.0, p.ink3);
            let hit = ui.interact(area, ui.scope_id().with(("ap", line, i)), Sense::click());
            if hit.clicked() {
                chosen = Some(line * per + i);
            }
        }
        ui.add_space(4.0);
    }
    chosen
}

/// The title of the coverage scale and what it says. True: open the floor plan.
pub(super) fn coverage(ui: &mut Ui, wifi: &Wifi, floor_plan: bool) -> bool {
    let p = pal(ui);
    let mut open = false;
    ui.horizontal(|ui| {
        title(ui, "Wireless coverage density");
        ui.add_space(4.0);
        let weak = wifi.signals.iter().filter(|s| s.1 < GOOD).count();
        let (says, color) = if wifi.signals.is_empty() {
            (trf("{}: no samples", &[&wifi.band]), p.ink3)
        } else if weak > 0 {
            (trf("{}: {} weak", &[&wifi.band, &weak.to_string()]), p.warn)
        } else {
            (trf("{} good coverage", &[&wifi.band]), p.ok)
        };
        ui.label(raw(says, 12.0, color));
        if floor_plan {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| open = link(ui, "Floor plan").clicked());
        }
    });
    ui.add_space(6.0);
    ruler(ui, &wifi.signals);
    if wifi.signals.is_empty() {
        muted(ui, &no_signals(wifi));
    }
    open
}

/// Why there is not a single dot on the scale.
fn no_signals(wifi: &Wifi) -> String {
    if wifi.on_band > 0 {
        tr("This router's Wi-Fi does not report signal strength.")
    } else if let Some(m) = wifi.missing {
        tr(super::router_hw::why(m, super::router_hw::NEEDS_IWINFO))
    } else {
        trf("No device is connected to {} right now.", &[&wifi.band])
    }
}

/// Signal strengths on one scale from -90 to -30 dBm; dots close to each other are staggered.
pub(super) fn ruler(ui: &mut Ui, signals: &[(String, i32)]) {
    let p = pal(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
    let y = r.top() + 10.0;
    let x_of = |dbm: f32| r.left() + 6.0 + (r.width() - 12.0) * ((dbm + 90.0) / 60.0).clamp(0.0, 1.0);
    for (a, b, c) in [(-90.0, -72.0, p.bad), (-72.0, -65.0, p.warn), (-65.0, -30.0, p.ok)] {
        ui.painter().rect_filled(Rect::from_min_max(pos2(x_of(a), y - 2.0), pos2(x_of(b), y + 2.0)), 0.0, c.gamma_multiply(0.8));
    }
    let mut placed: Vec<f32> = Vec::new();
    let mut near: Option<String> = None;
    for (name, dbm) in signals {
        let x = x_of(*dbm as f32);
        let same = placed.iter().filter(|o| (**o - x).abs() < r.width() * 0.025).count();
        placed.push(x);
        let dy = match same { 0 => 0.0, n if n % 2 == 1 => -4.0, _ => 4.0 };
        let at = pos2(x, y + dy);
        ui.painter().circle(at, 5.0, p.canvas, Stroke::new(1.8, signal_color(ui, *dbm)));
        if resp.hover_pos().is_some_and(|h| h.distance(at) < 6.0) {
            near = Some(format!("{name}: {dbm} dBm"));
        }
    }
    if let Some(tip) = near {
        resp.on_hover_ui_at_pointer(|ui| { ui.label(raw(tip, 12.0, p.ink)); });
    }
    for k in 0..13 {
        let dbm = -90 + k * 5;
        let align = match k { 0 => Align2::LEFT_CENTER, 12 => Align2::RIGHT_CENTER, _ => Align2::CENTER_CENTER };
        let x = match k { 0 => r.left(), 12 => r.right(), _ => x_of(dbm as f32) };
        text(ui, pos2(x, r.bottom() - 8.0), align, dbm, 11.0, p.ink3);
    }
}

/// The last column: one figure, or bytes up and down.
pub(super) enum Volume {
    One(String),
    Both(String, String),
}

/// One line of the busiest devices.
pub(super) struct Row {
    pub name: String,
    pub kind: Kind,
    pub ip: String,
    /// `5 GHz`, `Wired`, or what the router says about the link.
    pub access: String,
    pub dbm: Option<i32>,
    pub up: Option<f32>,
    pub down: Option<f32>,
    pub volume: Volume,
}

/// The table of the busiest devices. (the row clicked, the link to all of them followed).
pub(super) fn traffic(ui: &mut Ui, rows: &[Row], all: usize, last: &str) -> (Option<usize>, bool) {
    let p = pal(ui);
    let mut every = false;
    ui.horizontal(|ui| {
        title(ui, "Top live traffic");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            every = ui.add(egui::Label::new(raw(trf("All {} clients", &[&all.to_string()]), 12.0, p.blue)).sense(Sense::click())).clicked();
        });
    });
    ui.add_space(8.0);
    let w = ui.available_width();
    // where the four left columns start, as parts of the width; the fifth ends at the right
    let at = [0.0, 0.28, 0.43, 0.62].map(|f| f * w);
    let (r, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
    for (x, h) in at.iter().zip(["Devices", "Access & IP", "Band / signal", "Live rate"]) {
        // the last head stands at the right end, the one before it keeps clear of it
        let room = if h == "Live rate" { w - x - text_width(ui, &tr(last), 11.0) - 24.0 } else { w * 0.14 };
        text(ui, pos2(r.left() + x + 8.0, r.center().y), Align2::LEFT_CENTER, fit(ui, &tr(h), 11.0, room), 11.0, p.ink3);
    }
    text(ui, pos2(r.right() - 8.0, r.center().y), Align2::RIGHT_CENTER, tr(last), 11.0, p.ink3);
    let mut chosen = None;
    for (i, row) in rows.iter().enumerate() {
        // the rows touch; what comes after the table keeps the usual spacing
        let (r, resp) = ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            hline(ui);
            ui.allocate_exact_size(vec2(w, 36.0), Sense::click())
        }).inner;
        if resp.hovered() {
            ui.painter().rect_filled(r, 4.0, p.subtle.gamma_multiply(0.5));
        }
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            chosen = Some(i);
        }
        let y = r.center().y;
        let x = |i: usize| r.left() + at[i] + 8.0;
        icons::device_art(ui.painter(), Rect::from_center_size(pos2(x(0) + 12.0, y), vec2(24.0, 24.0)), row.kind);
        text(ui, pos2(x(0) + 32.0, y), Align2::LEFT_CENTER, fit(ui, &row.name, 12.5, w * 0.28 - 44.0), 12.5, p.ink);
        text(ui, pos2(x(1), y), Align2::LEFT_CENTER, fit(ui, &row.ip, 12.0, w * 0.15 - 8.0), 12.0, p.ink2);
        let access = tr(&row.access);
        let access = fit(ui, &access, 12.0, w * 0.11);
        let after = x(2) + text_width(ui, &access, 12.0) + 6.0;
        text(ui, pos2(x(2), y), Align2::LEFT_CENTER, access, 12.0, p.ink2);
        if let Some(d) = row.dbm {
            text(ui, pos2(after, y), Align2::LEFT_CENTER, format!("{d} dBm"), 12.0, signal_color(ui, d));
        }
        // the arrows are painted, the fonts have none
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(x(3), r.top()), pos2(r.right(), r.bottom()))).layout(Layout::left_to_right(Align::Center)));
        child.spacing_mut().item_spacing.x = 8.0;
        // short units when the line is narrow
        let short = |v: f32| if v >= 1.0 { format!("{v:.1}M") } else { format!("{:.0}K", v * 1000.0) };
        let rate = |v: Option<f32>| v.map_or_else(|| NONE.to_string(), |v| if w < 700.0 { short(v) } else { fmt_rate(v) });
        rl(&mut child, format!("↑ {}", rate(row.up)), 12.0, p.up);
        rl(&mut child, format!("↓ {}", rate(row.down)), 12.0, p.down);
        match &row.volume {
            Volume::One(v) => text(ui, pos2(r.right() - 8.0, y), Align2::RIGHT_CENTER, v, 12.0, p.ink),
            Volume::Both(up, down) => {
                let area = Rect::from_min_max(pos2(r.right() - w * 0.14, r.top() + 2.0), pos2(r.right() - 8.0, r.bottom()));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Max)));
                child.spacing_mut().item_spacing.y = 0.0;
                rl(&mut child, format!("↑ {up}"), 11.5, p.up);
                rl(&mut child, format!("↓ {down}"), 11.5, p.down);
            }
        }
    }
    (chosen, every)
}

pub(super) fn autopilot(ui: &mut Ui, mode: &str, items: &[(Icon, String, String)]) -> bool {
    let open = head(ui, "Autopilot", Some(mode));
    ui.add_space(4.0);
    let p = pal(ui);
    for pair in items.chunks(2) {
        ui.columns(2, |cols| {
            for (ui, (icon, name, now)) in cols.iter_mut().zip(pair) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (r, _) = ui.allocate_exact_size(vec2(13.0, 18.0), Sense::hover());
                    icons::draw(ui.painter(), *icon, Rect::from_center_size(r.center(), vec2(13.0, 13.0)), p.ink2);
                    let shown = if now.is_empty() { tr(name) } else { format!("{name}: {now}") };
                    ui.label(raw(fit(ui, &shown, 12.0, ui.available_width()), 12.0, p.ink));
                });
            }
        });
    }
    open
}

/// The newest complaints of the system log: (text, when, is it bad). `None`: not known.
pub(super) fn activity(ui: &mut Ui, lines: Option<&[(String, String, bool)]>, action: bool) -> bool {
    let p = pal(ui);
    let open = head(ui, "Recent activity & alerts", action.then_some("All logs"));
    ui.add_space(4.0);
    match lines {
        None => { ui.label(raw(NONE, 12.0, p.ink3)); }
        Some([]) => muted(ui, "No open alerts"),
        Some(all) => {
            for (what, when, bad) in all {
                ui.horizontal(|ui| {
                    let room = ui.available_width() - text_width(ui, when, 11.0) - 8.0;
                    ui.label(raw(fit(ui, what, 12.0, room), 12.0, if *bad { p.warn } else { p.ink2 }));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(raw(when.as_str(), 11.0, p.ink3)));
                });
            }
        }
    }
    open
}
