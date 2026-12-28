use super::body;
use super::router_stats::{day, span, DAY};
use crate::i18n::{tr, trf};
use crate::openwrt::{History, Step};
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

/// Whether a history holds anything to show.
pub fn measured(h: &History) -> bool {
    h.step_s > 0 && h.steps.iter().any(|s| s.age_s < DAY && (s.rx.is_some() || s.tx.is_some() || s.up.is_some()))
}

/// (seconds long, seconds since it ended) of each time the line was down, newest first. A step
/// without a reading ends one: it is not known what happened there.
fn outages(h: &History) -> Vec<(u64, u64)> {
    let mut all: Vec<(u64, u64)> = Vec::new();
    let mut open = false;
    for s in h.steps.iter().filter(|s| s.age_s < DAY) {
        if s.up != Some(false) {
            open = false;
            continue;
        }
        match all.last_mut().filter(|_| open) {
            Some(o) => *o = (o.0 + u64::from(h.step_s), s.age_s),
            None => all.push((u64::from(h.step_s), s.age_s)),
        }
        open = true;
    }
    all.reverse();
    all
}

/// Average speed over a step.
fn mbps(bytes: Option<u64>, step_s: u32) -> Option<f32> {
    Some(bytes? as f32 * 8.0 / step_s as f32 / 1.0e6)
}

/// The history is fetched about once a minute, so the newest step can be that much older.
const REFETCH: u64 = 90;

/// The step that covers the moment `ago` seconds back, or the newest one when it is that close.
fn at(h: &History, ago: u64) -> Option<&Step> {
    let step = u64::from(h.step_s);
    h.steps.iter().find(|s| ago >= s.age_s && ago < s.age_s + step).or_else(|| h.steps.last().filter(|s| ago < s.age_s && s.age_s - ago <= step + REFETCH))
}

/// The last day of a connected router: its traffic and the times the line was down.
pub fn real(ui: &mut Ui, sim: &Sim, st: &mut State) {
    let p = pal(ui);
    body(ui, |ui| {
        ui.label(rt("Time machine", 18.0, p.ink).strong());
        muted(ui, "Traffic and outages of the last 24 hours, as the router measured them.");
        if let Some((_, live)) = &st.rt {
            super::router::problem(ui, live);
        }
        ui.add_space(12.0);
        let Some(h) = sim.real.as_ref().and_then(|r| r.snap.history.as_ref()).filter(|h| measured(h)) else {
            muted(ui, "The router has not told any history yet.");
            return;
        };
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 160.0), Sense::click_and_drag());
        if let Some(pt) = resp.interact_pointer_pos() {
            st.tl_pos = ((pt.x - r.left()) / r.width()).clamp(0.0, 1.0);
        }
        // the axis is always a whole day; what was not measured stays empty
        let x_of = |age: u64| r.right() - r.width() * (age as f32 / DAY as f32);
        let speeds = |s: &Step| [mbps(s.tx, h.step_s), mbps(s.rx, h.step_s)];
        let day_steps = || h.steps.iter().filter(|s| s.age_s < DAY);
        let top = day_steps().flat_map(speeds).flatten().fold(0.1f32, f32::max);
        let (mid, half) = (r.center().y, r.height() / 2.0 - 4.0);
        ui.painter().line_segment([pos2(r.left(), mid), pos2(r.right(), mid)], Stroke::new(1.0, p.hairline));
        for s in day_steps() {
            let (from, to) = (x_of(s.age_s + u64::from(h.step_s)).max(r.left()), x_of(s.age_s));
            if s.up == Some(false) {
                ui.painter().rect_filled(Rect::from_min_max(pos2(from, r.top()), pos2(to, r.bottom())), 0.0, p.bad.gamma_multiply(0.18));
            }
            let [up, down] = speeds(s);
            let x = (to - 2.0).max(r.left());
            if let Some(u) = up {
                ui.painter().rect_filled(Rect::from_min_max(pos2(x, mid - half * (u / top)), pos2(x + 2.0, mid)), 0.0, p.up);
            }
            if let Some(d) = down {
                ui.painter().rect_filled(Rect::from_min_max(pos2(x, mid), pos2(x + 2.0, mid + half * (d / top))), 0.0, p.down);
            }
        }
        if let Some(pt) = resp.hover_pos() {
            let ago = (((r.right() - pt.x) / r.width()).clamp(0.0, 1.0) as f64 * DAY as f64) as u64;
            let [up, down] = at(h, ago).map_or([None, None], speeds);
            chart_marker(ui.painter(), ui, pt.x, r);
            let then = crate::clock::SystemTime::now().checked_sub(std::time::Duration::from_secs(ago));
            chart_tip(ui, then.and_then(wall_clock), ago, up, down);
        }
        let x = r.left() + r.width() * st.tl_pos;
        ui.painter().line_segment([pos2(x, r.top()), pos2(x, r.bottom())], Stroke::new(2.0, p.ink));
        ui.painter().circle_filled(pos2(x, r.top()), 5.0, p.ink);
        ui.horizontal(|ui| {
            muted(ui, &trf("{} ago", &[&span(DAY)]));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| muted(ui, "Now"));
        });
        let ago = ((1.0 - st.tl_pos) as f64 * DAY as f64) as u64;
        let chosen = at(h, ago);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let when = if ago < u64::from(h.step_s) { tr("Latest reading") } else { trf("{} ago", &[&span(ago)]) };
            ui.label(raw(when, 16.0, p.ink).strong());
            let [up, down] = chosen.map_or([None, None], speeds);
            if up.is_none() && down.is_none() {
                muted(ui, "Nothing measured at this time");
            } else {
                rl(ui, format!("↑ {}", super::router_devices::rate(up)), 13.5, p.up);
                rl(ui, format!("↓ {}", super::router_devices::rate(down)), 13.5, p.down);
            }
            match chosen.and_then(|s| s.up) {
                Some(true) => { ui.label(rt("Link up", 13.0, p.ok)); }
                Some(false) => { ui.label(rt("Link dropped", 13.0, p.bad)); }
                None => {}
            }
        });
        ui.add_space(14.0);
        title(ui, "Events");
        ui.add_space(6.0);
        let down = outages(h);
        if down.is_empty() {
            let known = day(h).known_s;
            if known > 0 {
                muted(ui, &trf("No outage seen in the {} that were measured.", &[&span(known)]));
            } else {
                muted(ui, "The router does not say whether the connection was up.");
            }
        }
        for (long, ended) in down {
            ui.horizontal(|ui| {
                ui.set_min_height(28.0);
                dot(ui, p.bad);
                // one dropped reading marks its whole step, so the length is only an upper bound
                let text = trf("Link was down for at most {}, until {} ago", &[&span(long), &span(ended)]);
                ui.label(raw(text, 13.0, p.ink));
            });
            hline(ui);
        }
        ui.add_space(6.0);
        muted(ui, &trf("Each bar is {}; a shorter drop may not show.", &[&span(u64::from(h.step_s))]));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outages_are_runs_of_steps_without_the_line() {
        let step = |age_s, up| Step { age_s, up, ..Default::default() };
        let h = History { step_s: 60, steps: vec![step(360, Some(false)), step(300, Some(false)), step(240, None), step(180, Some(false)), step(120, Some(true)), step(60, Some(false)), step(20, Some(false))] };
        assert_eq!(outages(&h), [(120, 20), (60, 180), (120, 300)]);
        assert_eq!(at(&h, 125).map(|s| s.age_s), Some(120));
        assert_eq!(at(&h, 0).map(|s| s.age_s), Some(20));
        assert_eq!(at(&h, 4000), None);
        assert!(!measured(&History { step_s: 60, steps: vec![step(0, None)] }));
    }
}
