use super::body;
use crate::icons::{self, Icon};
use crate::sim::*;
use crate::theme::pal;
use crate::widgets::*;
use crate::State;
use egui::{vec2, Align, Layout, Sense, Ui};

fn entries(path: &[&str]) -> Vec<(&'static str, bool, &'static str)> {
    match path.last().copied() {
        None => vec![("Media", true, "—"), ("Backups", true, "—"), ("Documents", true, "—"), ("Photos", true, "—"), ("readme.txt", false, "2 KB")],
        Some("Media") => vec![("Movies", true, "—"), ("Music", true, "—"), ("holiday-2025.mp4", false, "1.4 GB")],
        Some("Backups") => vec![("nightly-2026-12-24.tar.zst", false, "4.2 GB"), ("nightly-2026-12-23.tar.zst", false, "4.1 GB")],
        Some("Documents") => vec![("taxes", true, "—"), ("manual.pdf", false, "3.8 MB"), ("notes.md", false, "11 KB")],
        Some("Photos") => vec![("2026", true, "—"), ("2025", true, "—")],
        _ => vec![("item-001.bin", false, "12 MB"), ("item-002.bin", false, "48 MB")],
    }
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    let now = ui.ctx().input(|i| i.time);
    let _ = sim;
    body(ui, |ui| {
        ui.label(rt("Disks", 18.0, p.ink).strong());
        ui.add_space(8.0);
        ui.horizontal_top(|ui| {
            let w = (ui.available_width() - 32.0) / 3.0;
            for (n, used, total, temp) in [("NVMe data", 612.0, 1000.0, 41), ("SATA archive", 1380.0, 2000.0, 36), ("Backup USB", 310.0, 500.0, 33)] {
                ui.vertical(|ui| {
                    ui.set_width(w);
                    card(ui, |ui| {
                        ui.horizontal(|ui| { title(ui, n); ui.with_layout(Layout::right_to_left(Align::Center), |ui| { muted(ui, &format!("{temp}°C")); }); });
                        ui.add_space(8.0);
                        progress(ui, used / total, if used / total > 0.8 { p.warn } else { p.blue }, 8.0);
                        ui.add_space(6.0);
                        muted(ui, &format!("{:.0} GB used of {:.0} GB", used, total));
                    });
                });
            }
        });
        ui.add_space(18.0);
        ui.label(rt("Samba shares", 16.0, p.ink).strong());
        ui.add_space(6.0);
        for (n, a, on) in [("media", "read-only", true), ("backups", "read / write", true), ("scratch", "read / write", false)] {
            ui.horizontal(|ui| { ui.set_min_height(28.0); dot(ui, if on { p.ok } else { p.offline }); ui.add_sized([120.0, 18.0], egui::Label::new(rt(n, 13.0, p.ink).strong())); ui.label(rt(a, 13.0, p.ink2)); });
        }
        ui.add_space(18.0);
        ui.label(rt("Files", 16.0, p.ink).strong());
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if link(ui, "/mnt").clicked() { st.dr_path.clear(); }
            let mut cut = None;
            for (k, s) in st.dr_path.iter().enumerate() {
                ui.label(rt("/", 13.0, p.ink3));
                if link(ui, s).clicked() { cut = Some(k + 1); }
            }
            if let Some(k) = cut { st.dr_path.truncate(k); }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Upload", false).clicked() { st.notify_toast(now, "Uploads never overwrite existing files"); }
            });
        });
        ui.add_space(6.0);
        let list = entries(&st.dr_path);
        for (n, folder, size) in list {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
            if resp.hovered() { ui.painter().rect_filled(r, 8.0, p.hover); }
            icons::draw(ui.painter(), if folder { Icon::Folder } else { Icon::File }, egui::Rect::from_center_size(r.left_center() + vec2(18.0, 0.0), vec2(18.0, 18.0)), if folder { p.blue } else { p.ink3 });
            ui.painter().text(r.left_center() + vec2(40.0, 0.0), egui::Align2::LEFT_CENTER, n, egui::FontId::proportional(13.0), p.ink);
            ui.painter().text(r.right_center() - vec2(16.0, 0.0), egui::Align2::RIGHT_CENTER, size, egui::FontId::proportional(12.5), p.ink3);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && folder { st.dr_path.push(n); }
        }
    });
}
