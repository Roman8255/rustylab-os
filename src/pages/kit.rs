//! figures, and the finished state of a page whose service the router does not have.
//! English texts are translated by `rt`; values from the router go in as `value`.
// each page takes what it needs
#![allow(dead_code)]
use crate::icons::{self, Icon};
use crate::theme::{fs, pal};
use crate::widgets::*;
use egui::{vec2, Align, Layout, Sense, Ui};

/// Title of a section with a quiet note beside it; `right` is laid out from the right edge.
pub fn section_head(ui: &mut Ui, title: &str, note: &str, right: impl FnOnce(&mut Ui)) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.set_min_height(32.0);
        ui.label(rt(title, 16.0, p.ink).strong());
        if !note.is_empty() {
            ui.add_space(4.0);
            ui.label(rt(note, 12.0, p.ink3));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), right);
    });
    ui.add_space(8.0);
}

/// Equal cards side by side, fewer in a row when the page is narrow: (label, value, note).
pub fn stat_tiles(ui: &mut Ui, tiles: &[(&str, String, String)]) {
    if tiles.is_empty() {
        return;
    }
    let gap = 12.0;
    let columns = (((ui.available_width() + gap) / (170.0 + gap)) as usize).clamp(1, tiles.len());
    let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
    for row in tiles.chunks(columns) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (label, value, note) in row {
                ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                    card(ui, |ui| {
                        let p = pal(ui);
                        ui.label(rt(*label, 12.0, p.ink3));
                        ui.add(egui::Label::new(raw(value.as_str(), 20.0, p.ink).strong()).truncate());
                        ui.add(egui::Label::new(raw(note.as_str(), 11.0, p.ink3)).truncate());
                    });
                });
            }
        });
        ui.add_space(gap - ui.spacing().item_spacing.y);
    }
}

/// A card saying what is missing and why, for a page whose service the router does not have.
/// `facts` are what the router does tell about it: (label, value).
pub fn unavailable(ui: &mut Ui, icon: Icon, title: &str, why: &str, facts: &[(&str, String)]) {
    card(ui, |ui| {
        let p = pal(ui);
        ui.vertical_centered(|ui| {
            ui.add_space(20.0);
            let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 28.0, p.subtle);
            icons::draw(ui.painter(), icon, r.shrink(15.0), p.ink3);
            ui.add_space(10.0);
            ui.label(rt(title, fs::BASE, p.ink).strong());
            ui.add(egui::Label::new(rt(why, 12.0, p.ink3)).wrap());
            ui.add_space(20.0);
        });
        for (label, value) in facts {
            hline(ui);
            kv(ui, label, raw_val(ui, value.as_str()));
        }
    });
}
