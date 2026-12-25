use super::body;
use crate::sim::*;
use crate::theme::pal;
use crate::widgets::*;
use crate::State;
use egui::{Align, Layout, Ui};

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State, tab: usize) {
    let p = pal(ui);
    let t = sim.time;
    let now = ui.ctx().input(|i| i.time);
    body(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(rt("Proxy mode", 13.0, p.ink2));
            let mut m = sim.proxy_mode;
            if seg(ui, &mut m, &["Global", "Rule", "Direct"], false) && m != sim.proxy_mode {
                sim.proxy_mode = m;
                st.notify_toast(now, crate::i18n::trf("Proxy mode set to {}", &[&crate::i18n::tr(["Global", "Rule", "Direct"][m])]));
            }
        });
        ui.add_space(14.0);
        match tab {
            0 => {
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        title(ui, "Proxy throughput");
                        let (u, d) = sim.proxy(t);
                        arrow_text(ui, u, d, 13.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| { muted(ui, "Only traffic attributed to proxy connections"); });
                    });
                    ui.add_space(6.0);
                    mirror_chart(ui, sim, |s, t| s.proxy(t), 140.0, true);
                });
                ui.add_space(14.0);
                title(ui, "Traffic by region (24h)");
                ui.add_space(8.0);
                let regions = [("Direct", 61.5, p.ink3), ("Austria", 18.0, p.blue), ("Germany", 9.2, p.ok), ("Netherlands", 6.4, p.warn), ("Other", 4.9, p.offline)];
                for (n, v, c) in regions {
                    ui.horizontal(|ui| {
                        ui.add_sized([110.0, 18.0], egui::Label::new(rt(n, 13.0, p.ink)));
                        ui.add_sized([60.0, 18.0], egui::Label::new(rt(format!("{v:.1}%"), 13.0, p.ink2)));
                        progress(ui, v / 70.0, c, 8.0);
                    });
                }
            }
            1 => {
                for gi in 0..sim.groups.len() {
                    let g = &mut sim.groups[gi];
                    card(ui, |ui| {
                        ui.horizontal(|ui| {
                            title(ui, g.name);
                            badge(ui, g.kind, p.ink2, p.subtle);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| { muted(ui, &crate::i18n::trf("{} nodes", &[&g.nodes.len().to_string()])); });
                        });
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            for (ni, n) in g.nodes.iter().enumerate() {
                                let on = g.sel == ni;
                                let ms = g.latency[ni] as f32 * (0.9 + 0.2 * hash(t as u64 / 5 + ni as u64));
                                let label = format!("{n}  ·  {ms:.0} ms");
                                if g.kind == "Selector" {
                                    if button(ui, &label, on).clicked() { g.sel = ni; st.notify_toast(now, format!("{} → {}", g.name, n)); }
                                } else {
                                    ui.label(rt(label, 13.0, if on { p.blue } else { p.ink2 }));
                                }
                            }
                        });
                    });
                    ui.add_space(10.0);
                }
                muted(ui, "Only Selector groups can be switched by hand.");
            }
            _ => {
                ui.add(egui::TextEdit::singleline(&mut st.conn_query).hint_text(crate::i18n::tr("Filter connections")).desired_width(260.0));
                ui.add_space(8.0);
                let q = st.conn_query.to_lowercase();
                egui::Grid::new("conns").num_columns(5).min_col_width(120.0).spacing([20.0, 8.0]).show(ui, |ui| {
                    for h in ["Host", "Device", "Rule", "Chain", "Rate"] { th(ui, h); }
                    ui.end_row();
                    for c in &sim.conns {
                        if !q.is_empty() && !(c.host.contains(&q) || c.device.to_lowercase().contains(&q) || c.app.to_lowercase().contains(&q)) { continue; }
                        let f = 0.6 + hash(t as u64 + c.host.len() as u64) * 0.8;
                        ui.label(rt(c.host, 13.0, p.ink).strong());
                        ui.label(rt(c.device, 13.0, p.ink2));
                        ui.label(rt(c.rule, 12.5, p.ink3));
                        ui.label(rt(c.chain, 12.5, if c.chain == "DIRECT" { p.ink2 } else { p.blue }));
                        ui.horizontal(|ui| { rl(ui, format!("↑ {}", fmt_rate(c.up * f)), 12.5, p.up); rl(ui, format!("↓ {}", fmt_rate(c.down * f)), 12.5, p.down); });
                        ui.end_row();
                    }
                });
            }
        }
    });
}
