//! The two narrow columns of the Time machine: kinds and devices, and the day as a ruler.

use super::{clock_of, level_of, moment, tone, Data, DAY, KINDS};
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{fs, pal};
use crate::widgets::*;
use crate::widgets_controls::search_field;
use crate::State;
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, Ui};

/// The picture of a kind of event, by its place in `KINDS`.
pub(super) fn kind_icon(p: &egui::Painter, kind: usize, r: Rect, color: Color32) {
    let line = Stroke::new(1.4, color);
    let c = r.center();
    let u = r.width() / 16.0;
    let at = |x: f32, y: f32| pos2(c.x + x * u, c.y + y * u);
    match kind {
        // power
        1 => {
            let arc = (0..=20).map(|i| {
                let a = (-50.0 + i as f32 * 14.0).to_radians();
                at(a.cos() * 6.0, a.sin() * 6.0 + 1.0)
            });
            p.add(egui::Shape::line(arc.collect(), line));
            p.line_segment([at(0.0, -7.0), at(0.0, -0.5)], line);
        }
        // branch
        4 => {
            p.line_segment([at(-4.0, -5.0), at(-4.0, 3.0)], line);
            p.add(egui::Shape::line(vec![at(4.0, -3.0), at(4.0, -1.0), at(2.0, 1.5), at(-4.0, 3.0)], line));
            for (x, y) in [(-4.0, 5.0), (4.0, -5.0)] {
                p.circle_stroke(at(x, y), 2.0 * u, line);
            }
        }
        _ => {
            let icon = [Icon::Clock, Icon::Clock, Icon::Wifi, Icon::Globe, Icon::Bolt, Icon::Gear, Icon::Disk][kind.min(6)];
            icons::draw(p, icon, r, color);
        }
    }
}

/// The place in `KINDS` of an event's category.
pub(super) fn kind_of(category: &str) -> usize {
    KINDS.iter().position(|k| !k.1.is_empty() && k.1 == category).unwrap_or(6)
}

/// A line of the side column: it lights up under the pointer and when chosen.
fn item(ui: &mut Ui, on: bool, height: f32) -> (Rect, egui::Response) {
    let p = pal(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    if on || resp.hovered() {
        ui.painter().rect_filled(r, 8.0, if on { p.selected } else { p.hover });
    }
    focus_ring(ui, r, 8.0, &resp);
    (r, resp.on_hover_cursor(egui::CursorIcon::PointingHand))
}

fn text(ui: &Ui, pos: egui::Pos2, align: Align2, s: &str, size: f32, color: Color32) {
    ui.painter().text(pos, align, s, FontId::proportional(size), color);
}

pub(super) fn devices(ui: &mut Ui, st: &mut State, data: &Data, rect: Rect) {
    let p = pal(ui);
    egui::Frame::new().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
        ui.set_width(rect.width() - 24.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        for (i, (name, category)) in KINDS.iter().enumerate() {
            let on = st.events.kind == i;
            let (r, resp) = item(ui, on, 34.0);
            let color = if on { p.blue } else { p.ink };
            kind_icon(ui.painter(), i, Rect::from_center_size(pos2(r.left() + 18.0, r.center().y), vec2(14.0, 14.0)), color);
            let count: usize = data.all.iter().filter(|e| category.is_empty() || e.category == *category).map(|e| e.times).sum();
            // no events read: no figure, rather than a zero
            let count = if data.why.is_some() { String::new() } else { count.to_string() };
            let room = r.width() - 40.0 - text_width(ui, &count, fs::SM) - 14.0;
            let name = if i == 0 { tr("All events") } else { tr(name) };
            text(ui, pos2(r.left() + 34.0, r.center().y), Align2::LEFT_CENTER, &fit(ui, &name, fs::SM, room), fs::SM, color);
            text(ui, pos2(r.right() - 10.0, r.center().y), Align2::RIGHT_CENTER, &count, fs::SM, p.ink3);
            if resp.on_hover_text(name).clicked() {
                st.events.kind = i;
            }
        }
        ui.add_space(8.0);
        hline(ui);
        ui.add_space(8.0);
        search_field(ui, &mut st.events.query, "Filter devices", ui.available_width());
        ui.add_space(6.0);
        egui::ScrollArea::vertical().id_salt("tl-devices").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let query = st.events.query.trim().to_lowercase();
            if query.is_empty() {
                let on = st.route_mac.is_none();
                let (r, resp) = item(ui, on, 34.0);
                text(ui, pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, &tr("All devices"), fs::SM, if on { p.blue } else { p.ink });
                if resp.clicked() {
                    st.route_mac = None;
                }
            }
            let mut found: Vec<_> = data.devices.iter().filter(|d| query.is_empty() || [&d.name, &d.ip, &d.mac].iter().any(|v| v.to_lowercase().contains(&query))).collect();
            found.sort_by_key(|d| (d.online != Some(true), d.name.to_lowercase()));
            for d in found {
                let on = st.route_mac.as_ref().is_some_and(|m| m.eq_ignore_ascii_case(&d.mac));
                let (r, resp) = item(ui, on, 34.0);
                icons::device_art(ui.painter(), Rect::from_center_size(pos2(r.left() + 18.0, r.center().y), vec2(24.0, 24.0)), d.kind);
                let name = fit(ui, &d.name, fs::SM, r.width() - 34.0 - 20.0);
                let end = r.left() + 34.0 + text_width(ui, &name, fs::SM);
                text(ui, pos2(r.left() + 34.0, r.center().y), Align2::LEFT_CENTER, &name, fs::SM, if on { p.blue } else { p.ink });
                if let Some(online) = d.online {
                    ui.painter().circle_filled(pos2(end + 10.0, r.center().y), 3.0, if online { p.ok } else { p.offline });
                }
                if resp.clicked() {
                    st.route_mac = (!on).then(|| d.mac.to_uppercase());
                }
            }
        });
    });
}

/// The hours of the day as (age from, age to), newest first. The two at the ends are only parts
/// of an hour: one too short for a chip (`least` seconds) joins its neighbour.
pub(super) fn hours(into_hour: u64, least: u64) -> Vec<(u64, u64)> {
    let mut edges: Vec<u64> = std::iter::once(0).chain((0..24).map(|k| into_hour + k * 3600).filter(|a| *a > 0 && *a < DAY)).chain([DAY]).collect();
    if edges.len() > 2 && edges[1] < least {
        edges.remove(1);
    }
    if edges.len() > 2 && DAY - edges[edges.len() - 2] < least {
        edges.remove(edges.len() - 2);
    }
    edges.windows(2).map(|w| (w[0], w[1])).collect()
}

/// The last 24 hours upright, now at the top. Dragging picks the moment and brings the nearest
/// event into view.
pub(super) fn ruler(ui: &mut Ui, st: &mut State, data: &Data, rect: Rect) {
    let p = pal(ui);
    let narrow = rect.width() < 180.0;
    let day: Vec<(usize, &super::Row)> = data.shown.iter().enumerate().filter(|(_, r)| r.ago < DAY).collect();
    let head = rect.top() + 20.0;
    let count: usize = day.iter().map(|(_, r)| r.times).sum();
    let count = trf("{} entries", &[&count.to_string()]);
    let title = tr("Last 24 h");
    text(ui, pos2(rect.left() + 12.0, head), Align2::LEFT_CENTER, &title, fs::SM, p.ink);
    if data.why.is_none() && text_width(ui, &title, fs::SM) + text_width(ui, &count, fs::SM) + 32.0 <= rect.width() {
        text(ui, pos2(rect.right() - 12.0, head), Align2::RIGHT_CENTER, &count, fs::SM, p.ink3);
    }
    let area = Rect::from_min_max(pos2(rect.left(), rect.top() + 56.0), pos2(rect.right(), rect.bottom() - 20.0));
    if area.height() < 100.0 {
        return;
    }
    let resp = ui.interact(area, ui.scope_id().with("scale"), Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::ResizeVertical);
    let mut picked = None;
    if resp.clicked() || resp.dragged() {
        if let Some(pt) = resp.interact_pointer_pos() {
            st.tl_pos = ((area.bottom() - pt.y) / area.height()).clamp(0.0, 1.0);
            let ago = ((1.0 - st.tl_pos) as f64 * DAY as f64) as u64;
            picked = day.iter().min_by_key(|(_, r)| r.ago.abs_diff(ago)).map(|(i, _)| *i);
        }
    }
    let y_of = |ago: u64| area.top() + area.height() * (ago.min(DAY) as f32 / DAY as f32);
    let marker = area.top() + area.height() * (1.0 - st.tl_pos);
    let band = rect.left() + 73.0;
    ui.painter().rect_filled(Rect::from_min_max(pos2(band - 3.0, area.top()), pos2(band + 3.0, area.bottom())), 3.0, p.blue.gamma_multiply(0.16));

    // hour lines at the full hours of this clock
    let into_hour = crate::clock::date_of(moment(0)).map_or(0, |d| u64::from(d.4) * 60);
    let slot = area.height() / 24.0;
    for k in 0..24u64 {
        let ago = into_hour + k * 3600;
        let y = y_of(ago);
        ui.painter().hline(rect.left() + 52.0..=rect.left() + 66.0, y, Stroke::new(1.0, p.ink3.gamma_multiply(0.7)));
        for tick in 1..6 {
            let at = y - slot * tick as f32 / 6.0;
            if at >= area.top() {
                ui.painter().hline(rect.left() + 59.0..=rect.left() + 66.0, at, Stroke::new(1.0, p.border));
            }
        }
        if (y - marker).abs() > 15.0 {
            text(ui, pos2(rect.left() + 46.0, y), Align2::RIGHT_CENTER, &clock_of(ago), fs::XS, p.ink3);
        }
    }

    // what happened in each hour, as small chips beside the band
    let height = slot.min(20.0);
    for (from, to) in hours(into_hour, (height / area.height() * DAY as f32) as u64) {
        let inside: Vec<_> = day.iter().filter(|(_, r)| r.ago >= from && r.ago < to).collect();
        if inside.is_empty() {
            continue;
        }
        let mut groups: Vec<(usize, usize, usize, &str)> = Vec::new(); // kind, events, first row, level
        for (i, r) in inside {
            let kind = kind_of(&r.category);
            match groups.iter_mut().find(|g| g.0 == kind) {
                Some(g) => g.1 += r.times,
                None => groups.push((kind, r.times, *i, level_of(r))),
            }
        }
        groups.sort_by_key(|g| std::cmp::Reverse(g.1));
        let y = (y_of(from) + y_of(to)) / 2.0;
        let mut x = rect.left() + 88.0;
        for (kind, n, first, level) in groups.into_iter().take(3) {
            let n = (n > 1 && !narrow && height >= 14.0).then(|| n.to_string());
            let width = 20.0 + n.as_ref().map_or(0.0, |n| text_width(ui, n, fs::XS) + 3.0);
            if x + width > rect.right() - 6.0 {
                break;
            }
            let chip = Rect::from_min_size(pos2(x, y - height / 2.0), vec2(width, height));
            let color = tone(ui, level);
            let hit = ui.interact(chip, ui.scope_id().with(("chip", from, kind)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            ui.painter().rect_filled(chip, 5.0, color.gamma_multiply(if hit.hovered() { 0.28 } else { 0.14 }));
            let side = (height - 6.0).min(12.0);
            kind_icon(ui.painter(), kind, Rect::from_center_size(pos2(x + 10.0, y), vec2(side, side)), color);
            if let Some(n) = n {
                text(ui, pos2(x + 17.0, y), Align2::LEFT_CENTER, &n, fs::XS, color);
            }
            if hit.clicked() {
                picked = Some(first);
                st.tl_pos = 1.0 - data.shown[first].ago as f32 / DAY as f32;
            }
            x += width + 4.0;
        }
    }
    for (_, r) in &day {
        ui.painter().circle_filled(pos2(band, y_of(r.ago)), 3.0, tone(ui, level_of(r)));
    }

    let ago = ((1.0 - st.tl_pos) as f64 * DAY as f64) as u64;
    let y = area.top() + area.height() * (1.0 - st.tl_pos);
    ui.painter().hline(rect.x_range(), y, Stroke::new(2.0, p.blue));
    let at = crate::clock::SystemTime::now().checked_sub(std::time::Duration::from_secs(ago)).and_then(wall_clock).unwrap_or_default();
    let width = text_width(ui, &at, fs::XS) + 12.0;
    let pill = Rect::from_min_size(pos2(rect.left() + 4.0, y - 9.0), vec2(width, 18.0));
    ui.painter().rect_filled(pill, 5.0, p.blue);
    text(ui, pill.center(), Align2::CENTER_CENTER, &at, fs::XS, Color32::WHITE);
    if picked.is_some() {
        st.events.jump = picked;
    }
}
