//! The sample home in the shape of the agent's answers, so there is one way of drawing, and the
//! sample home's own charts and access points.

use super::{Ask, Data};
use crate::sim::*;
use crate::theme::pal;
use crate::widgets::*;
use egui::{Align, Layout, Ui};
use serde_json::{json, Value};

/// What the user changed in the sample home.
#[derive(Default)]
pub(super) struct Sample {
    scanned: Option<f64>,
    fan: Option<(&'static str, Option<u64>)>,
    governor: Option<String>,
    services: Option<Vec<Value>>,
}

fn first_services() -> Vec<Value> {
    vec![
        json!({"id": 1, "name": "Media server", "protocol": "http", "port": 8096, "path": "", "note": "Films and music", "mac": "", "ip": "192.0.2.1", "host": null}),
        json!({"id": 2, "name": "Backups", "protocol": "smb", "port": 445, "path": "", "note": "", "mac": "02:00:00:00:00:05", "ip": "192.0.2.15", "host": "nas-backup"}),
    ]
}

impl Sample {
    pub(super) fn data(&mut self, sim: &Sim, port: &str) -> Data {
        let t = sim.time;
        // the sample home has been scanned before the page opens
        self.scanned.get_or_insert(t);
        let ports: Vec<Value> = (0..6)
            .map(|i| {
                let (up, down) = sim.wan(t + i as f64);
                let linked = i != 4;
                json!({
                    "name": format!("eth{i}"), "wan": i == 0, "carrier": linked, "speed_mbps": linked.then_some(if i == 3 { 1000 } else { 2500 }), "duplex": "full",
                    "rx_mbps": linked.then_some(if i == 0 { down } else { up * 0.2 }), "tx_mbps": linked.then_some(if i == 0 { up } else { down * 0.3 }),
                    "rx_bytes": linked.then_some(91_000_000_000u64 / (i as u64 + 1)), "tx_bytes": linked.then_some(17_000_000_000u64 / (i as u64 + 1)),
                    "rx_errors": 0, "tx_errors": 0, "rx_crc_errors": if i == 3 { 2 } else { 0 },
                })
            })
            .collect();
        let history: Vec<Value> = (0..240).rev().map(|k| {
            let (up, down) = sim.wan(t - k as f64 * 30.0);
            json!([down, up])
        }).collect();
        let (mode, duty) = self.fan.unwrap_or(("auto", None));
        let duty = duty.unwrap_or(if mode == "full" { 100 } else { 45 });
        let status = json!({
            "ports": ports,
            "temperatures": [{"chip": "cpu", "label": "Package", "celsius": sim.temp(t)}, {"chip": "nvme", "label": null, "celsius": 41.0}],
            "fan": {"available": true, "adjustable": true, "rpm": 800 + duty * 22, "duty_pct": duty, "mode": mode, "min_duty_pct": 35, "hot_c": 75},
            "cpu": {"cores": 4, "mhz": 1800, "governor": self.governor.as_deref().unwrap_or("schedutil"), "governors": ["performance", "schedutil", "powersave"]},
            "conntrack": {"count": 1420, "max": 65536},
        });
        let radio = |name: &str, band: &str, channel: u64, width: &str, others: &[(u64, i64)]| {
            let found: Vec<Value> = others.iter().enumerate().map(|(i, (c, s))| json!({"ssid": format!("neighbour-{}", i + 1), "bssid": format!("02:00:00:00:{channel:02}:{i:02}"), "channel": c, "signal_dbm": s})).collect();
            json!({"name": name, "band": band, "channel": channel, "width": width, "txpower_dbm": 20, "noise_dbm": -92, "bitrate_mbps": null,
                "neighbours": self.scanned.map(|_| found)})
        };
        Data {
            status: Some(status),
            history: Some(json!({"port": port, "step_s": 30, "samples": history})),
            services: Some(json!({"available": true, "services": self.services.clone().unwrap_or_else(first_services)})),
            radio: Some(json!({
                "available": true, "scanning": false, "scanned_s": self.scanned.map(|at| (t - at).max(0.0) as u64),
                "radios": [radio("radio0", "5 GHz", 36, "HE160", &[(36, -71), (44, -80), (52, -64), (100, -83)]), radio("radio1", "2.4 GHz", 6, "HE20", &[(1, -68), (6, -59), (6, -77), (11, -63)])],
            })),
            problem: None,
        }
    }

    pub(super) fn scan(&mut self, sim: &Sim) {
        self.scanned = Some(sim.time);
    }

    pub(super) fn apply(&mut self, ask: &Ask) {
        match ask {
            Ask::Fan(mode, duty) => self.fan = Some((mode, *duty)),
            Ask::Governor(g) => self.governor = Some(g.clone()),
            Ask::Delete(id, _) => self.services.get_or_insert_with(first_services).retain(|s| s["id"] != *id),
        }
    }

    pub(super) fn save(&mut self, mut service: Value) {
        let all = self.services.get_or_insert_with(first_services);
        match all.iter().position(|s| !service["id"].is_null() && s["id"] == service["id"]) {
            Some(at) => all[at] = service,
            None => {
                service["id"] = (all.iter().filter_map(|s| s["id"].as_u64()).max().unwrap_or(0) + 1).into();
                all.push(service);
            }
        }
    }
}

pub(super) fn charts(ui: &mut Ui, sim: &Sim) {
    let p = pal(ui);
    let t = sim.time;
    ui.horizontal_top(|ui| {
        let w = (ui.available_width() - 16.0) / 2.0;
        for load in [false, true] {
            ui.vertical(|ui| {
                ui.set_width(w);
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        title(ui, if load { "CPU load" } else { "CPU temperature" });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let now = if load { format!("{:.1}%", sim.cpu(t)) } else { format!("{:.0}°C", sim.temp(t)) };
                            ui.label(rt(now, 14.0, p.ink).strong());
                        });
                    });
                    ui.add_space(6.0);
                    let v: Vec<f32> = (0..90).map(|k| { let at = t - (89 - k) as f64 * 5.0; if load { sim.cpu(at) } else { sim.temp(at) } }).collect();
                    if load { line_chart(ui, &v, 0.0, 30.0, 110.0, p.blue) } else { line_chart(ui, &v, 34.0, 52.0, 110.0, p.warn) }
                });
            });
        }
    });
    ui.add_space(14.0);
    card(ui, |ui| {
        title(ui, "Specifications");
        ui.add_space(4.0);
        kv(ui, "Processor", val(ui, "4-core low-power x86, 3.6 GHz boost"));
        kv(ui, "Memory", val(ui, "16 GB DDR5 · 27% used"));
        kv(ui, "Storage", val(ui, "NVMe 1 TB · SATA 2 TB"));
        kv(ui, "Network", val(ui, "6 × 2.5 GbE"));
    });
}

pub(super) fn access_points(ui: &mut Ui, sim: &Sim) {
    let p = pal(ui);
    for a in &sim.aps {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                title(ui, a.name);
                badge(ui, "Online", p.ok, p.ok_soft);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| muted(ui, a.room));
            });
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
}
