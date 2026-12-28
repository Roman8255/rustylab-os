use crate::icons;
use crate::sim::*;
use crate::theme::pal;
use crate::State;
use egui::{pos2, vec2, Align2, FontId, Rect, Sense, Stroke, Ui};

pub use super::topology_flow::real;

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State, tab: usize) {
    if tab == 0 { super::topology_flow::show_sample(ui, sim, st) } else { floorplan(ui, sim) }
}

fn floorplan(ui: &mut Ui, sim: &mut Sim) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, p.bg);
    let area = rect.shrink2(vec2(rect.width() * 0.12, 40.0));
    let rooms = [("Living room", 0.0, 0.0, 0.52, 0.62), ("Kitchen", 0.52, 0.0, 0.48, 0.38), ("Study", 0.52, 0.38, 0.48, 0.62), ("Bedroom", 0.0, 0.62, 0.52, 0.38)];
    for (name, x, y, w, h) in rooms {
        let r = Rect::from_min_size(pos2(area.left() + area.width() * x, area.top() + area.height() * y), vec2(area.width() * w, area.height() * h)).shrink(2.0);
        ui.painter().rect_filled(r, 4.0, p.surface);
        ui.painter().rect_stroke(r, 4.0, Stroke::new(2.0, p.border), egui::StrokeKind::Inside);
        ui.painter().text(r.left_top() + vec2(12.0, 14.0), Align2::LEFT_CENTER, name, FontId::proportional(13.0), p.ink3);
    }
    let ap_pos = [pos2(area.left() + area.width() * 0.26, area.top() + area.height() * 0.32), pos2(area.left() + area.width() * 0.26, area.top() + area.height() * 0.82)];
    for (i, c) in ap_pos.iter().enumerate() {
        for r in [60.0f32, 110.0, 160.0] {
            ui.painter().circle_stroke(*c, r + (sim.time as f32 * 6.0 + i as f32 * 20.0) % 12.0, Stroke::new(1.0, p.blue_soft));
        }
        icons::device_glyph(ui.painter(), Rect::from_center_size(*c, vec2(32.0, 32.0)), icons::Kind::Ap, ui.visuals().dark_mode);
        ui.painter().text(*c + vec2(0.0, 26.0), Align2::CENTER_CENTER, sim.aps[i].name, FontId::proportional(11.5), p.ink2);
    }
    for (i, d) in sim.devices.iter().enumerate().filter(|(_, d)| d.band != Band::Wired) {
        let ap = ap_pos[(d.ap.max(1) - 1).min(1)];
        let ang = hash(d.seed) * std::f32::consts::TAU;
        let dist = 40.0 + (-(d.dbm as f32) - 40.0) * 3.6;
        let pt = ap + vec2(ang.cos() * dist, ang.sin() * dist * 0.7);
        let pt = pos2(pt.x.clamp(rect.left() + 40.0, rect.right() - 40.0), pt.y.clamp(rect.top() + 40.0, rect.bottom() - 40.0));
        ui.painter().circle_filled(pt, 6.0, if d.dbm > -60 { p.ok } else { p.warn });
        if i % 3 == 0 { ui.painter().text(pt + vec2(10.0, 0.0), Align2::LEFT_CENTER, d.name.chars().take(14).collect::<String>(), FontId::proportional(10.5), p.ink3); }
    }
}
