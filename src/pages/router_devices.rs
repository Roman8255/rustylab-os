//! Traffic per device of a connected router. Only its access points count it, so wired
//! devices have none. What an access point receives is the device's upload.

use crate::connect::Client;
use crate::openwrt::{Radio, Snapshot, Station};
use crate::sim::fmt_rate;
use crate::theme::pal;
use crate::widgets::*;
use egui::{vec2, Sense, Ui};

/// Devices on the router's own access points.
pub(super) fn stations(snap: Option<&Snapshot>) -> impl Iterator<Item = (&Radio, &Station)> {
    let radios = snap.and_then(|s| s.hw.as_ref()).and_then(|h| h.radios.as_ref().ok()).into_iter().flatten();
    radios.flat_map(|r| r.networks.iter().filter(|n| n.mode != "sta").filter_map(|n| n.stations.as_ref().ok()).flatten().map(move |s| (r, s)))
}

pub(super) fn station<'a>(snap: Option<&'a Snapshot>, mac: &str) -> Option<(&'a Radio, &'a Station)> {
    stations(snap).find(|(_, s)| s.mac.eq_ignore_ascii_case(mac))
}

/// Whether any of the devices has a speed, and whether any has a byte count.
pub(super) fn counted<'a>(all: impl Iterator<Item = &'a Station>) -> (bool, bool) {
    all.fold((false, false), |(rates, bytes), s| (rates || s.rx_mbps.or(s.tx_mbps).is_some(), bytes || s.rx_bytes.or(s.tx_bytes).is_some()))
}

pub(super) fn rate(v: Option<f32>) -> String {
    v.map(fmt_rate).unwrap_or_else(|| "—".into())
}

/// (upload, download) of the device now. Nothing while the router does not answer: the last
/// figures are not the speed now.
pub(super) fn now(s: &Station, fresh: bool) -> (Option<f32>, Option<f32>) {
    if fresh { (s.rx_mbps, s.tx_mbps) } else { (None, None) }
}

/// Upload over download, in two lines.
pub(super) fn both(ui: &mut Ui, up: String, down: String) {
    let p = pal(ui);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        rl(ui, format!("↑ {up}"), 12.0, p.up);
        rl(ui, format!("↓ {down}"), 12.0, p.down);
    });
}

/// The busiest Wi-Fi devices.
pub(super) fn traffic(ui: &mut Ui, snap: Option<&Snapshot>, list: &[Client], fresh: bool) {
    const SHOWN: usize = 6;
    let p = pal(ui);
    let mut rows: Vec<(&Radio, &Station)> = stations(snap).filter(|(_, s)| s.rx_bytes.or(s.tx_bytes).is_some() || s.rx_mbps.or(s.tx_mbps).is_some()).collect();
    if rows.is_empty() {
        return;
    }
    // the busiest first; an unknown speed goes after a measured zero
    let speed = |s: &Station| {
        let (u, d) = now(s, fresh);
        u.or(d).map_or(-1.0, |_| u.unwrap_or(0.0) + d.unwrap_or(0.0))
    };
    let bytes = |s: &Station| s.rx_bytes.unwrap_or(0).saturating_add(s.tx_bytes.unwrap_or(0));
    rows.sort_by(|a, b| speed(b.1).total_cmp(&speed(a.1)).then(bytes(b.1).cmp(&bytes(a.1))));
    title(ui, "Top live traffic");
    muted(ui, "Wi-Fi devices only: the router counts no traffic of wired ones.");
    ui.add_space(8.0);
    let name_width = (ui.available_width() - 340.0).clamp(100.0, 240.0);
    egui::Grid::new("router-top").num_columns(4).min_col_width(70.0).spacing([20.0, 8.0]).show(ui, |ui| {
        for h in ["Devices", "Signal", "Live rate", "Since it joined"] {
            th(ui, h);
        }
        ui.end_row();
        for (radio, s) in rows.into_iter().take(SHOWN) {
            let client = list.iter().find(|c| c.mac.eq_ignore_ascii_case(&s.mac));
            let name = client.map(|c| c.name.as_str()).filter(|n| !n.is_empty()).unwrap_or(&s.mac);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.allocate_exact_size(vec2(name_width, 0.0), Sense::hover());
                ui.label(raw(fit(ui, name, 13.0, name_width), 13.0, p.ink).strong());
                let under: Vec<&str> = [radio.band, client.map(|c| c.ip.as_str())].into_iter().flatten().collect();
                ui.label(raw(fit(ui, &under.join(" · "), 12.0, name_width), 12.0, p.ink3));
            });
            ui.label(raw(s.signal.map_or_else(|| "—".into(), |d| format!("{d} dBm")), 13.0, p.ink2));
            let (up, down) = now(s, fresh);
            both(ui, rate(up), rate(down));
            both(ui, super::router::size(s.rx_bytes), super::router::size(s.tx_bytes));
            ui.end_row();
        }
    });
    ui.add_space(8.0);
    hline(ui);
    ui.add_space(14.0);
}
