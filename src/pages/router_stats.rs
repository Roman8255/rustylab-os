//! What the agent measures: processor, connections, storage, latency and the last day.
//! A value that was not measured is left out, never shown as zero.

use crate::i18n::{tr, trf};
use crate::openwrt::{History, Metrics, Snapshot};
use crate::theme::pal;
use crate::widgets::*;
use egui::{vec2, Layout, Rect, Sense, Ui};

pub(super) const DAY: u64 = 86_400;

pub(super) fn rows(ui: &mut Ui, snap: Option<&Snapshot>) {
    if let Some(s) = snap {
        machine(ui, &s.metrics);
    }
}

/// Processor, connections and storage.
pub(super) fn machine(ui: &mut Ui, m: &Metrics) {
    if let Some(cpu) = m.cpu {
        kv(ui, "CPU", raw_val(ui, format!("{cpu:.0}%")));
    }
    if let Some((now, max)) = m.connections {
        kv(ui, "Connections", raw_val(ui, format!("{now} / {max}")));
    }
    if let Some((all, free)) = m.disk.filter(|d| d.0 > 0) {
        let used = all.saturating_sub(free) as f64 / all as f64 * 100.0;
        kv(ui, "Storage", raw_val(ui, format!("{used:.0}% / {}", super::router::size(Some(all)))));
    }
}

/// One dot per host, like the sample page, with the host's name under it.
pub(super) fn latency(ui: &mut Ui, snap: Option<&Snapshot>) {
    let Some(m) = snap.map(|s| &s.metrics) else { return };
    if m.pings.is_empty() {
        return;
    }
    let p = pal(ui);
    ui.add_space(8.0);
    ui.label(rt("Latency", 13.0, p.ink2));
    for row in m.pings.chunks(3) {
        ui.columns(row.len().max(2), |cols| {
            for (ui, ping) in cols.iter_mut().zip(row) {
                ui.vertical_centered(|ui| {
                    let color = match ping.ms {
                        Some(ms) if ms < 50.0 => p.ok,
                        Some(_) => p.warn,
                        None => p.bad,
                    };
                    let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 6.0, color);
                    ui.painter().circle_filled(r.center(), 2.4, p.canvas);
                    let text = ping.ms.map_or_else(|| tr("no answer"), |ms| format!("{ms:.1} ms"));
                    ui.label(raw(fit(ui, &text, 12.0, ui.available_width()), 12.0, color));
                    ui.label(raw(fit(ui, &ping.host, 11.0, ui.available_width()), 11.0, p.ink3));
                });
            }
        });
    }
}

/// The last day, summed up.
#[derive(Debug, PartialEq)]
pub(super) struct Day {
    /// Bytes both ways, and the seconds they were counted over.
    pub bytes: u64,
    pub counted_s: u64,
    /// Steps in which the line was up, and steps in which its state is known.
    pub up: u64,
    pub known: u64,
    pub known_s: u64,
    pub reconnects: u64,
    /// One per hour, oldest first: all up, something down, or not known.
    pub hours: [Option<bool>; 24],
}

pub(super) fn day(h: &History) -> Day {
    let mut d = Day { bytes: 0, counted_s: 0, up: 0, known: 0, known_s: 0, reconnects: 0, hours: [None; 24] };
    let mut before = None;
    for s in h.steps.iter().filter(|s| s.age_s < DAY) {
        if let (Some(rx), Some(tx)) = (s.rx, s.tx) {
            d.bytes += rx + tx;
            d.counted_s += u64::from(h.step_s);
        }
        let Some(up) = s.up else { continue };
        d.known += 1;
        d.known_s += u64::from(h.step_s);
        d.up += u64::from(up);
        d.reconnects += u64::from(up && before == Some(false));
        before = Some(up);
        let hour = &mut d.hours[23 - (s.age_s / 3600) as usize];
        *hour = Some(up && hour.unwrap_or(true));
    }
    d
}

/// Whether what was counted makes a whole day; one step may still be missing.
fn whole(counted_s: u64, step_s: u32) -> bool {
    counted_s + u64::from(step_s) >= DAY
}

/// `3 h 20 min`
pub(super) fn span(seconds: u64) -> String {
    let (h, m) = (seconds / 3600, seconds / 60 % 60);
    match (h, m) {
        (0, _) => trf("{} min", &[&m.to_string()]),
        (_, 0) => trf("{} h", &[&h.to_string()]),
        _ => trf("{} h {} min", &[&h.to_string(), &m.to_string()]),
    }
}

/// The share of the measured time the line was up, cut (not rounded) to two places, so that
/// an outage never reads as 100%.
fn share(up: u64, known: u64) -> String {
    let v = up * 10_000 / known;
    format!("{}.{:02}%", v / 100, v % 100)
}

/// The traffic of the day next to the title of the chart.
pub(super) fn total(ui: &mut Ui, snap: Option<&Snapshot>) {
    let Some(h) = snap.and_then(|s| s.history.as_ref()) else { return };
    let d = day(h);
    if d.counted_s == 0 {
        return;
    }
    let p = pal(ui);
    let label = if whole(d.counted_s, h.step_s) { tr("24-hour total") } else { trf("Total over {}", &[&span(d.counted_s)]) };
    ui.label(raw(label, 13.0, p.ink2));
    ui.label(raw(super::router::size(Some(d.bytes)), 13.0, p.ink).strong());
    ui.add_space(8.0);
}

/// Traffic and line health of the day.
pub(super) fn internet(ui: &mut Ui, snap: Option<&Snapshot>) {
    let Some(h) = snap.and_then(|s| s.history.as_ref()) else { return };
    let p = pal(ui);
    let d = day(h);
    if d.counted_s > 0 {
        let size = super::router::size(Some(d.bytes));
        if whole(d.counted_s, h.step_s) {
            kv(ui, "24-hour traffic", raw_val(ui, size));
        } else {
            kv(ui, "Traffic so far", raw_val(ui, trf("{} over {}", &[&size, &span(d.counted_s)])));
        }
    }
    if d.known == 0 {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        let label = if whole(d.known_s, h.step_s) { tr("24h line health ") } else { trf("Line health over {}", &[&span(d.known_s)]) };
        ui.label(raw(label, 12.0, p.ink2));
        ui.label(raw(share(d.up, d.known), 12.0, if d.up == d.known { p.ok } else { p.warn }));
    });
    ui.with_layout(Layout::top_down(egui::Align::Max), |ui| muted(ui, &trf("Link drops: {}", &[&d.reconnects.to_string()])));
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    let w = (r.width() - 3.0 * 23.0) / 24.0;
    for (i, hour) in d.hours.iter().enumerate() {
        let color = match hour {
            Some(true) => p.ok,
            Some(false) => p.warn,
            None => p.track,
        };
        ui.painter().rect_filled(Rect::from_min_size(egui::pos2(r.left() + i as f32 * (w + 3.0), r.top()), vec2(w, 6.0)), 1.5, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openwrt::Step;

    fn step(age_s: u64, up: Option<bool>, bytes: Option<u64>) -> Step {
        Step { age_s, rx: bytes, tx: bytes, up }
    }

    #[test]
    fn a_day_counts_only_what_was_measured() {
        // oldest first: up, down, not known, up again; one step older than a day
        let steps = vec![step(DAY + 600, Some(false), Some(1000)), step(7200, Some(true), Some(10)), step(3600, Some(false), None), step(1800, None, Some(5)), step(0, Some(true), Some(1))];
        let d = day(&History { step_s: 600, steps });
        assert_eq!((d.bytes, d.counted_s, d.up, d.known, d.reconnects), (32, 1800, 2, 3, 1));
        assert_eq!((d.hours[21], d.hours[22], d.hours[23], d.hours[0]), (Some(true), Some(false), Some(true), None));
        assert!(!whole(d.counted_s, 600) && whole(DAY - 600, 600));
        assert_eq!(share(99_999, 100_000), "99.99%");
    }
}
