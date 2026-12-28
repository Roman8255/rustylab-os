use super::body;
use crate::sim::*;
use crate::theme::pal;
use crate::widgets::*;
use crate::State;
use egui::{Align, Layout, Ui};

const ZONES: [&str; 4] = ["Internal", "IoT", "Guest", "Internet"];

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State, tab: usize) {
    let p = pal(ui);
    let now = ui.ctx().input(|i| i.time);
    body(ui, |ui| match tab {
        0 => {
            ui.label(rt("Zone matrix", 18.0, p.ink).strong());
            muted(ui, "Rows are the source zone, columns the destination. Click a cell to allow or block.");
            ui.add_space(12.0);
            egui::Grid::new("zones").num_columns(5).spacing([10.0, 10.0]).min_col_width(110.0).show(ui, |ui| {
                ui.label("");
                for z in ZONES { ui.label(rt(z, 12.5, p.ink3)); }
                ui.end_row();
                for (r, z) in ZONES.iter().enumerate() {
                    ui.label(rt(*z, 13.0, p.ink).strong());
                    for c in 0..4 {
                        let ok = st.zone[r][c];
                        let (txt, fg, bg) = if r == c { ("Same zone", p.ink3, p.subtle) } else if ok { ("Allow", p.ok, p.ok_soft) } else { ("Block", p.bad, p.bad_soft) };
                        let btn = egui::Button::new(rt(txt, 12.5, fg).strong()).fill(bg).stroke(egui::Stroke::NONE).min_size(egui::vec2(100.0, 34.0));
                        if ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && r != c {
                            st.zone[r][c] = !ok;
                            st.notify_toast(now, format!("{} → {}: {}", z, ZONES[c], if !ok { "allowed" } else { "blocked" }));
                        }
                    }
                    ui.end_row();
                }
            });
        }
        1 => {
            ui.label(rt("Policy table", 18.0, p.ink).strong());
            ui.add_space(10.0);
            egui::Grid::new("pol").num_columns(4).min_col_width(150.0).spacing([20.0, 10.0]).show(ui, |ui| {
                for h in ["Rule", "Applies to", "Action", "Status"] { th(ui, h); }
                ui.end_row();
                let rows = [("Block IoT → Internal", "IoT zone", "Drop", true), ("Allow DNS to gateway", "All zones", "Accept", true), ("Guest isolation", "Guest zone", "Drop", true), ("Camera uploads only", "Cameras", "Limit", true), ("Kids bedtime", "Kids Tablet", "Schedule", false), ("Block ads / trackers", "All zones", "DNS filter", true)];
                for (n, a, ac, on) in rows {
                    ui.label(rt(n, 13.0, p.ink).strong());
                    ui.label(rt(a, 13.0, p.ink2));
                    ui.label(rt(ac, 13.0, p.ink2));
                    if on { badge(ui, "Active", p.ok, p.ok_soft) } else { badge(ui, "Off", p.ink3, p.subtle) }
                    ui.end_row();
                }
            });
        }
        _ => {
            ui.label(rt("Device speed limits", 18.0, p.ink).strong());
            ui.add_space(10.0);
            for i in 0..sim.devices.len().min(8) {
                ui.horizontal(|ui| {
                    ui.set_min_height(34.0);
                    ui.add_sized([200.0, 20.0], egui::Label::new(rt(sim.devices[i].name, 13.0, p.ink).strong()));
                    let lim = sim.devices[i].limit;
                    for (l, v) in [("None", None), ("100 Mbps", Some(100u32)), ("20 Mbps", Some(20))] {
                        if ui.add(egui::Button::new(rt(l, 12.5, if lim == v { egui::Color32::WHITE } else { p.ink2 })).fill(if lim == v { p.blue } else { p.subtle })).clicked() {
                            sim.devices[i].limit = v;
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut paused = sim.devices[i].paused;
                        if crate::widgets_controls::checkbox(ui, &mut paused, "Paused").changed() {
                            sim.devices[i].paused = paused;
                            let mac = sim.devices[i].mac.clone();
                            st.cmds.push(crate::openwrt::Cmd::Pause { mac, pause: paused });
                        }
                    });
                });
                hline(ui);
            }
        }
    });
}
