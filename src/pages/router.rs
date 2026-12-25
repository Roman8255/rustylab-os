//! What a connected non-OpenWrt router reports. Only its own data: nothing here is sample
//! data, and a value the router does not send is shown as missing, never as zero.
use super::body;
use crate::connect::worker::{Live, HISTORY};
use crate::connect::Kind;
use crate::theme::pal;
use crate::widgets::*;
use crate::State;
use egui::{pos2, vec2, Rect, Sense, Ui};

const MISSING: &str = "not reported";

fn speed(v: Option<f32>) -> String {
    v.map(|v| format!("{v:.1} Mbps")).unwrap_or_else(|| "—".into())
}

fn size(v: Option<u64>) -> String {
    match v {
        None => "—".into(),
        Some(b) if b >= 1_000_000_000 => format!("{:.1} GB", b as f64 / 1.0e9),
        Some(b) => format!("{:.1} MB", b as f64 / 1.0e6),
    }
}

fn chart(ui: &mut Ui, live: &Live) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 170.0), Sense::hover());
    let top = live.hist.iter().flat_map(|(u, d)| [*u, *d]).flatten().fold(1.0f32, f32::max);
    let (mid, half) = (r.center().y, r.height() / 2.0);
    let painter = ui.painter();
    painter.line_segment([pos2(r.left(), mid), pos2(r.right(), mid)], egui::Stroke::new(1.0_f32, p.hairline));
    let step = r.width() / HISTORY as f32;
    // newest on the right; a missing measurement leaves a gap
    for (age, (up, down)) in live.hist.iter().rev().enumerate() {
        let x = r.right() - step * (age as f32 + 0.5);
        if let Some(u) = up {
            painter.rect_filled(Rect::from_min_max(pos2(x - 1.0, mid - half * (u / top)), pos2(x + 1.0, mid)), 0.0, p.up);
        }
        if let Some(d) = down {
            painter.rect_filled(Rect::from_min_max(pos2(x - 1.0, mid), pos2(x + 1.0, mid + half * (d / top))), 0.0, p.down);
        }
    }
}

pub fn show(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    let Some((kind, live)) = &st.rt else { return };
    let kind = *kind;
    let mut settings = false;
    body(ui, |ui| {
        let model = live.status.as_ref().and_then(|s| s.model.clone());
        ui.horizontal(|ui| {
            ui.label(rt(model.unwrap_or_else(|| "Router".into()), 18.0, p.ink).strong());
            badge(ui, "read only", p.ink2, p.subtle);
            if link(ui, "Settings").clicked() {
                settings = true;
            }
        });
        muted(ui, "Only this page shows your router. The other pages still show sample data.");
        if let Some(e) = &live.error {
            ui.label(rt(crate::i18n::trf("Router problem: {}", &[e]), 13.0, p.bad));
        }
        ui.add_space(10.0);
        let Some(s) = &live.status else {
            if live.error.is_none() {
                muted(ui, "Waiting for the first reading…");
            }
            return;
        };
        card(ui, |ui| {
            let or_missing = |v: Option<String>| v.unwrap_or_else(|| MISSING.into());
            kv(ui, "Internet IP", val(ui, or_missing(s.wan_ip.clone())));
            let up = match kind {
                Kind::Upnp => "Internet connection up",
                Kind::Snmp => "Up (router or its SNMP service)",
                _ => "Uptime",
            };
            kv(ui, up, val(ui, or_missing(s.uptime_s.map(|t| format!("{}d {}h {}m", t / 86400, t / 3600 % 24, t / 60 % 60)))));
            kv(ui, "Load", val(ui, or_missing(s.load1.map(|l| format!("{l:.2}")))));
            let memory = s.mem_total.zip(s.mem_free).filter(|(t, _)| *t > 0).map(|(t, f)| format!("{:.0}% / {}", (1.0 - f as f64 / t as f64) * 100.0, size(Some(t))));
            kv(ui, "Memory", val(ui, or_missing(memory)));
            kv(ui, "Received", val(ui, or_missing(s.wan_rx_bytes.map(|b| size(Some(b))))));
            kv(ui, "Sent", val(ui, or_missing(s.wan_tx_bytes.map(|b| size(Some(b))))));
        });
        ui.add_space(12.0);
        card(ui, |ui| {
            title(ui, "Internet speed");
            if s.wan_rx_bytes.is_none() && s.wan_tx_bytes.is_none() {
                muted(ui, "This router does not report traffic counters.");
                return;
            }
            let (u, d) = live.rate();
            ui.horizontal(|ui| {
                rl(ui, format!("↑ {}", speed(u)), 14.0, p.up);
                rl(ui, format!("↓ {}", speed(d)), 14.0, p.down);
            });
            chart(ui, live);
        });
        ui.add_space(12.0);
        card(ui, |ui| {
            title(ui, "Network clients");
            let Some(clients) = &s.clients else {
                muted(ui, "This router does not report its clients.");
                return;
            };
            egui::Grid::new("router-clients").num_columns(5).spacing([24.0, 6.0]).striped(true).show(ui, |ui| {
                for h in ["Name", "Address", "MAC", "Download", "Upload"] {
                    th(ui, h);
                }
                ui.end_row();
                for c in clients {
                    for text in [&c.name, &c.ip, &c.mac] {
                        ui.label(rt(if text.is_empty() { "—" } else { text }, 12.5, p.ink));
                    }
                    ui.label(rt(size(c.rx_bytes), 12.5, p.down));
                    ui.label(rt(size(c.tx_bytes), 12.5, p.up));
                    ui.end_row();
                }
            });
        });
    });
    if settings {
        st.module = crate::Module::Settings;
    }
}
