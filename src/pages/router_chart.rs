//! The speed chart of a connected router.

use crate::clock::SystemTime;
use crate::connect::worker::{Live, HISTORY};
use crate::theme::pal;
use crate::widgets::{chart_marker, chart_tip, wall_clock};
use egui::{pos2, vec2, Align2, FontId, Rect, Sense, Stroke, Ui};
use std::time::Duration;

/// Longer than this between two samples and nobody was measuring: a page left hidden, readings
/// held back. The slowest polls, after errors, are 30 s apart.
const GAP: Duration = Duration::from_secs(45);
/// Empty places drawn for such a pause, whatever its length.
const GAP_SLOTS: usize = 4;

/// The place of every sample counted in bars from the right edge, newest first, and the places of
/// the middles of the pauses.
fn places<'a>(when: impl DoubleEndedIterator<Item = &'a SystemTime>) -> (Vec<usize>, Vec<usize>) {
    let (mut samples, mut pauses) = (Vec::new(), Vec::new());
    let (mut slot, mut newer) = (0, None::<SystemTime>);
    for &t in when.rev() {
        if newer.is_some_and(|n| n.duration_since(t).is_ok_and(|d| d > GAP)) {
            pauses.push(slot + GAP_SLOTS / 2);
            slot += GAP_SLOTS;
        }
        samples.push(slot);
        (slot, newer) = (slot + 1, Some(t));
    }
    (samples, pauses)
}

pub(super) fn chart(ui: &mut Ui, live: &Live, height: f32) {
    let p = pal(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let top = live.hist.iter().flat_map(|(u, d)| [*u, *d]).flatten().fold(1.0f32, f32::max);
    let (mid, half) = (r.center().y, r.height() / 2.0);
    let painter = ui.painter();
    painter.line_segment([pos2(r.left(), mid), pos2(r.right(), mid)], Stroke::new(1.0_f32, p.hairline));
    let step = r.width() / HISTORY as f32;
    let x_of = |slot: usize| r.right() - step * (slot as f32 + 0.5);
    let (samples, pauses) = places(live.when.iter());
    for x in pauses.into_iter().map(x_of).filter(|x| *x > r.left()) {
        painter.add(egui::Shape::dashed_line(&[pos2(x, r.top()), pos2(x, r.bottom())], Stroke::new(1.0_f32, p.hairline), 3.0, 3.0));
    }
    // what fits, as (x, speeds, time), newest first
    let shown: Vec<_> = samples
        .into_iter()
        .zip(live.hist.iter().rev().zip(live.when.iter().rev()))
        .map(|(slot, (rate, when))| (x_of(slot), *rate, *when))
        .take_while(|s| s.0 > r.left())
        .collect();
    // newest on the right; a missing measurement leaves a gap
    for &(x, (up, down), _) in &shown {
        if let Some(u) = up {
            painter.rect_filled(Rect::from_min_max(pos2(x - 1.0, mid - half * (u / top)), pos2(x + 1.0, mid)), 0.0, p.up);
        }
        if let Some(d) = down {
            painter.rect_filled(Rect::from_min_max(pos2(x - 1.0, mid), pos2(x + 1.0, mid + half * (d / top))), 0.0, p.down);
        }
    }

    // times under the chart, on the line where the page writes "Now" at the right; nothing is
    // allocated here so that they share it
    if let Some(&(oldest, ..)) = shown.last() {
        let y = r.bottom() + ui.spacing().item_spacing.y + ui.spacing().interact_size.y / 2.0;
        let span = r.right() - oldest;
        let labels = if span > 270.0 { 3 } else { usize::from(span > 90.0) };
        for k in 0..labels {
            let x = oldest + span * k as f32 / 3.0;
            let Some(s) = shown.iter().min_by(|a, b| (a.0 - x).abs().total_cmp(&(b.0 - x).abs())) else { break };
            let Some(mut time) = wall_clock(s.2) else { break };
            time.truncate(5);
            let align = if x - r.left() < 20.0 { Align2::LEFT_CENTER } else { Align2::CENTER_CENTER };
            painter.text(pos2(x, y), align, time, FontId::proportional(12.0), p.ink3);
        }
    }

    if let Some(at) = resp.hover_pos() {
        let near = shown.iter().min_by(|a, b| (a.0 - at.x).abs().total_cmp(&(b.0 - at.x).abs()));
        // nothing is said over a pause or where there are no samples yet
        if let Some(&(x, (up, down), when)) = near.filter(|s| (s.0 - at.x).abs() <= step.max(3.0)) {
            chart_marker(painter, ui, x, r);
            let secs = SystemTime::now().duration_since(when).unwrap_or_default().as_secs();
            chart_tip(ui, wall_clock(when), secs, up, down);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_pause_takes_a_few_empty_places() {
        let t = SystemTime::now();
        let when: Vec<_> = [0, 2, 32, 3600, 3602].map(|s| t + Duration::from_secs(s)).into();
        assert_eq!(places(when.iter()), (vec![0, 1, 6, 7, 8], vec![4]));
    }
}
