//! The speed chart of a connected router.

use crate::connect::worker::{Live, HISTORY};
use crate::theme::pal;
use egui::{pos2, vec2, Rect, Sense, Ui};

pub(super) fn chart(ui: &mut Ui, live: &Live, height: f32) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let top = live.hist.iter().flat_map(|(u, d)| [*u, *d]).flatten().fold(1.0f32, f32::max);
    let (mid, half) = (r.center().y, r.height() / 2.0);
    let painter = ui.painter();
    painter.line_segment([pos2(r.left(), mid), pos2(r.right(), mid)], egui::Stroke::new(1.0_f32, p.hairline));
    let step = r.width() / HISTORY as f32;
    // newest on the right; a missing measurement leaves a gap
    for (age, (up, down)) in live.hist.iter().rev().enumerate() {
        let x = r.right() - step * (age as f32 + 0.5);
        if let Some(u) = up {
            painter.rect_filled(Rect::from_min_max(pos2(x - 1.0, mid - half * (u / top)), pos2(x + 1.0, mid)), 0.0, p.up);
        }
        if let Some(d) = down {
            painter.rect_filled(Rect::from_min_max(pos2(x - 1.0, mid), pos2(x + 1.0, mid + half * (d / top))), 0.0, p.down);
        }
    }
}
