use crate::clock::SystemTime;
use crate::i18n::{tr, trf};
use crate::sim::*;
use crate::speedtest::Part;
use crate::theme::pal;
use crate::widgets::*;
use crate::{SpeedPhase, State, SPEED_WHERE};
use egui::{pos2, vec2, Align2, FontId, Sense, Stroke, Ui};
use std::f32::consts::PI;

#[path = "speed_history.rs"]
mod history;
#[path = "speed_lan.rs"]
mod lan;
#[path = "speed_other.rs"]
mod other;

pub use history::record;

/// What the page remembers between two frames.
#[derive(Default)]
pub struct View {
    lan: other::Lan,
    proxy: other::Proxy,
    history: history::View,
}

/// A missing value is a dash, never a zero.
fn num(v: Option<f32>) -> String {
    match v {
        None => "–".into(),
        Some(v) if v < 10.0 => format!("{v:.1}"),
        Some(v) => format!("{v:.0}"),
    }
}

/// Why the test failed, translated: some texts are keys of the app, others finished sentences
/// with values in them.
fn why(e: &str) -> String {
    Some(tr(e)).filter(|t| t != e).unwrap_or_else(|| super::messages::error(e))
}

/// End of the dial: the first round number that holds the value.
fn dial_top(v: f32) -> f32 {
    [10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0, 5000.0, 10_000.0].into_iter().find(|t| v <= *t).unwrap_or(v)
}

/// How far the needle gets towards its goal in `dt` seconds: fast at first, then gently.
fn ease(shown: f32, goal: f32, dt: f32) -> f32 {
    let next = shown + (goal - shown) * (1.0 - (-dt / 0.22).exp());
    if (goal - next).abs() < goal.abs() * 0.002 + 0.01 { goal } else { next }
}

/// The value and the end of the dial as drawn now, which follow the measured ones smoothly.
fn glide(ui: &Ui, value: Option<f32>) -> (Option<f32>, f32) {
    let id = egui::Id::unique("speed-dial");
    let (mut shown, mut top) = ui.data(|d| d.get_temp::<(f32, f32)>(id)).unwrap_or((0.0, 10.0));
    let goal = value.map_or(0.0, |v| v.max(0.0));
    let goal_top = value.map_or(10.0, dial_top);
    let dt = ui.input(|i| i.stable_dt).min(0.05);
    // a missing value starts from the bottom again
    shown = if value.is_none() { 0.0 } else { ease(shown, goal, dt) };
    top = if value.is_none() { goal_top } else { ease(top, goal_top, dt) };
    ui.data_mut(|d| d.insert_temp(id, (shown, top)));
    if shown != goal || top != goal_top { ui.ctx().request_repaint(); }
    (value.map(|_| shown), top.max(shown))
}

/// Upload goes up in blue, download goes down in green: one 2 px bar per sample, newest on the right.
fn trace(ui: &mut Ui, samples: &[Vec<(f32, SystemTime)>; 2]) {
    let p = pal(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(320.0, 56.0), Sense::hover());
    if samples.iter().all(Vec::is_empty) { return; }
    let max = samples.iter().flatten().fold(1.0f32, |a, s| a.max(s.0));
    let mid = r.center().y;
    ui.painter().hline(r.x_range(), mid, Stroke::new(1.0, p.track));
    for (i, color, way) in [(1, p.up, -1.0), (0, p.down, 1.0)] {
        for (n, (v, _)) in samples[i].iter().rev().take(64).enumerate() {
            let x = r.right() - 2.0 - n as f32 * 5.0;
            let h = (v / max * (r.height() / 2.0 - 2.0)).max(1.0);
            ui.painter().line_segment([pos2(x, mid + way), pos2(x, mid + way * (1.0 + h))], Stroke::new(2.0, color));
        }
    }
    let Some(at) = resp.hover_pos() else { return };
    let n = ((r.right() - at.x) / 5.0).max(0.0) as usize;
    // the two directions were measured one after the other: each bar has its own time
    let [down, up] = [0, 1].map(|i| samples[i].iter().rev().take(64).nth(n));
    if up.is_none() && down.is_none() { return; }
    chart_marker(ui.painter(), ui, r.right() - 2.0 - n as f32 * 5.0, r);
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

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State, tab: usize) {
    super::body(ui, |ui| {
        ui.vertical_centered(|ui| match tab {
            1 => other::lan(ui, st),
            2 => other::proxy(ui, st),
            _ => wan(ui, sim, st),
        });
        ui.add_space(28.0);
        history::show(ui, st);
    });
}

/// The dial. `busy`: nothing to show a speed for yet, so a piece of the arc travels.
fn dial(ui: &mut Ui, value: Option<f32>, label: &str, color: egui::Color32, busy: bool) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(320.0, 230.0), Sense::hover());
    let c = pos2(r.center().x, r.bottom() - 30.0);
    let radius = 130.0;
    let arc = |a0: f32, a1: f32| -> Vec<egui::Pos2> { (0..=60).map(|i| { let a = a0 + (a1 - a0) * i as f32 / 60.0; pos2(c.x + radius * a.cos(), c.y + radius * a.sin()) }).collect() };
    ui.painter().add(egui::Shape::line(arc(PI * 0.85, PI * 2.15), Stroke::new(14.0, p.track)));
    let (value, top) = glide(ui, value);
    // nothing to show a speed for while the latency is measured: a piece of the arc travels
    if busy {
        ui.ctx().request_repaint();
        let at = (ui.input(|i| i.time) as f32 * 2.4).sin() * 0.5 + 0.5;
        let a0 = PI * 0.85 + PI * 1.05 * at;
        ui.painter().add(egui::Shape::line(arc(a0, a0 + PI * 0.25), Stroke::new(14.0, color)));
    }
    if let Some(v) = value.filter(|v| *v > 0.0) {
        let a1 = PI * 0.85 + PI * 1.3 * (v / top).clamp(0.0, 1.0);
        ui.painter().add(egui::Shape::line(arc(PI * 0.85, a1), Stroke::new(14.0, color)));
    }
    ui.painter().text(pos2(c.x, c.y - 56.0), Align2::CENTER_CENTER, num(value), FontId::proportional(54.0), p.ink);
    ui.painter().text(pos2(c.x, c.y - 14.0), Align2::CENTER_CENTER, "Mbps", FontId::proportional(14.0), p.ink2);
    ui.painter().text(pos2(c.x, c.y + 16.0), Align2::CENTER_CENTER, tr(label), FontId::proportional(13.0), p.ink3);
}

/// The internet test.
fn wan(ui: &mut Ui, sim: &Sim, st: &mut State) {
    let p = pal(ui);
    let running = matches!(st.speed, SpeedPhase::Running { .. });
    // a browser cannot measure by itself, so there is nothing to choose
    if !st.web {
        ui.add_enabled_ui(!running, |ui| seg(ui, &mut st.speed_where, &SPEED_WHERE, false));
        ui.add_space(8.0);
    }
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
    let (value, label, color) = match &st.speed {
        SpeedPhase::Idle => (None, "Ready", p.down),
        SpeedPhase::Failed(_) => (None, "The test failed", p.down),
        SpeedPhase::Done { report, .. } => (report.down_mbps, "Download", p.down),
        SpeedPhase::Running { router, part, live } => {
            // the router's own WAN counters show what is going through right now
            let wan = |pick: fn(crate::openwrt::Rate) -> Option<f32>| sim.real.as_ref().filter(|_| *router).and_then(|r| pick(r.rate));
            match part {
                Part::Latency => (None, "Testing latency", p.down),
                Part::Download => (live.or(wan(|r| r.1)), "Testing download", p.down),
                Part::Upload => (live.or(wan(|r| r.0)), "Testing upload", p.up),
            }
        }
    };
    dial(ui, value, label, color, matches!(st.speed, SpeedPhase::Running { part: Part::Latency, .. }));
    if running { ui.ctx().request_repaint(); }
    ui.add_space(8.0);
    let word = match st.speed { SpeedPhase::Running { .. } => "Testing…", SpeedPhase::Idle => "Start test", _ => "Run again" };
    if ui.add_enabled_ui(!running, |ui| button(ui, word, true)).inner.clicked() { st.speed_start = true; }
    ui.add_space(24.0);
    // the three results have their places from the start, so nothing jumps when they arrive
    let results = match &st.speed {
        SpeedPhase::Done { report, .. } => Some((report.down_mbps, report.up_mbps, report.latency_ms)),
        // the measured values only: a live one could differ from the result
        SpeedPhase::Running { .. } => Some((None, None, None)),
        _ => None,
    };
    if let Some((down, up, latency)) = results {
        trace(ui, &st.speed_trace);
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.add_space((ui.available_width() - 480.0).max(0.0) / 2.0);
            let latency = latency.map_or("–".into(), |v| format!("{v:.1} ms"));
            let speed = |v: Option<f32>| if v.is_some() { format!("{} Mbps", num(v)) } else { num(v) };
            for (l, v, c) in [("Download", speed(down), p.down), ("Upload", speed(up), p.up), ("Latency", latency, p.ink)] {
                ui.vertical(|ui| { ui.set_width(160.0); ui.label(rt(l, 12.5, p.ink3)); ui.label(rt(v, 22.0, c).strong()); });
            }
        });
    }
    if let SpeedPhase::Done { place, report } = &st.speed {
        ui.add_space(16.0);
        ui.label(rt(match place { Some(n) => trf("Measured on the router {}", &[n]), None => tr("Measured from this computer") }, 13.0, p.ink2));
        if let Some(e) = &report.problem { ui.label(rt(trf("Not everything could be measured: {}", &[e]), 12.5, p.ink3)); }
    }
    if let SpeedPhase::Failed(e) = &st.speed { ui.label(raw(why(e), 13.0, p.bad)); }
    if let Some(e) = &st.speed_note { ui.label(rt(trf("The router could not run the test: {}", &[&tr(e)]), 12.5, p.ink3)); }
    ui.add_space(12.0);
    muted(ui, "Contacts speed.cloudflare.com and uses the full line for about 15 seconds.");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_values_and_the_dial() {
        assert_eq!((num(None), num(Some(3.24)), num(Some(431.6))), ("–".into(), "3.2".into(), "432".into()));
        assert_eq!((dial_top(9.0), dial_top(300.0), dial_top(20_000.0)), (10.0, 500.0, 20_000.0));
    }

    #[test]
    fn a_failure_is_translated_both_ways() {
        crate::i18n::set(1);
        for e in ["the router does not allow it yet, see scripts/allow-speed-test.sh", "the agent answered HTTP 500"] {
            assert_ne!(why(e), e);
        }
        assert_eq!(why("something new"), "something new");
    }

    #[test]
    fn the_needle_glides_and_arrives() {
        let one = ease(0.0, 100.0, 1.0 / 60.0);
        assert!(one > 1.0 && one < 15.0, "no jump in one frame: {one}");
        let mut v = 0.0;
        for _ in 0..120 { v = ease(v, 100.0, 1.0 / 60.0); }
        assert_eq!(v, 100.0);
    }
}
