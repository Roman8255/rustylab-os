use super::body;
use crate::theme::pal;
use crate::widgets::*;
use crate::sim::*;
use crate::State;
use egui::{Align, Layout, Ui};

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    let now = ui.ctx().input(|i| i.time);
    let t = sim.time;
    body(ui, |ui| {
        let running = sim.containers.iter().filter(|c| c.running).count();
        ui.horizontal(|ui| {
            ui.label(rt(crate::i18n::trf("{} / {} running", &[&running.to_string(), &sim.containers.len().to_string()]), 18.0, p.ink).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(egui::TextEdit::singleline(&mut st.docker_filter).hint_text(crate::i18n::tr("Filter containers")).desired_width(220.0));
            });
        });
        ui.add_space(12.0);
        let q = st.docker_filter.to_lowercase();
        let mut action: Option<(usize, &str, &str)> = None;
        for i in 0..sim.containers.len() {
            let c = &sim.containers[i];
            if !q.is_empty() && !c.name.contains(&q) { continue; }
            let sel = st.dk_sel == i;
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    dot(ui, if c.running { p.ok } else { p.offline });
                    ui.vertical(|ui| {
                        ui.label(raw(c.name, 14.0, p.ink).strong());
                        ui.label(raw(c.image, 12.0, p.ink3));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if c.running {
                            if button(ui, "Stop", false).clicked() { action = Some((i, "Stop", "stop")); }
                            if button(ui, "Restart", false).clicked() { action = Some((i, "Restart", "restart")); }
                        } else if button(ui, "Start", true).clicked() { action = Some((i, "Start", "start")); }
                        if link(ui, if sel { "Hide logs" } else { "Show logs" }).clicked() {
                            st.dk_sel = if sel { usize::MAX } else { i };
                        }
                        ui.add_space(12.0);
                        ui.vertical(|ui| {
                            if c.live {
                                ui.label(rt(c.uptime, 12.5, p.ink2));
                                ui.label(rt(if c.port.is_empty() { "No published port".to_string() } else { crate::i18n::trf("Port {}", &[c.port]) }, 12.0, p.ink3));
                            } else {
                                ui.label(rt(if c.running { format!("{:.1}% CPU · {} MB", c.cpu * (0.8 + 0.4 * hash(t as u64 + i as u64)), c.mem) } else { "Stopped".into() }, 12.5, p.ink2));
                                ui.label(rt(format!("Port {} · up {}", c.port, if c.running { c.uptime } else { "—" }), 12.0, p.ink3));
                            }
                        });
                    });
                });
                if sel {
                    ui.add_space(8.0);
                    hline(ui);
                    ui.add_space(6.0);
                    ui.label(rt("Recent logs", 12.0, p.ink3));
                    for k in 0..4 {
                        ui.label(rt(format!("[{}] {} · request handled in {} ms", sim.clock(-(k as f64) * 37.0), c.name, 4 + (hash(i as u64 * 9 + k) * 40.0) as u32), 12.0, p.ink2).monospace());
                    }
                }
            });
            ui.add_space(8.0);
        }
        if let Some((i, label, a)) = action {
            let name = sim.containers[i].name;
            match a {
                "stop" => sim.containers[i].running = false,
                _ => sim.containers[i].running = true,
            }
            st.cmds.push(crate::openwrt::Cmd::Docker { name: name.to_string(), action: a.to_string() });
            st.notify_toast(now, crate::i18n::trf("{}: {} done", &[name, &crate::i18n::tr(label)]));
        }
    });
}
