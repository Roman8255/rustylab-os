//! divided rows, a two-column list of facts, a tag and the icons of the side list.

use crate::icons::{self, Icon};
use crate::theme::{self, fs, pal};
use crate::widgets::*;
use egui::{pos2, vec2, Align, Color32, CornerRadius, FontId, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, Ui};

/// The widest a section gets.
pub const WIDTH: f32 = 1096.0;

/// A box with a head (title, quiet note, `right` from the right edge) over its rows.
pub fn panel(ui: &mut Ui, title: &str, note: &str, right: impl FnOnce(&mut Ui), body: impl FnOnce(&mut Ui)) {
    let p = pal(ui);
    Frame::new().fill(p.surface).stroke(Stroke::new(1.0, p.hairline)).corner_radius(CornerRadius::same(theme::r::PANEL)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        Frame::new().inner_margin(Margin::symmetric(16, 10)).show(ui, |ui| {
            let size = vec2(ui.available_width(), 32.0);
            ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                ui.set_min_size(size);
                right(ui);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(rt(title, 14.0, p.ink).strong());
                    if !note.is_empty() {
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(raw(note, 12.0, p.ink3)).truncate());
                    }
                });
            });
        });
        body(ui);
    });
}

/// Free content of a panel, under its own line.
pub fn pad(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    hline(ui);
    Frame::new().inner_margin(Margin::symmetric(16, 12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        add(ui);
    });
}

/// One row of a panel: `left` is one or two lines, `end` is laid out from the right edge.
pub fn entry(ui: &mut Ui, height: f32, left: impl FnOnce(&mut Ui), end: impl FnOnce(&mut Ui)) {
    hline(ui);
    // how high the lines were a frame ago, to set them in the middle of the row
    let id = ui.next_auto_id().with("entry");
    let last: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(height);
    Frame::new().inner_margin(Margin::symmetric(16, 0)).show(ui, |ui| {
        let size = vec2(ui.available_width(), height);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            ui.set_min_size(size);
            ui.spacing_mut().item_spacing.x = 8.0;
            end(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    // lines with a dot or a chip stay as close as plain ones
                    ui.spacing_mut().interact_size.y = 16.0;
                    ui.add_space(((height - last) / 2.0).max(0.0));
                    let used = ui.scope(left).response.rect.height();
                    if (used - last).abs() > 0.5 {
                        ui.data_mut(|d| d.insert_temp(id, used));
                        ui.ctx().request_repaint();
                    }
                });
            });
        });
    });
}

/// A line of a row, cut when the row is narrow.
pub fn line(ui: &mut Ui, text: RichText) {
    ui.add(egui::Label::new(text).truncate());
}

pub fn mono(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    raw(s, size, color).monospace()
}

/// A small grey chip with a value from the router: a protocol, a schedule.
pub fn tag(ui: &mut Ui, s: &str) {
    let p = pal(ui);
    painted(ui, s.into(), FontId::monospace(fs::XS), p.ink2, p.subtle);
}

/// Like `widgets::badge`, but as high as its text in a row of any height.
pub fn chip(ui: &mut Ui, s: &str, fg: Color32, bg: Color32) {
    painted(ui, crate::i18n::tr(s), FontId::proportional(fs::XS), fg, bg);
}

fn painted(ui: &mut Ui, text: String, font: FontId, fg: Color32, bg: Color32) {
    let galley = ui.painter().layout_no_wrap(text.clone(), font, fg);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + vec2(12.0, 5.0), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &text));
    ui.painter().rect_filled(rect, f32::from(theme::r::XS), bg);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, fg);
}

/// Facts in two columns, one on a narrow page: (label, value).
pub fn facts(ui: &mut Ui, items: &[(&str, RichText)]) {
    let columns = if ui.available_width() > 640.0 { 2.min(items.len().max(1)) } else { 1 };
    let gap = 32.0;
    let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
    for row in items.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (label, value) in row {
                ui.allocate_ui_with_layout(vec2(width, 24.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(width);
                    kv(ui, label, value.clone());
                });
            }
        });
    }
}

/// The picture of a section in the side list, `at` its place in the addresses.
pub fn section_icon(painter: &egui::Painter, at: usize, rect: Rect, color: Color32) {
    let ready = match at {
        13 => Icon::Home,
        0 => Icon::Gear,
        1 => Icon::Shield,
        2 => Icon::Globe,
        3 => Icon::Topology,
        4 => Icon::Menu,
        12 => Icon::Shield,
        8 => Icon::Traffic,
        9 => Icon::Clock,
        11 => Icon::Disk,
        _ => return drawn(painter, at, rect, color),
    };
    icons::draw(painter, ready, rect, color);
}

/// The ones `icons` does not have: forwarding, exposure, VPN, AI.
fn drawn(painter: &egui::Painter, at: usize, rect: Rect, color: Color32) {
    let c = rect.center();
    let u = rect.width() / 20.0;
    let s = Stroke::new(1.5 * u.max(0.8), color);
    let q = |x: f32, y: f32| pos2(c.x + x * u, c.y + y * u);
    let path = |points: &[(f32, f32)]| {
        painter.add(egui::Shape::line(points.iter().map(|(x, y)| q(*x, *y)).collect(), s));
    };
    match at {
        5 => {
            path(&[(-6.0, 6.0), (6.0, -6.0)]);
            path(&[(-3.0, -6.0), (6.0, -6.0), (6.0, 3.0)]);
        }
        6 => {
            path(&[(-6.0, -1.0), (6.0, -1.0), (6.0, 7.0), (-6.0, 7.0), (-6.0, -1.0)]);
            path(&[(-3.5, -1.0), (-3.5, -5.0), (-1.5, -7.0), (1.5, -7.0), (3.5, -5.0), (3.5, -1.0)]);
        }
        7 => {
            painter.circle_stroke(q(3.0, -3.0), 4.0 * u, s);
            path(&[(0.0, 0.0), (-7.0, 7.0)]);
            path(&[(-4.5, 4.5), (-2.0, 7.0)]);
        }
        _ => {
            path(&[(-4.0, -5.0), (-9.0, 0.0), (-4.0, 5.0)]);
            path(&[(4.0, -5.0), (9.0, 0.0), (4.0, 5.0)]);
            path(&[(2.0, -7.0), (-2.0, 7.0)]);
        }
    }
}
