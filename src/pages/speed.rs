use crate::sim::*;
use crate::theme::pal;
use crate::widgets::*;
use crate::{SpeedPhase, State};
use egui::{pos2, vec2, Align2, FontId, Sense, Stroke, Ui};
use std::f32::consts::PI;

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    let now = ui.ctx().input(|i| i.time);
    super::body(ui, |ui| {
        ui.vertical_centered(|ui| {
            let mut m = st.speed_mode;
            if seg(ui, &mut m, &["WAN", "LAN", "Proxy"], false) && m != st.speed_mode { st.speed_mode = m; st.speed = SpeedPhase::Idle; }
            ui.add_space(26.0);
            let (r, _) = ui.allocate_exact_size(vec2(320.0, 230.0), Sense::hover());
            let c = pos2(r.center().x, r.bottom() - 30.0);
            let radius = 130.0;
            let arc = |a0: f32, a1: f32| -> Vec<egui::Pos2> { (0..=60).map(|i| { let a = a0 + (a1 - a0) * i as f32 / 60.0; pos2(c.x + radius * a.cos(), c.y + radius * a.sin()) }).collect() };
            ui.painter().add(egui::Shape::line(arc(PI * 0.85, PI * 2.15), Stroke::new(14.0, p.track)));
            let (value, label, frac) = match st.speed {
                SpeedPhase::Idle => (0.0, "Ready".to_string(), 0.0),
                SpeedPhase::Running(start) => {
                    let f = ((now - start) / 6.0) as f32;
                    let top = [940.0, 940.0, 260.0][st.speed_mode.min(2)];
                    let v = top * (0.55 + 0.4 * (f * 11.0).sin().abs()) * f.min(1.0).sqrt();
                    (v, if f < 0.5 { "Testing download".into() } else { "Testing upload".into() }, v / top)
                }
                SpeedPhase::Done => (st.speed_result.0, "Download".to_string(), st.speed_result.0 / [940.0, 940.0, 260.0][st.speed_mode.min(2)]),
            };
            if frac > 0.0 {
                let a1 = PI * 0.85 + PI * 1.3 * frac.clamp(0.0, 1.0);
                ui.painter().add(egui::Shape::line(arc(PI * 0.85, a1), Stroke::new(14.0, p.down)));
            }
            ui.painter().text(pos2(c.x, c.y - 56.0), Align2::CENTER_CENTER, format!("{value:.0}"), FontId::proportional(54.0), p.ink);
            ui.painter().text(pos2(c.x, c.y - 14.0), Align2::CENTER_CENTER, "Mbps", FontId::proportional(14.0), p.ink2);
            ui.painter().text(pos2(c.x, c.y + 16.0), Align2::CENTER_CENTER, label, FontId::proportional(13.0), p.ink3);
            ui.add_space(8.0);
            let running = matches!(st.speed, SpeedPhase::Running(_));
            if ui.add_enabled_ui(!running, |ui| button(ui, if running { "Testing…" } else if st.speed == SpeedPhase::Done { "Run again" } else { "Start test" }, true)).inner.clicked() {
                st.speed = SpeedPhase::Running(now);
            }
            ui.add_space(24.0);
            if st.speed == SpeedPhase::Done {
                let (d, u, ping) = st.speed_result;
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 480.0).max(0.0) / 2.0);
                    for (l, v, c) in [("Download", format!("{d:.0} Mbps"), p.down), ("Upload", format!("{u:.0} Mbps"), p.up), ("Latency", format!("{ping:.1} ms"), p.ink)] {
                        ui.vertical(|ui| { ui.set_width(160.0); ui.label(rt(l, 12.5, p.ink3)); ui.label(rt(v, 22.0, c).strong()); });
                    }
                });
            }
        });
        let _ = sim;
    });
}
