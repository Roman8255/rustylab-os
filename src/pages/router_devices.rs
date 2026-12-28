//! Traffic per device of a connected router. Only its access points count it, so wired
//! devices have none. What an access point receives is the device's upload.

use crate::openwrt::{Radio, Snapshot, Station};
use crate::sim::fmt_rate;
use crate::theme::pal;
use crate::widgets::*;
use egui::Ui;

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
