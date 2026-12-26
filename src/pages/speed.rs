use crate::i18n::{tr, trf};
use crate::sim::*;
use crate::speedtest::Part;
use crate::theme::pal;
use crate::widgets::*;
use crate::{SpeedPhase, State, SPEED_WHERE};
use egui::{pos2, vec2, Align2, FontId, Sense, Stroke, Ui};
use std::f32::consts::PI;

/// A missing value is a dash, never a zero.
fn num(v: Option<f32>) -> String {
    match v {
        None => "–".into(),
        Some(v) if v < 10.0 => format!("{v:.1}"),
        Some(v) => format!("{v:.0}"),
    }
}

/// End of the dial: the first round number that holds the value.
fn dial_top(v: f32) -> f32 {
    [10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0, 5000.0, 10_000.0].into_iter().find(|t| v <= *t).unwrap_or(v)
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    super::body(ui, |ui| {
        ui.vertical_centered(|ui| {
            let running = matches!(st.speed, SpeedPhase::Running { .. });
            ui.add_enabled_ui(!running, |ui| seg(ui, &mut st.speed_where, &SPEED_WHERE, false));
            ui.add_space(8.0);
            let other = !st.sample && matches!(st.rt, Some((Some(_), _)));
            muted(ui, match (st.speed_where, sim.real.is_some()) {
                (0, _) if other => "The connected router cannot run the test, so this computer does.",
                (1, _) if other => "The connected router cannot run the test.",
                (0, true) => "Runs on the router. If the router cannot do it, this computer does.",
                (0, false) => "No router is connected, so this computer runs the test.",
                (1, _) => "Runs on the router itself, so your Wi-Fi does not slow it down.",
                _ => "Runs from this computer, over your Wi-Fi or cable.",
            });
            ui.add_space(18.0);
            let (r, _) = ui.allocate_exact_size(vec2(320.0, 230.0), Sense::hover());
            let c = pos2(r.center().x, r.bottom() - 30.0);
            let radius = 130.0;
            let arc = |a0: f32, a1: f32| -> Vec<egui::Pos2> { (0..=60).map(|i| { let a = a0 + (a1 - a0) * i as f32 / 60.0; pos2(c.x + radius * a.cos(), c.y + radius * a.sin()) }).collect() };
            ui.painter().add(egui::Shape::line(arc(PI * 0.85, PI * 2.15), Stroke::new(14.0, p.track)));
            let (value, label, color) = match &st.speed {
                SpeedPhase::Idle => (None, "Ready", p.down),
                SpeedPhase::Failed(_) => (None, "The test failed", p.down),
                SpeedPhase::Done { report, .. } => (report.down_mbps, "Download", p.down),
                SpeedPhase::Running { router, part, live } => {
                    // the router's own WAN counters show what is going through right now
                    // (zero until there are two readings of them, so zero is not a measurement)
                    let wan = |pick: fn((f32, f32)) -> f32| sim.real.as_ref().filter(|_| *router).map(|r| pick(r.rate)).filter(|v| *v > 0.0);
                    match part {
                        Part::Latency => (None, "Testing latency", p.down),
                        Part::Download => (live.or(wan(|r| r.1)), "Testing download", p.down),
                        Part::Upload => (live.or(wan(|r| r.0)), "Testing upload", p.up),
                    }
                }
            };
            if let Some(v) = value.filter(|v| *v > 0.0) {
                let a1 = PI * 0.85 + PI * 1.3 * (v / dial_top(v)).clamp(0.0, 1.0);
                ui.painter().add(egui::Shape::line(arc(PI * 0.85, a1), Stroke::new(14.0, color)));
            }
            ui.painter().text(pos2(c.x, c.y - 56.0), Align2::CENTER_CENTER, num(value), FontId::proportional(54.0), p.ink);
            ui.painter().text(pos2(c.x, c.y - 14.0), Align2::CENTER_CENTER, "Mbps", FontId::proportional(14.0), p.ink2);
            ui.painter().text(pos2(c.x, c.y + 16.0), Align2::CENTER_CENTER, tr(label), FontId::proportional(13.0), p.ink3);
            ui.add_space(8.0);
            let word = match st.speed { SpeedPhase::Running { .. } => "Testing…", SpeedPhase::Idle => "Start test", _ => "Run again" };
            if ui.add_enabled_ui(!running, |ui| button(ui, word, true)).inner.clicked() { st.speed_start = true; }
            ui.add_space(24.0);
            if let SpeedPhase::Done { place, report } = &st.speed {
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 480.0).max(0.0) / 2.0);
                    let latency = report.latency_ms.map_or("–".into(), |v| format!("{v:.1} ms"));
                    let speed = |v: Option<f32>| if v.is_some() { format!("{} Mbps", num(v)) } else { num(v) };
                    for (l, v, c) in [("Download", speed(report.down_mbps), p.down), ("Upload", speed(report.up_mbps), p.up), ("Latency", latency, p.ink)] {
                        ui.vertical(|ui| { ui.set_width(160.0); ui.label(rt(l, 12.5, p.ink3)); ui.label(rt(v, 22.0, c).strong()); });
                    }
                });
                ui.add_space(16.0);
                ui.label(rt(match place { Some(n) => trf("Measured on the router {}", &[n]), None => tr("Measured from this computer") }, 13.0, p.ink2));
                if let Some(e) = &report.problem { ui.label(rt(trf("Not everything could be measured: {}", &[e]), 12.5, p.ink3)); }
            }
            if let SpeedPhase::Failed(e) = &st.speed { ui.label(rt(e, 13.0, p.bad)); }
            if let Some(e) = &st.speed_note { ui.label(rt(trf("The router could not run the test: {}", &[&tr(e)]), 12.5, p.ink3)); }
            ui.add_space(12.0);
            muted(ui, "Contacts speed.cloudflare.com and uses the full line for about 15 seconds.");
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_values_and_the_dial() {
        assert_eq!((num(None), num(Some(3.24)), num(Some(431.6))), ("–".into(), "3.2".into(), "432".into()));
        assert_eq!((dial_top(9.0), dial_top(300.0), dial_top(20_000.0)), (10.0, 500.0, 20_000.0));
    }
}
