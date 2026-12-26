//! The "Statistics" tab: protocol shares, top devices and names.
use super::{body, cell, device_of, empty_flows, fmt_bytes, label_cell, origin, txt, up_down};
use crate::i18n::{tr, trf};
use crate::sim::Sim;
use crate::theme::pal;
use crate::traffic::flows::DeviceActivity;
use crate::widgets::*;
use crate::State;
use egui::{vec2, Align, Layout, Rect, Sense, Stroke, Ui};

/// A share bar with a name on the left and a value on the right.
fn share(ui: &mut Ui, name: &str, value: String, frac: f32) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        label_cell(ui, 170.0, txt(name, 13.0, p.ink));
        let bar = (ui.available_width() - 190.0).max(60.0);
        cell(ui, bar, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(bar, 6.0), Sense::hover());
            ui.painter().rect_filled(r, 3.0, p.track);
            if frac > 0.0 {
                let fill = Rect::from_min_size(r.min, vec2((bar * frac.min(1.0)).max(6.0), 6.0));
                ui.painter().rect(fill, 3.0, p.blue, Stroke::NONE, egui::StrokeKind::Inside);
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(txt(value, 12.5, p.ink2));
        });
    });
}

pub(super) fn statistics(ui: &mut Ui, sim: &Sim, st: &mut State) {
    let p = pal(ui);
    let kernel = st.traffic.update_flows(sim);
    let protocols = st.traffic.store.protocols();
    body(ui, |ui| {
        ui.label(rt("What the traffic is made of", 18.0, p.ink).strong());
        origin(ui, st.traffic.source, kernel);
        ui.add_space(10.0);
        let t = &st.traffic;
        let devices = t.flow_cache.as_ref().map_or(&[][..], |c| &c.devices);
        if protocols.is_empty() && devices.is_empty() {
            return empty_flows(ui, st);
        }
        card(ui, |ui| {
            title(ui, "Protocols");
            ui.add_space(4.0);
            if protocols.is_empty() {
                muted(ui, "Protocol shares need captured packets.");
            }
            let total: u64 = protocols.iter().map(|x| x.2).sum::<u64>().max(1);
            for (proto, count, bytes) in &protocols {
                let frac = *bytes as f32 / total as f32;
                share(ui, &tr(proto.label()), format!("{:.0} % · {} · {}", frac * 100.0, fmt_bytes(*bytes), trf("{} packets", &[&count.to_string()])), frac);
            }
        });
        ui.add_space(10.0);
        card(ui, |ui| {
            title(ui, "Top devices");
            ui.add_space(4.0);
            for d in devices.iter().take(8) {
                let name = device_of(sim, t.source, d.ip).map_or_else(|| d.ip.to_string(), |x| x.name.to_string());
                ui.horizontal(|ui| {
                    let w = (ui.available_width() - 250.0).max(160.0);
                    label_cell(ui, w, txt(name, 13.0, p.ink));
                    up_down(ui, d.up, d.down, 110.0);
                });
            }
        });
        ui.add_space(10.0);
        card(ui, |ui| {
            title(ui, "Top names");
            ui.add_space(4.0);
            let names = top_names(devices);
            if names.is_empty() {
                muted(ui, "No host names seen yet.");
            }
            let most = names.first().map_or(1, |x| x.1).max(1);
            for (name, bytes) in names.iter().take(10) {
                share(ui, name, fmt_bytes(*bytes), *bytes as f32 / most as f32);
            }
        });
    });
}

/// Host names over all devices, most bytes first.
fn top_names(devices: &[DeviceActivity]) -> Vec<(String, u64)> {
    let mut sum = std::collections::BTreeMap::<&str, u64>::new();
    for (n, b) in devices.iter().flat_map(|d| &d.names) {
        *sum.entry(n).or_default() += b;
    }
    let mut out: Vec<(String, u64)> = sum.into_iter().map(|(n, b)| (n.to_string(), b)).collect();
    out.sort_by_key(|x| std::cmp::Reverse(x.1));
    out
}
