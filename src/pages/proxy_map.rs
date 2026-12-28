//! The visited regions on a world map, what one of them saw, and the kinds of apps. After
//! Natural Earth 1:50m (public domain), simplified.

use super::{list, size, word};
use crate::i18n::{tr, trf};
use crate::theme::pal;
use crate::widgets::*;
use egui::{pos2, vec2, Pos2, Rect, Sense, Shape, Stroke, Ui};
use serde_json::Value;
use std::sync::OnceLock;

const SIZE: egui::Vec2 = vec2(1000.0, 402.0);

struct Country {
    code: &'static str,
    at: Pos2,
    rings: Vec<Vec<Pos2>>,
}

fn world() -> &'static [Country] {
    static WORLD: OnceLock<Vec<Country>> = OnceLock::new();
    WORLD.get_or_init(|| {
        include_str!("world.txt").lines().filter_map(|line| {
            let mut words = line.splitn(4, ' ');
            let (code, x, y) = (words.next()?, words.next()?.parse().ok()?, words.next()?.parse().ok()?);
            let rings = words.next().unwrap_or("").split(['M', 'Z']).filter_map(|ring| {
                let n: Vec<f32> = ring.split_whitespace().filter_map(|w| w.parse().ok()).collect();
                let points: Vec<Pos2> = n.chunks_exact(2).map(|p| pos2(p[0], p[1])).collect();
                (points.len() > 2).then_some(points)
            }).collect();
            Some(Country { code, at: pos2(x, y), rings })
        }).collect()
    })
}

fn bytes(row: &Value) -> u64 {
    row["up"].as_u64().unwrap_or(0).saturating_add(row["down"].as_u64().unwrap_or(0))
}

/// Outlines; visited countries in the colour of the way most of their traffic took, with an arc
/// from `home` when the user has said where that is. A click on a dot chooses the region.
pub(super) fn map(ui: &mut Ui, rows: &[Value], selected: &mut Option<String>, home: Option<&str>) {
    let p = pal(ui);
    let width = ui.available_width();
    let scale = width / SIZE.x;
    let (area, _) = ui.allocate_exact_size(vec2(width, SIZE.y * scale), Sense::hover());
    let painter = ui.painter().with_clip_rect(area);
    let place = |q: Pos2| area.min + q.to_vec2() * scale;
    let visited = |code: &str| rows.iter().find(|r| r["key"] == code);
    let colour = |row: &Value| if row["proxied"].as_u64().unwrap_or(0) * 2 >= bytes(row) { p.blue } else { p.ok };
    for c in world() {
        let row = visited(c.code);
        let stroke = match row {
            Some(row) => Stroke::new(1.4, colour(row)),
            None => Stroke::new(0.6, p.ink3.gamma_multiply(0.5)),
        };
        for ring in &c.rings {
            painter.add(Shape::closed_line(ring.iter().map(|q| place(*q)).collect(), stroke));
        }
    }
    let from = home.and_then(|h| world().iter().find(|c| c.code == h)).map(|c| place(c.at));
    for row in rows {
        let Some(c) = world().iter().find(|c| c.code == word(row, "key")) else { continue };
        let to = place(c.at);
        if let Some(from) = from.filter(|f| f.distance(to) > 4.0) {
            let lift = pos2((from.x + to.x) / 2.0, (from.y + to.y) / 2.0 - from.distance(to) * 0.25);
            painter.add(egui::epaint::QuadraticBezierShape::from_points_stroke([from, lift, to], false, egui::Color32::TRANSPARENT, Stroke::new(1.2, colour(row))));
        }
        let chosen = selected.as_deref() == Some(c.code);
        painter.circle_filled(to, if chosen { 6.0 } else { 3.5 }, colour(row));
        let hit = ui.interact(Rect::from_center_size(to, vec2(14.0, 14.0)), ui.scope_id().with(("land", c.code)), Sense::click());
        if hit.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(format!("{} {}", c.code, size(bytes(row)))).clicked() {
            *selected = (!chosen).then(|| c.code.to_string());
        }
    }
}

/// Totals, the two ways, both directions and the busiest names of one region.
pub(super) fn details(ui: &mut Ui, row: &Value, all: u64, selected: &mut Option<String>, home: &mut Option<String>) {
    let p = pal(ui);
    let code = word(row, "key");
    ui.horizontal(|ui| {
        ui.label(raw(code, 15.0, p.ink).strong());
        if link(ui, "Draw the arcs from here").clicked() {
            *home = Some(code.to_string());
        }
        if link(ui, "Close").clicked() {
            *selected = None;
        }
    });
    let total = bytes(row);
    kv(ui, "Traffic", raw_val(ui, format!("{} ({}%)", size(total), total * 100 / all.max(1))));
    let proxied = row["proxied"].as_u64().unwrap_or(0);
    kv(ui, "Proxy / direct", raw_val(ui, format!("{} / {}", size(proxied), size(total.saturating_sub(proxied)))));
    kv(ui, "Upload / download", raw_val(ui, format!("{} / {}", size(row["up"].as_u64().unwrap_or(0)), size(row["down"].as_u64().unwrap_or(0)))));
    for d in list(row, "domains") {
        ui.horizontal(|ui| {
            ui.label(raw(word(d, "key"), 13.0, p.ink));
            ui.label(raw(size(d["bytes"].as_u64().unwrap_or(0)), 12.5, p.ink2));
        });
    }
}

/// What kinds of apps the counted names belong to.
pub(super) fn apps(ui: &mut Ui, apps: &[Value]) {
    let p = pal(ui);
    let all: u64 = apps.iter().filter_map(|a| a["bytes"].as_u64()).sum();
    if all == 0 {
        return;
    }
    ui.add_space(8.0);
    ui.label(rt("App categories", 13.0, p.ink2));
    for a in apps {
        let n = a["bytes"].as_u64().unwrap_or(0);
        super::share_row(ui, &tr(word(a, "key")), n as f32 / all as f32, p.blue, &size(n));
    }
}

/// How much of the probe budget is used, and what the probes measured.
pub(super) fn warm(ui: &mut Ui, warm: &Value) {
    let p = pal(ui);
    let n = |k: &str| warm[k].as_u64().unwrap_or(0);
    muted(ui, &trf("Bandwidth probes used {} of {} this month", &[&size(n("used")), &size(n("budget"))]));
    for node in list(warm, "nodes") {
        ui.horizontal_wrapped(|ui| {
            ui.label(raw(super::shown(word(node, "name")), 12.5, p.ink));
            let ttfb = node["ttfb_ms"].as_u64().map_or_else(|| "—".into(), |v| format!("{v} ms"));
            let mbps = node["mbps"].as_f64().map_or_else(|| "—".into(), |v| format!("{v:.1} Mbps"));
            ui.label(raw(format!("{ttfb} · {mbps}"), 12.5, p.ink2));
            if node["slow"] == true {
                badge(ui, "Too slow", p.warn, p.subtle);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_world_is_there() {
        let w = super::world();
        assert!(w.len() > 200);
        assert!(w.iter().any(|c| c.code == "AT" && !c.rings.is_empty()));
    }
}
