//! The "Connections" tab: which device talks to which host.
use super::stats::export_connections;
use super::{body, cell, device_of, empty_flows, fmt_opt, label_cell, origin, txt, up_down, Source};
use crate::i18n::{tr, trf};
use crate::icons;
use crate::sim::Sim;
use crate::theme::pal;
use crate::traffic::{Flow, Proto, Transport};
use crate::widgets::*;
use crate::State;
use egui::{vec2, Align, Layout, Sense, Ui};

/// Flows listed per device before "Show all".
const FLOWS_SHOWN: usize = 6;

pub(super) fn connections(ui: &mut Ui, sim: &Sim, st: &mut State) {
    let p = pal(ui);
    let kernel = st.traffic.update_flows(sim);
    body(ui, |ui| {
        ui.label(rt("Who talks to whom", 18.0, p.ink).strong());
        origin(ui, st.traffic.source, kernel);
        if st.traffic.source != Source::File && sim.real.as_ref().is_some_and(|r| r.snap.conntrack.is_none()) {
            muted(ui, "The router's connection table could not be read.");
        }
        ui.add_space(10.0);
        if st.traffic.flow_cache.as_ref().is_some_and(|c| !c.devices.is_empty()) {
            export_connections(ui, &mut st.traffic);
            ui.add_space(10.0);
        }
        let t = &mut st.traffic;
        let Some(cache) = t.flow_cache.as_ref().filter(|c| !c.devices.is_empty()) else {
            return empty_flows(ui, st);
        };
        let mut toggle = None;
        let mut details = None;
        let mut stream = None;
        for d in &cache.devices {
            let dev = device_of(sim, t.source, d.ip);
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(dev) = dev {
                        let (r, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
                        icons::device_glyph(ui.painter(), r, dev.kind, ui.visuals().dark_mode);
                        ui.label(txt(dev.name, 14.0, p.ink).strong());
                        ui.label(txt(d.ip.to_string(), 12.0, p.ink3));
                    } else {
                        ui.label(txt(d.ip.to_string(), 14.0, p.ink).strong());
                    }
                    ui.label(txt(trf("{} connections", &[&d.flows.to_string()]), 12.0, p.ink3));
                    if !kernel && t.store.insight().device(d.ip).is_some() && link(ui, "Details").clicked() {
                        details = Some(d.ip);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        rl(ui, format!("↓ {}", fmt_opt(d.down)), 13.0, p.down);
                        rl(ui, format!("↑ {}", fmt_opt(d.up)), 13.0, p.up);
                    });
                });
                hline(ui);
                let all = t.expanded.contains(&d.ip);
                let mine: Vec<&Flow> = cache.flows.iter().filter(|f| f.local == d.ip).collect();
                let w = ui.available_width() - 4.0 * ui.spacing().item_spacing.x;
                let num = 96.0;
                let service = 110.0;
                let state = 130.0;
                let host = (w - service - state - 2.0 * num).max(160.0);
                for f in mine.iter().take(if all { usize::MAX } else { FLOWS_SHOWN }) {
                    ui.horizontal(|ui| {
                        label_cell(ui, host, txt(f.name.clone().unwrap_or_else(|| f.remote.to_string()), 12.5, p.ink));
                        let port = if f.remote_port == 0 { String::new() } else { format!(" {}", f.remote_port) };
                        let proto = if f.proto == Proto::Other { f.transport.label() } else { f.proto.label() };
                        label_cell(ui, service, txt(format!("{proto}{port}"), 12.0, p.ink2));
                        // the kernel's table has a state but no packets, captured packets have no state
                        if !kernel && f.transport == Transport::Tcp {
                            cell(ui, state, |ui| {
                                if link(ui, "Follow stream").clicked() {
                                    stream = Some(((f.local, f.local_port), (f.remote, f.remote_port)));
                                }
                            });
                        } else {
                            label_cell(ui, state, txt(f.state.clone(), 12.0, p.ink3));
                        }
                        up_down(ui, f.up, f.down, num);
                    });
                }
                if mine.len() > FLOWS_SHOWN {
                    let label = if all { tr("Show fewer") } else { trf("Show all {}", &[&mine.len().to_string()]) };
                    if ui.add(egui::Label::new(txt(label, 12.5, p.blue)).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        toggle = Some(d.ip);
                    }
                }
            });
            ui.add_space(10.0);
        }
        if let Some((a, b)) = stream {
            t.follow_stream(a, b, None, 1);
        }
        if details.is_some() {
            t.insight_ui.selected = details;
            st.tab[st.module.idx()] = 2;
        }
        if let Some(ip) = toggle {
            if !t.expanded.remove(&ip) {
                t.expanded.insert(ip);
            }
        }
    });
}
