use super::body;
use crate::theme::pal;
use crate::widgets::*;
use crate::sim::*;
use crate::State;
use egui::{vec2, Align, Layout, Ui};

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
        let mut action: Option<(usize, &str)> = None;
        for i in 0..sim.containers.len() {
            let c = &sim.containers[i];
            if !q.is_empty() && !c.name.contains(&q) { continue; }
            let sel = st.dk_sel == i;
            let resp = card(ui, |ui| {
                ui.horizontal(|ui| {
                    dot(ui, if c.running { p.ok } else { p.offline });
                    ui.vertical(|ui| {
                        ui.label(rt(c.name, 14.0, p.ink).strong());
                        muted(ui, c.image);
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if c.running {
                            if button(ui, "Stop", false).clicked() { action = Some((i, "stop")); }
                            if button(ui, "Restart", false).clicked() { action = Some((i, "restart")); }
                        } else if button(ui, "Start", true).clicked() { action = Some((i, "start")); }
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
            if ui.interact(resp_rect(ui), ui.scope_id().with(("dk", i)), egui::Sense::hover()).clicked() { st.dk_sel = i; }
            let _ = resp;
        }
        if let Some((i, a)) = action {
            let name = sim.containers[i].name;
            match a {
                "stop" => sim.containers[i].running = false,
                _ => sim.containers[i].running = true,
            }
            st.cmds.push(crate::openwrt::Cmd::Docker { name: name.to_string(), action: a.to_string() });
            st.notify_toast(now, crate::i18n::trf("{}: {} done", &[name, a]));
        }
        let _ = vec2(0.0, 0.0);
    });
}

fn resp_rect(ui: &Ui) -> egui::Rect { egui::Rect::from_min_size(ui.cursor().min, vec2(0.0, 0.0)) }
