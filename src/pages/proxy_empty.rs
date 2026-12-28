//! The three tabs when no proxy core answers: what is missing, and what the router does know.

use super::{list, size, total, word, Act, Ask, Data, WINDOWS};
use crate::i18n::{tr, trf};
use crate::icons::Icon;
use crate::pages::kit;
use crate::sim::{fmt_rate, Sim};
use crate::theme::pal;
use crate::widgets::*;
use crate::{Module, State};
use egui::Ui;
use serde_json::Value;

/// What the router's own reading says, only what it does say.
fn home_facts(sim: &Sim) -> Vec<(&'static str, String)> {
    let mut facts = Vec::new();
    let Some(real) = &sim.real else { return facts };
    if let Some(ip) = &real.snap.wan_ip {
        facts.push(("WAN address", ip.clone()));
    }
    if let Some(all) = &real.snap.leases {
        facts.push(("Devices with an address", all.len().to_string()));
    }
    if let (Some(up), Some(down)) = real.rate {
        facts.push(("WAN upload now", fmt_rate(up)));
        facts.push(("WAN download now", fmt_rate(down)));
    }
    facts
}

pub(super) fn show(ui: &mut Ui, sim: &Sim, st: &mut State, tab: usize, data: &Data, act: &mut Option<Act>) {
    // Nikki's settings file is there: it is installed and its core does not run or answer
    let nikki = data.nikki.as_ref().map(|v| v["version"].is_string());
    // without word about Nikki, only what is known is said: nothing answers
    let title = if nikki == Some(false) { "No proxy core on this router" } else { "The proxy core does not answer" };
    let why = match tab {
        0 => "RustyLab reads the Mihomo core that Nikki runs. Once one answers, this page shows its throughput, the visited regions, rankings and node latency.",
        1 => "Policy groups, rule sets and the autopilot come from the Mihomo core. None answers, so there is nothing to switch.",
        _ => "Live connections with their rule and exit come from the Mihomo core. The router's own connection table is in the traffic inspector.",
    };
    let mut facts = Vec::new();
    if let Some(installed) = nikki {
        facts.push(("Nikki's settings", tr(if installed { "Found" } else { "Not found" })));
    }
    facts.extend(home_facts(sim));
    kit::unavailable(ui, Icon::Globe, title, why, &facts);
    let start = nikki == Some(true);
    if start || tab == 2 {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if start && button(ui, "Start Nikki", true).clicked() {
                *act = Some(Act::Ask(Ask::Nikki("start")));
            }
            if tab == 2 && button(ui, "Open the traffic inspector", false).clicked() {
                st.go(Module::Traffic, 1);
            }
        });
    }
    ui.add_space(14.0);
    match tab {
        1 => {
            if let Some(pilot) = data.pilot.as_ref().filter(|p| p["configured"] == true) {
                super::policy::autopilot(ui, pilot, &mut st.proxy.pilot_open, act);
                ui.add_space(14.0);
            }
            if let Some(v) = &data.nikki {
                super::nikki::show(ui, &mut st.proxy.form, v, act);
            }
        }
        _ => direct(ui, st, tab, data),
    }
}

/// The traffic the router's connection table showed going straight out, by device.
fn direct(ui: &mut Ui, st: &mut State, tab: usize, data: &Data) {
    let p = pal(ui);
    kit::section_head(ui, "Traffic seen by the router", "", |ui| {
        if tab == 0 {
            seg(ui, &mut st.proxy.window, &["24 h", "7 days", "30 days", "90 days"], false);
        }
    });
    let window = if tab == 0 { st.proxy.window } else { 0 };
    let traffic = data.traffic.as_ref().filter(|t| t["window"] == WINDOWS[window]);
    let counted = traffic.filter(|t| t["since_s"].is_u64() && t["past"].is_object());
    let Some(t) = counted else {
        card(ui, |ui| {
            let text = if traffic.is_some() { "Nothing has been counted yet." } else { "Loading…" };
            crate::widgets_controls::empty_state(ui, Icon::Traffic, text, None);
        });
        return;
    };
    let n = |k: &str| t["past"][k].as_u64().unwrap_or(0);
    let devices: Vec<&Value> = list(t, "clients").iter().collect();
    let since = trf("Counted since {}", &[&ago(t["since_s"].as_u64().unwrap_or(0))]);
    kit::stat_tiles(ui, &[
        ("Total", size(n("up").saturating_add(n("down"))), since),
        ("Upload", size(n("up")), String::new()),
        ("Download", size(n("down")), String::new()),
        ("Devices", devices.len().to_string(), String::new()),
    ]);
    if devices.is_empty() {
        return;
    }
    let all = devices.iter().map(|r| total(r)).sum::<u64>().max(1) as f32;
    card(ui, |ui| {
        use super::parts::{center, head, line, row, table_width, Col};
        const COLS: [Col; 4] = [("Device", 2.6, false), ("Traffic share", 2.4, false), ("Upload / download", 1.8, true), ("Total", 1.0, true)];
        let wide = table_width(ui, 640.0);
        egui::ScrollArea::horizontal().show(ui, |ui| {
            let widths = head(ui, &COLS, wide);
            for r in devices.iter().take(20) {
                let ip = word(r, "key");
                let name = r["name"].as_str();
                row(ui, ip, &COLS, &widths, 44.0, |ui, i| match i {
                    0 => {
                        center(ui, if name.is_some() { 2 } else { 1 });
                        line(ui, name.unwrap_or(ip), 13.0, p.ink);
                        if name.is_some() {
                            line(ui, ip, 11.0, p.ink3);
                        }
                    }
                    1 => {
                        ui.add_space(19.0);
                        progress(ui, total(r) as f32 / all, p.ok, 6.0);
                    }
                    _ => {
                        center(ui, 1);
                        let number = |k: &str| r[k].as_u64().unwrap_or(0);
                        match i {
                            2 => line(ui, &format!("↑ {}   ↓ {}", size(number("up")), size(number("down"))), 12.0, p.ink2),
                            _ => line(ui, &size(total(r)), 13.0, p.ink),
                        }
                    }
                });
            }
        });
    });
}
