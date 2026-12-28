//! What the Time machine and the audit log of Settings read, from the router agent's
//! `/api/timeline` and `/api/audit`.

use super::settings_net::look::{entry, line, pad, panel};
use crate::i18n::{tr, trf};
use crate::theme::{fs, pal};
use crate::widgets::*;
use crate::widgets_controls::{empty_state, select};
use crate::State;
use egui::Ui;
use serde_json::{json, Value};
use std::time::Duration;

pub(super) const SPANS: [u64; 4] = [1, 7, 30, 90];
pub(super) const SPAN_NAMES: [&str; 4] = ["Last 24 h", "7 days", "30 days", "90 days"];
/// The same line again within this time is counted, not repeated.
const REPEAT_S: u64 = 600;

#[derive(Default)]
pub struct Events {
    /// The Time machine: chosen kind and span, its device filter, the open row and the row to show.
    pub(super) kind: usize,
    pub(super) span: usize,
    pub(super) query: String,
    pub(super) open: Option<String>,
    pub(super) jump: Option<usize>,
    audit_span: usize,
}

/// The agent's answer, or a line saying why there is none.
pub fn ask_agent(ui: &mut Ui, st: &mut State, path: &str) -> Option<Value> {
    use crate::agent::Reply;
    let why = match st.agent.get(path, Duration::from_secs(10)) {
        Reply::Ready(v) => return Some(v.clone()),
        Reply::Off => "Set the router agent's address in Settings to see this.".to_string(),
        Reply::Loading => "Loading…".to_string(),
        Reply::Failed(e) => super::messages::error(e),
    };
    muted(ui, &why);
    None
}

/// "14:05" for today, "Yesterday 14:05", "3 days ago 14:05"; `ago` in seconds.
pub fn day_and_time(ago: u64) -> String {
    let now = crate::clock::SystemTime::now();
    let at = |d: u64| now.checked_sub(Duration::from_secs(d)).and_then(wall_clock);
    let seconds = |t: &str| t.split(':').fold(0u64, |a, p| a * 60 + p.parse::<u64>().unwrap_or(0));
    let (Some(then), Some(today)) = (at(ago), at(0)) else { return trf("{} h ago", &[&(ago / 3600).to_string()]) };
    let days = (ago.saturating_sub(seconds(&today)) + 86399) / 86400;
    let time = then.get(..5).unwrap_or(&then).to_string();
    match days {
        0 => time,
        1 => format!("{} {time}", tr("Yesterday")),
        n => format!("{} {time}", trf("{} days ago", &[&n.to_string()])),
    }
}

pub(super) struct Row {
    pub(super) ago: u64,
    /// When, on the agent's clock: it names the row while newer ones arrive.
    pub(super) ts: u64,
    pub(super) category: String,
    pub(super) level: String,
    pub(super) text: String,
    pub(super) detail: String,
    pub(super) mac: String,
    pub(super) times: usize,
}

/// Newest first; the same line in quick succession becomes one.
pub(super) fn rows(answer: &Value, category: &str) -> Vec<Row> {
    let now = answer["now"].as_u64().unwrap_or(0);
    let mut out: Vec<Row> = Vec::new();
    for e in answer["entries"].as_array().into_iter().flatten() {
        let word = |k: &str| e[k].as_str().unwrap_or("").to_string();
        if !category.is_empty() && e["category"] != category {
            continue;
        }
        let ago = now.saturating_sub(e["ts"].as_u64().unwrap_or(0));
        let (text, detail) = (word("text"), word("detail"));
        match out.last_mut() {
            Some(r) if r.text == text && r.detail == detail && ago.saturating_sub(r.ago) <= REPEAT_S * r.times as u64 => r.times += 1,
            _ => out.push(Row { ago, ts: e["ts"].as_u64().unwrap_or(0), category: word("category"), level: word("level"), text, detail, mac: word("mac"), times: 1 }),
        }
    }
    out
}

fn list(ui: &mut Ui, rows: &[Row]) {
    let p = pal(ui);
    if rows.is_empty() {
        muted(ui, "No events in this time.");
    }
    for r in rows.iter().take(100) {
        ui.horizontal(|ui| {
            ui.set_min_height(28.0);
            ui.add_sized([120.0, 18.0], egui::Label::new(raw(day_and_time(r.ago), fs::SM, p.ink3)));
            dot(ui, level_color(&p, &r.level));
            ui.label(rt(&r.text, fs::BASE, p.ink));
            if r.times > 1 {
                ui.label(raw(format!("×{}", r.times), fs::SM, p.ink2));
            }
            ui.add(egui::Label::new(raw(&r.detail, fs::SM, p.ink3)).truncate());
        });
        hline(ui);
    }
}

fn sample() -> Value {
    let e = |ago: u64, category: &str, level: &str, text: &str, detail: &str| json!({"ts": 1_000_000 - ago, "category": category, "level": level, "text": text, "detail": detail, "mac": ""});
    json!({"now": 1_000_000, "cut": false, "entries": [
        e(240, "device", "info", "Device got an address", "tablet · 192.0.2.41"),
        e(3900, "operation", "notice", "Device paused", "192.0.2.10"),
        e(9100, "wan", "warn", "Internet link down", ""),
        e(9040, "wan", "notice", "Internet link back", ""),
        e(30000, "address", "info", "Device changed its address", "printer · 192.0.2.12 → 192.0.2.30"),
        e(52000, "autopilot", "notice", "Auto routing switched a group", ""),
        e(80000, "system", "info", "Agent started", ""),
    ]})
}

/// The audit log of Settings, as a panel of two-line rows.
pub fn audit(ui: &mut Ui, st: &mut State) {
    let span = st.events.audit_span;
    let mut picked = span;
    panel(ui, "Audit log", "", |ui| {
        seg(ui, &mut picked, &SPAN_NAMES, false);
    }, |ui| {
        pad(ui, |ui| muted(ui, "What was changed from this console."));
        let path = format!("/api/audit?days={}", SPANS[span.min(3)]);
        let answer = if st.sample {
            sample()
        } else if let crate::agent::Reply::Ready(v) = st.agent.get(&path, Duration::from_secs(10)) {
            v.clone()
        } else {
            // says why there is no answer
            return pad(ui, |ui| {
                ask_agent(ui, st, &path);
            });
        };
        entries(ui, &rows(&answer, if st.sample { "operation" } else { "" }));
    });
    st.events.audit_span = picked;
}

fn entries(ui: &mut Ui, rows: &[Row]) {
    let p = pal(ui);
    if rows.is_empty() {
        pad(ui, |ui| {
            empty_state(ui, crate::icons::Icon::Clock, "No events in this time.", None);
        });
    }
    for r in rows.iter().take(100) {
        entry(ui, 52.0, |ui| {
            ui.horizontal(|ui| {
                dot(ui, level_color(&p, &r.level));
                ui.label(rt(&r.text, fs::BASE, p.ink));
                if r.times > 1 {
                    ui.label(raw(format!("×{}", r.times), fs::SM, p.ink2));
                }
            });
            let under = if r.detail.is_empty() { day_and_time(r.ago) } else { format!("{} / {}", day_and_time(r.ago), r.detail) };
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                line(ui, raw(under, fs::SM, p.ink3));
            });
        }, |_| {});
    }
}

fn level_color(p: &crate::theme::Pal, level: &str) -> egui::Color32 {
    match level {
        "warn" => p.warn,
        "critical" => p.bad,
        "notice" => p.blue,
        _ => p.offline,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_are_counted_and_kinds_filtered() {
        let e = |ts: u64, category: &str, text: &str| json!({"ts": ts, "category": category, "text": text});
        let v = json!({"now": 10_000, "entries": [e(9_990, "operation", "a"), e(9_900, "operation", "a"), e(9_800, "wan", "b"), e(100, "operation", "a")]});
        let all = rows(&v, "");
        assert_eq!(all.iter().map(|r| r.times).collect::<Vec<_>>(), [2, 1, 1]);
        assert_eq!(rows(&v, "wan").len(), 1);
        assert_eq!(rows(&sample(), "").len(), 7);
    }
}
