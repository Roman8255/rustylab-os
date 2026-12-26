//! What the connected router reports, and the screen shown when there is none. Only real data:
//! nothing here is sample data, and a value the router does not send is shown as missing,
//! never as zero. `None` as the kind means OpenWrt, which can also be given commands.
use super::body;
use crate::connect::worker::{Live, HISTORY};
use crate::connect::{Client, Kind, Status};
use crate::openwrt::{Cmd, Snapshot};
use crate::sim::Sim;
use crate::theme::pal;
use crate::widgets::*;
use crate::{Module, State};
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

/// An OpenWrt reading in the same shape as the other routers'. A part the router did not
/// answer arrives as zeros in the snapshot, so zeros are treated as missing.
pub fn from_openwrt(s: &Snapshot) -> Status {
    let info = s.mem_total > 0;
    let counters = s.rx_bytes > 0 || s.tx_bytes > 0;
    Status {
        model: Some(s.model.clone()).filter(|m| !m.is_empty()),
        uptime_s: Some(s.uptime_s).filter(|u| *u > 0),
        load1: info.then_some(s.load1),
        mem_total: info.then_some(s.mem_total),
        mem_free: info.then_some(s.mem_free),
        wan_ip: s.wan_ip.clone(),
        wan_rx_bytes: counters.then_some(s.rx_bytes),
        wan_tx_bytes: counters.then_some(s.tx_bytes),
        clients: Some(s.leases.iter().map(|l| Client { name: l.hostname.clone(), ip: l.ip.clone(), mac: l.mac.clone(), rx_bytes: None, tx_bytes: None }).collect()),
    }
}

/// Whether a page has something to show. The menu greys out the ones that do not.
/// Before the first reading, pages the router may still fill stay open.
pub fn available(sim: &Sim, st: &State, m: Module) -> bool {
    if st.sample || matches!(m, Module::Overview | Module::Settings) {
        return true;
    }
    let Some((kind, live)) = &st.rt else { return false };
    match m {
        Module::Clients => live.status.as_ref().is_none_or(|s| s.clients.is_some()),
        Module::Docker => kind.is_none() && sim.real.as_ref().is_none_or(|r| r.snap.containers.is_some()),
        Module::Console => kind.is_none(),
        _ => false,
    }
}

/// Go back to the overview when the open page has nothing (more) to show.
pub fn leave_empty_page(sim: &Sim, st: &mut State) {
    if !available(sim, st, st.module) {
        st.go(Module::Overview, 0);
    }
}

/// Every page but Settings while sample data is switched off.
pub fn real(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let kind = st.rt.as_ref().map(|(k, _)| *k);
    match (kind, st.module) {
        (None, _) => welcome(ui, st),
        (Some(_), Module::Overview | Module::Clients | Module::Docker) => show(ui, sim, st),
        (Some(None), Module::Console) => super::console::show(ui, sim, st),
        (Some(_), _) => body(ui, |ui| {
            title(ui, "Nothing to show here yet");
            muted(ui, "Your router does not provide data for this page.");
            ui.add_space(10.0);
            if button(ui, "Show sample data", false).clicked() {
                st.sample = true;
            }
        }),
    }
}

/// Jump to the settings card of the router to connect.
fn open_settings(st: &mut State, card: usize) {
    st.go(Module::Settings, 0);
    st.settings_focus = Some(card);
}

fn welcome(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    body(ui, |ui| {
        ui.add_space(60.0);
        ui.vertical_centered(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
            crate::icons::logo(ui.painter(), r);
            ui.add_space(16.0);
            ui.label(rt("No router connected", 22.0, p.ink).strong());
            ui.add_space(4.0);
            muted(ui, "Connect your router to see its data.");
            ui.add_space(18.0);
            // side by side and centred: a row does not centre itself, so measure it first
            let labels = ["Connect OpenWrt router", "Connect another router"];
            let width: f32 = labels
                .iter()
                .map(|l| ui.painter().layout_no_wrap(crate::i18n::tr(l), egui::FontId::proportional(13.0), p.ink).size().x + 2.0 * ui.spacing().button_padding.x)
                .sum::<f32>()
                + ui.spacing().item_spacing.x;
            ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
                if button(ui, labels[0], true).clicked() {
                    open_settings(st, 2);
                }
                if button(ui, labels[1], false).clicked() {
                    open_settings(st, 6);
                }
            });
            ui.add_space(22.0);
            muted(ui, "Just looking around? The app can show a made-up home instead.");
            ui.add_space(6.0);
            if button(ui, "Show sample data", false).clicked() {
                st.sample = true;
            }
        });
    });
}

fn info(ui: &mut Ui, kind: Option<Kind>, s: &Status, temp: Option<f32>) {
    card(ui, |ui| {
        let or_missing = |v: Option<String>| v.unwrap_or_else(|| MISSING.into());
        kv(ui, "Internet IP", val(ui, or_missing(s.wan_ip.clone())));
        let up = match kind {
            Some(Kind::Upnp) => "Internet connection up",
            Some(Kind::Snmp) => "Up (router or its SNMP service)",
            _ => "Uptime",
        };
        kv(ui, up, val(ui, or_missing(s.uptime_s.map(|t| format!("{}d {}h {}m", t / 86400, t / 3600 % 24, t / 60 % 60)))));
        kv(ui, "Load", val(ui, or_missing(s.load1.map(|l| format!("{l:.2}")))));
        let memory = s.mem_total.zip(s.mem_free).filter(|(t, _)| *t > 0).map(|(t, f)| format!("{:.0}% / {}", (1.0 - f as f64 / t as f64) * 100.0, size(Some(t))));
        kv(ui, "Memory", val(ui, or_missing(memory)));
        if kind.is_none() {
            kv(ui, "Temperature", val(ui, or_missing(temp.map(|t| format!("{t:.0}°C")))));
        }
        kv(ui, "Received", val(ui, or_missing(s.wan_rx_bytes.map(|b| size(Some(b))))));
        kv(ui, "Sent", val(ui, or_missing(s.wan_tx_bytes.map(|b| size(Some(b))))));
    });
}

fn traffic(ui: &mut Ui, s: &Status, live: &Live) {
    let p = pal(ui);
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
}

/// The device list; `paused` is given for OpenWrt, which can block a device.
fn clients(ui: &mut Ui, s: &Status, paused: Option<&[String]>, cmds: &mut Vec<Cmd>) {
    let p = pal(ui);
    card(ui, |ui| {
        title(ui, "Network clients");
        let Some(list) = &s.clients else {
            muted(ui, "This router does not report its clients.");
            return;
        };
        egui::Grid::new("router-clients").num_columns(6).spacing([24.0, 6.0]).striped(true).show(ui, |ui| {
            for h in ["Name", "Address", "MAC", "Download", "Upload", ""] {
                th(ui, h);
            }
            ui.end_row();
            for c in list {
                for text in [&c.name, &c.ip, &c.mac] {
                    ui.label(rt(if text.is_empty() { "—" } else { text }, 12.5, p.ink));
                }
                ui.label(rt(size(c.rx_bytes), 12.5, p.down));
                ui.label(rt(size(c.tx_bytes), 12.5, p.up));
                if let Some(paused) = paused {
                    let blocked = paused.iter().any(|m| m.eq_ignore_ascii_case(&c.mac));
                    if link(ui, if blocked { "Resume internet" } else { "Pause internet" }).clicked() {
                        cmds.push(Cmd::Pause { mac: c.mac.clone(), pause: !blocked });
                    }
                }
                ui.end_row();
            }
        });
    });
}

fn containers(ui: &mut Ui, snap: Option<&Snapshot>, cmds: &mut Vec<Cmd>) {
    let p = pal(ui);
    card(ui, |ui| {
        title(ui, "Containers");
        let Some(list) = snap.and_then(|s| s.containers.as_ref()) else {
            muted(ui, "This router does not report containers.");
            return;
        };
        for c in list {
            ui.horizontal(|ui| {
                dot(ui, if c.running { p.ok } else { p.offline });
                ui.label(rt(c.name.as_str(), 13.0, p.ink).strong());
                ui.label(rt(c.status.as_str(), 12.0, p.ink3));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let actions: &[(&str, &str)] = if c.running { &[("Stop", "stop"), ("Restart", "restart")] } else { &[("Start", "start")] };
                    for (label, action) in actions {
                        if button(ui, label, false).clicked() {
                            cmds.push(Cmd::Docker { name: c.name.clone(), action: (*action).into() });
                        }
                    }
                });
            });
        }
    });
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    let module = st.module;
    let Some((kind, live)) = &st.rt else { return };
    let kind = *kind;
    let snap = if kind.is_none() { sim.real.as_ref().map(|r| &r.snap) } else { None };
    let mut cmds = Vec::new();
    let mut settings = false;
    body(ui, |ui| {
        let model = live.status.as_ref().and_then(|s| s.model.clone());
        ui.horizontal(|ui| {
            ui.label(rt(model.unwrap_or_else(|| "Router".into()), 18.0, p.ink).strong());
            if kind.is_some() {
                badge(ui, "read only", p.ink2, p.subtle);
            }
            if link(ui, "Settings").clicked() {
                settings = true;
            }
        });
        if st.sample {
            muted(ui, "Only this page shows your router. The other pages still show sample data.");
        }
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
        let paused = snap.map(|s| s.paused.as_slice());
        match module {
            Module::Clients => clients(ui, s, paused, &mut cmds),
            Module::Docker => containers(ui, snap, &mut cmds),
            _ => {
                info(ui, kind, s, snap.and_then(|s| s.temp_c));
                ui.add_space(12.0);
                traffic(ui, s, live);
                ui.add_space(12.0);
                clients(ui, s, paused, &mut cmds);
                if kind.is_none() {
                    ui.add_space(12.0);
                    containers(ui, snap, &mut cmds);
                }
            }
        }
    });
    st.cmds.append(&mut cmds);
    if settings {
        st.go(Module::Settings, 0);
    }
}
