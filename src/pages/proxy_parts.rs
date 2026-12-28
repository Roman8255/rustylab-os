
use super::body;
use crate::theme::{self, pal};
use crate::widgets::*;
use egui::{pos2, vec2, Align, Layout, Sense, Ui, UiBuilder};

/// Below this width the rail goes above the main area.
const WIDE: f32 = 880.0;

/// A rail of its own colour and scroll beside the main area; `draw(ui, true)` fills the rail.
pub(super) fn split(ui: &mut Ui, id: &str, width: f32, mut draw: impl FnMut(&mut Ui, bool)) {
    let p = pal(ui);
    if ui.available_width() < WIDE {
        body(ui, |ui| {
            draw(ui, true);
            ui.add_space(20.0);
            draw(ui, false);
        });
        return;
    }
    egui::Panel::left(egui::Id::unique(id)).exact_size(width).resizable(false).frame(egui::Frame::new().fill(p.surface)).show(ui, |ui| {
        let r = ui.max_rect();
        ui.painter().line_segment([pos2(r.right(), r.top()), pos2(r.right(), r.bottom())], egui::Stroke::new(1.0_f32, p.hairline));
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::same(16)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                draw(ui, true);
            });
        });
    });
    egui::CentralPanel::default().frame(egui::Frame::new().fill(p.canvas)).show(ui, |ui| {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 28, right: 28, top: 20, bottom: 24 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                draw(ui, false);
            });
        });
    });
}

/// A line between two parts of a page.
pub(super) fn part(ui: &mut Ui) {
    ui.add_space(10.0);
    hline(ui);
    ui.add_space(10.0);
}

/// `badge` for a name from outside, which is not translated.
pub(super) fn tag(ui: &mut Ui, text: &str, color: egui::Color32) {
    let fill = pal(ui).subtle;
    egui::Frame::new().fill(fill).corner_radius(egui::CornerRadius::same(theme::r::XS)).inner_margin(egui::Margin::symmetric(6, 2)).show(ui, |ui| {
        ui.label(raw(text, theme::fs::XS, color).strong());
    });
}

/// A column of a table: its name, its share of the width, and whether it holds figures.
pub(super) type Col = (&'static str, f32, bool);

/// The head of a table `all` points wide, as `table_width` told before any sideways scroll. Returns
/// the widths of the columns.
pub(super) fn head(ui: &mut Ui, cols: &[Col], all: f32) -> Vec<f32> {
    let p = pal(ui);
    let weights: f32 = cols.iter().map(|c| c.1).sum();
    let widths: Vec<f32> = cols.iter().map(|c| (all - 24.0) * c.1 / weights).collect();
    let (rect, _) = ui.allocate_exact_size(vec2(all, 28.0), Sense::hover());
    let mut x = rect.left() + 12.0;
    for ((name, _, right), w) in cols.iter().zip(&widths) {
        let text = fit(ui, &crate::i18n::tr(name), theme::fs::XS, w - 10.0);
        let (at, align) = if *right { (x + w - 10.0, egui::Align2::RIGHT_CENTER) } else { (x, egui::Align2::LEFT_CENTER) };
        ui.painter().text(pos2(at, rect.center().y), align, text, egui::FontId::proportional(theme::fs::XS), p.ink3);
        x += w;
    }
    ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], egui::Stroke::new(1.0_f32, p.hairline));
    widths
}

/// A row under `head`; `cell` draws column number `i` from the top. The whole row can be clicked.
pub(super) fn row(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, cols: &[Col], widths: &[f32], height: f32, mut cell: impl FnMut(&mut Ui, usize)) -> egui::Response {
    let p = pal(ui);
    let total: f32 = widths.iter().sum::<f32>() + 24.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, height), Sense::hover());
    let resp = ui.interact(rect, ui.scope_id().with(("row", id)), Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    if resp.hovered() {
        ui.painter().rect_filled(rect, f32::from(theme::r::SM), p.hover);
    }
    let mut x = rect.left() + 12.0;
    for (i, w) in widths.iter().enumerate() {
        let at = egui::Rect::from_min_size(pos2(x, rect.top()), vec2(w - 10.0, rect.height()));
        let align = if cols[i].2 { Align::Max } else { Align::Min };
        let mut child = ui.new_child(UiBuilder::new().id_salt(("cell", i, resp.id)).max_rect(at).layout(Layout::top_down(align)));
        child.set_clip_rect(at.intersect(ui.clip_rect()));
        child.spacing_mut().item_spacing.y = 1.0;
        cell(&mut child, i);
        x += w;
    }
    ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], egui::Stroke::new(1.0_f32, p.hairline.gamma_multiply(0.75)));
    focus_ring(ui, rect, f32::from(theme::r::SM), &resp);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The width of a table that fills what there is, at least `min` points.
pub(super) fn table_width(ui: &Ui, min: f32) -> f32 {
    ui.available_width().max(min)
}

/// Centres `lines` lines of a cell.
pub(super) fn center(ui: &mut Ui, lines: usize) {
    let height = ui.max_rect().height();
    ui.add_space(((height - 17.0 * lines as f32) / 2.0).max(0.0));
}

/// One line of a cell, cut where it does not fit.
pub(super) fn line(ui: &mut Ui, text: &str, size: f32, color: egui::Color32) {
    if text.contains(['↑', '↓']) {
        // the fonts have no arrows, `rl` draws them
        rl(ui, text, size, color);
    } else {
        ui.add(egui::Label::new(raw(text, size, color)).truncate());
    }
}
