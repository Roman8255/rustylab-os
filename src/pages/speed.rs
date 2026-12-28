use crate::i18n::{tr, trf};
use crate::sim::*;
use crate::speedtest::Part;
use crate::icons::Icon;
use crate::theme::pal;
use crate::widgets::*;
use crate::{SpeedPhase, State, SPEED_WHERE};
use egui::{vec2, Align, Layout, Ui};

#[path = "speed_hero.rs"]
mod hero;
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

/// How far the needle gets towards its goal in `dt` seconds: fast at first, then gently.
fn ease(shown: f32, goal: f32, dt: f32) -> f32 {
    let next = shown + (goal - shown) * (1.0 - (-dt / 0.22).exp());
    if (goal - next).abs() < goal.abs() * 0.002 + 0.01 { goal } else { next }
}

/// The value as drawn now, which follows the measured one smoothly.
fn glide(ui: &Ui, value: Option<f32>) -> Option<f32> {
    let id = egui::Id::unique("speed-dial");
    let shown = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
    let goal = value.map_or(0.0, |v| v.max(0.0));
    let dt = ui.input(|i| i.stable_dt).min(0.05);
    // a missing value starts from the bottom again
    let shown = if value.is_none() { 0.0 } else { ease(shown, goal, dt) };
    ui.data_mut(|d| d.insert_temp(id, shown));
    if shown != goal { ui.ctx().request_repaint(); }
    value.map(|_| shown)
}

const COLUMN: f32 = 720.0;

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State, tab: usize) {
    super::body(ui, |ui| {
        let width = ui.available_width().min(COLUMN);
        ui.vertical_centered(|ui| {
            ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Center), |ui| {
                ui.set_width(width);
                match tab {
                    1 => other::lan(ui, sim, st),
                    2 => other::proxy(ui, sim, st),
                    _ => wan(ui, sim, st),
                }
                ui.add_space(30.0);
                ui.with_layout(Layout::top_down(Align::Min), |ui| history::show(ui, st, tab));
            });
        });
    });
}

/// The internet address the router reports; the sample home has its own.
fn internet_address(sim: &Sim, st: &State) -> String {
    match sim.real.as_ref() {
        _ if st.sample => "203.0.113.24".into(),
        Some(r) => r.snap.wan_ip.clone().unwrap_or_else(|| "WAN".into()),
        None => "WAN".into(),
    }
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
    let run = match &st.speed {
        SpeedPhase::Idle | SpeedPhase::Failed(_) => hero::Run::Idle,
        SpeedPhase::Done { .. } => hero::Run::Done,
        SpeedPhase::Running { router, part, live } => {
            // the router's own WAN counters show what is going through right now
            let wan = |pick: fn(crate::openwrt::Rate) -> Option<f32>| sim.real.as_ref().filter(|_| *router).and_then(|r| pick(r.rate));
            hero::Run::Running(*part, match part {
                Part::Latency => None,
                Part::Download => live.or(wan(|r| r.1)),
                Part::Upload => live.or(wan(|r| r.0)),
            })
        }
    };
    // the measured values only: a live one could differ from the result
    let (down, up, latency) = match &st.speed {
        SpeedPhase::Done { report, .. } => (report.down_mbps, report.up_mbps, report.latency_ms),
        _ => (None, None, None),
    };
    let error = match &st.speed {
        SpeedPhase::Failed(e) => Some(why(e)),
        _ => None,
    };
    let runner = match (st.speed_where, sim.real.is_some()) {
        (2, _) | (0, false) => tr("This computer"),
        (_, true) => st.title().to_string(),
        _ => tr("Router"),
    };
    let shown = hero::Shown { stops: &hero::WAN_STOPS, run, down, up, latency, jitter: None, trace: &st.speed_trace, error, missing: None, ready: true, stoppable: false, target: "speed.cloudflare.com" };
    if hero::show(ui, &shown) == Some(hero::Press::Start) { st.speed_start = true; }
    if running { ui.ctx().request_repaint(); }
    hero::route(ui, (Icon::Globe, &tr("Internet"), &internet_address(sim, st)), (Icon::Disk, "speed.cloudflare.com", &runner), false);
    ui.add_space(14.0);
    if let SpeedPhase::Done { place, report } = &st.speed {
        ui.label(rt(match place { Some(n) => trf("Measured on the router {}", &[n]), None => tr("Measured from this computer") }, 13.0, p.ink2));
        if let Some(e) = &report.problem { ui.label(rt(trf("Not everything could be measured: {}", &[e]), 12.5, p.ink3)); }
    }
    if let Some(e) = &st.speed_note { ui.label(rt(trf("The router could not run the test: {}", &[&tr(e)]), 12.5, p.ink3)); }
    let other = !st.sample && matches!(st.rt, Some((Some(_), _)));
    muted(ui, match (st.speed_where, sim.real.is_some()) {
        (0, _) if other => "The connected router cannot run the test, so this computer does.",
        (1, _) if other => "The connected router cannot run the test.",
        (0, true) => "Runs on the router. If the router cannot do it, this computer does.",
        (0, false) => "No router is connected, so this computer runs the test.",
        (1, _) => "Runs on the router itself, so your Wi-Fi does not slow it down.",
        _ => "Runs from this computer, over your Wi-Fi or cable.",
    });
    muted(ui, "Contacts speed.cloudflare.com and uses the full line for about 15 seconds.");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_values_and_the_dial() {
        assert_eq!((num(None), num(Some(3.24)), num(Some(431.6))), ("–".into(), "3.2".into(), "432".into()));
        let at = |v| hero::share(v, &hero::WAN_STOPS);
        assert_eq!((at(0.0), at(5.0), at(1000.0), at(20_000.0)), (0.0, 0.125, 1.0, 1.0));
        assert_eq!(at(75.0), 3.5 / 8.0);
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
