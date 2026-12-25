use super::body;
use crate::sim::*;
use crate::theme::pal;
use crate::widgets::*;
use crate::State;
use egui::{Align, Layout, Ui};

pub fn show(ui: &mut Ui, sim: &mut Sim, _st: &mut State, tab: usize) {
    let p = pal(ui);
    let t = sim.time;
    body(ui, |ui| {
        if tab == 0 {
            ui.label(rt("Physical ports", 18.0, p.ink).strong());
            ui.add_space(8.0);
            egui::Grid::new("ports").num_columns(5).min_col_width(130.0).spacing([20.0, 8.0]).show(ui, |ui| {
                for h in ["Port", "Link", "Negotiated", "Live rate", "Peer"] { th(ui, h); }
                ui.end_row();
                let peers = ["Living Room AP", "Bedroom AP", "Studio Mac Studio", "Living Room TV", "NAS Backup", "WAN uplink"];
                for (i, peer) in peers.iter().enumerate() {
                    ui.label(rt(if i == 5 { "ETH0 (WAN)".to_string() } else { format!("ETH{}", i + 1) }, 13.0, p.ink).strong());
                    ui.horizontal(|ui| { dot(ui, p.ok); ui.label(rt("Up", 13.0, p.ok)); });
                    ui.label(rt(if i < 3 || i == 4 { "2.5 Gbps" } else { "1 Gbps" }, 13.0, p.ink2));
                    let (u, d) = if i == 5 { sim.wan(t) } else { (sim.wan(t + i as f64).0 * 0.2, sim.wan(t + i as f64).1 * 0.3) };
                    ui.horizontal(|ui| { rl(ui, format!("↑ {}", fmt_rate(u)), 12.5, p.up); rl(ui, format!("↓ {}", fmt_rate(d)), 12.5, p.down); });
                    ui.label(rt(*peer, 13.0, p.ink2));
                    ui.end_row();
                }
            });
            ui.add_space(20.0);
            ui.horizontal_top(|ui| {
                let w = (ui.available_width() - 16.0) / 2.0;
                ui.vertical(|ui| {
                    ui.set_width(w);
                    card(ui, |ui| {
                        ui.horizontal(|ui| { title(ui, "CPU temperature"); ui.with_layout(Layout::right_to_left(Align::Center), |ui| { ui.label(rt(format!("{:.0}°C", sim.temp(t)), 14.0, p.ink).strong()); }); });
                        ui.add_space(6.0);
                        let v: Vec<f32> = (0..90).map(|k| sim.temp(t - (89 - k) as f64 * 5.0)).collect();
                        line_chart(ui, &v, 34.0, 52.0, 110.0, p.warn);
                    });
                });
                ui.vertical(|ui| {
                    ui.set_width(w);
                    card(ui, |ui| {
                        ui.horizontal(|ui| { title(ui, "CPU load"); ui.with_layout(Layout::right_to_left(Align::Center), |ui| { ui.label(rt(format!("{:.1}%", sim.cpu(t)), 14.0, p.ink).strong()); }); });
                        ui.add_space(6.0);
                        let v: Vec<f32> = (0..90).map(|k| sim.cpu(t - (89 - k) as f64 * 5.0)).collect();
                        line_chart(ui, &v, 0.0, 30.0, 110.0, p.blue);
                    });
                });
            });
            ui.add_space(16.0);
            card(ui, |ui| {
                title(ui, "Specifications");
                ui.add_space(4.0);
                kv(ui, "Processor", val(ui, "4-core low-power x86, 3.6 GHz boost"));
                kv(ui, "Memory", val(ui, "16 GB DDR5 · 27% used"));
                kv(ui, "Storage", val(ui, "NVMe 1 TB · SATA 2 TB"));
                kv(ui, "Network", val(ui, "6 × 2.5 GbE"));
                kv(ui, "Fan", val(ui, format!("{} rpm (auto)", 1800 + (hash(t as u64 / 3) * 300.0) as u32)));
            });
        } else {
            ui.label(rt("Radios & channels", 18.0, p.ink).strong());
            ui.add_space(10.0);
            for a in &sim.aps {
                card(ui, |ui| {
                    ui.horizontal(|ui| { title(ui, a.name); badge(ui, "Online", p.ok, p.ok_soft); ui.with_layout(Layout::right_to_left(Align::Center), |ui| { muted(ui, a.room); }); });
                    ui.add_space(8.0);
                    for (band, ch, w, util, cl) in [("5 GHz", a.ch5, 160, 24.0, a.clients * 2 / 3), ("2.4 GHz", a.ch24, 20, 48.0, a.clients - a.clients * 2 / 3)] {
                        ui.horizontal(|ui| {
                            ui.add_sized([70.0, 18.0], egui::Label::new(rt(band, 13.0, p.ink).strong()));
                            ui.add_sized([180.0, 18.0], egui::Label::new(rt(format!("CH {ch} / {w} MHz · {}", crate::i18n::trf("{} clients", &[&cl.to_string()])), 13.0, p.ink2)));
                            ui.label(rt(crate::i18n::trf("Utilisation {}%", &[&format!("{util:.0}")]), 12.0, p.ink3));
                            progress(ui, util / 100.0, if util > 40.0 { p.warn } else { p.blue }, 6.0);
                        });
                        ui.add_space(4.0);
                    }
                });
                ui.add_space(10.0);
            }
            let _ = (sim, t);
        }
    });
}
