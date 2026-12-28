use super::body;
use crate::sim::*;
use crate::theme::pal;
use crate::widgets::*;
use crate::State;
use egui::{pos2, vec2, Rect, Sense, Stroke, Ui};

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    body(ui, |ui| {
        ui.label(rt("Time machine", 18.0, p.ink).strong());
        muted(ui, "Scrub through the last 24 hours to see traffic and events at that moment.");
        ui.add_space(12.0);
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 160.0), Sense::click_and_drag());
        if let Some(pt) = resp.interact_pointer_pos() { st.tl_pos = ((pt.x - r.left()) / r.width()).clamp(0.0, 1.0); }
        let n = (r.width() / 3.0) as usize;
        let mid = r.center().y;
        for i in 0..n {
            let tt = i as f64 * 24.0 * 3600.0 / n as f64;
            let (u, d) = sim.wan(tt);
            let x = r.left() + i as f32 * 3.0;
            let hu = (u / 120.0 * 70.0).min(74.0);
            let hd = (d / 450.0 * 70.0).min(74.0);
            ui.painter().rect_filled(Rect::from_min_max(pos2(x, mid - hu), pos2(x + 2.0, mid)), 0.0, p.up.gamma_multiply(0.85));
            ui.painter().rect_filled(Rect::from_min_max(pos2(x, mid), pos2(x + 2.0, mid + hd)), 0.0, p.down.gamma_multiply(0.85));
        }
        if let Some(pt) = resp.hover_pos() {
            let i = (((pt.x - r.left()) / 3.0).max(0.0) as usize).min(n.saturating_sub(1));
            let tt = i as f64 * 24.0 * 3600.0 / n as f64;
            let (u, d) = sim.wan(tt);
            chart_marker(ui.painter(), ui, r.left() + i as f32 * 3.0 + 1.0, r);
            // the day ends now: a time later than the clock was yesterday
            let now = sim.start_clock as f64 + sim.time - T0;
            chart_tip(ui, Some(hms(tt as u32)), (now - tt).rem_euclid(24.0 * 3600.0) as u64, Some(u), Some(d));
        }
        let x = r.left() + r.width() * st.tl_pos;
        ui.painter().line_segment([pos2(x, r.top()), pos2(x, r.bottom())], Stroke::new(2.0, p.ink));
        ui.painter().circle_filled(pos2(x, r.top()), 5.0, p.ink);
        let secs = st.tl_pos as f64 * 24.0 * 3600.0;
        let (u, d) = sim.wan(secs);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let hh = (secs / 3600.0).floor();
            ui.label(rt(format!("{:02}:{:02}", hh, ((secs / 60.0) % 60.0).floor()), 16.0, p.ink).strong());
            arrow_text(ui, u, d, 13.5);
        });
        ui.add_space(14.0);
        title(ui, "Events");
        ui.add_space(6.0);
        for e in &sim.events {
            ui.horizontal(|ui| {
                ui.set_min_height(28.0);
                ui.add_sized([54.0, 18.0], egui::Label::new(rt(format!("{:02}:{:02}", e.at / 60, e.at % 60), 12.5, p.ink3)));
                dot(ui, [p.blue, p.ok, p.warn, p.bad][e.tone as usize % 4]);
                ui.label(rt(e.text, 13.0, p.ink));
            });
            hline(ui);
        }
    });
}
