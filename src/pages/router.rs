//! What the connected router reports, and the screen shown when there is none. Only real data:
//! nothing here is sample data, and a value the router does not send is shown as missing,
//! never as zero. `None` as the kind means OpenWrt, which can also be given commands.
use super::body;
use crate::icons;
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

fn chart(ui: &mut Ui, live: &Live, height: f32) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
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

/// An OpenWrt reading in the same shape as the other routers'. An answer that has to be there
/// but was not understood arrives as zero in the snapshot and is treated as missing.
pub fn from_openwrt(s: &Snapshot) -> Status {
    let info = s.mem_total > 0;
    Status {
        model: Some(s.model.clone()).filter(|m| !m.is_empty()),
        uptime_s: Some(s.uptime_s).filter(|u| *u > 0),
        load1: info.then_some(s.load1),
        mem_total: info.then_some(s.mem_total),
        mem_free: info.then_some(s.mem_free),
        wan_ip: s.wan_ip.clone(),
        wan_rx_bytes: s.rx_bytes,
        wan_tx_bytes: s.tx_bytes,
        extra: Vec::new(),
        clients: s.leases.as_ref().map(|all| all.iter().map(|l| Client { name: l.hostname.clone(), ip: l.ip.clone(), mac: l.mac.clone(), rx_bytes: None, tx_bytes: None, link: String::new() }).collect()),
    }
}

/// Whether a page has something to show. The menu greys out the ones that do not.
/// Before the first reading, pages the router may still fill stay open.
pub fn available(sim: &Sim, st: &State, m: Module) -> bool {
    // the speed test measures from this computer when no router can; the traffic inspector
    // opens capture files and connects to the agent by itself
    if st.sample || matches!(m, Module::Overview | Module::Traffic | Module::Speed | Module::Settings) {
        return true;
    }
    let Some((kind, live)) = &st.rt else { return false };
    match m {
        // one failed read of an OpenWrt router must not close the open page
        Module::Clients => kind.is_none() || live.status.as_ref().is_none_or(|s| s.clients.is_some()),
        Module::Docker => kind.is_none() && sim.real.as_ref().is_none_or(|r| r.snap.containers.is_some()),
        Module::Hardware => kind.is_none() && sim.real.as_ref().is_none_or(|r| r.snap.hw.is_some()),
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
        (_, Module::Speed) => super::speed::show(ui, sim, st),
        (_, Module::Traffic) => super::traffic::show(ui, sim, st, st.tab[Module::Traffic.idx()]),
        (None, _) => welcome(ui, st),
        (Some(_), Module::Overview | Module::Clients | Module::Docker) => show(ui, sim, st),
        (Some(None), Module::Hardware) => super::router_hw::show(ui, sim, st, st.tab[Module::Hardware.idx()]),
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
                    st.rt_kind = 1;
                    open_settings(st, 2);
                }
                if button(ui, labels[1], false).clicked() {
                    st.rt_kind = 0;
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
        for (label, value) in &s.extra {
            kv(ui, label, val(ui, value.clone()));
        }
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
        chart(ui, live, 170.0);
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
        egui::Grid::new("router-clients").num_columns(7).spacing([24.0, 6.0]).striped(true).show(ui, |ui| {
            for h in ["Name", "Address", "MAC", "Connection", "Download", "Upload", ""] {
                th(ui, h);
            }
            ui.end_row();
            for c in list {
                for text in [&c.name, &c.ip, &c.mac, &c.link] {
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

/// A picture for a device, guessed from its name.
fn glyph_of(name: &str) -> icons::Kind {
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    if has(&["phone", "android", "galaxy", "pixel", "redmi"]) {
        icons::Kind::Phone
    } else if has(&["ipad", "tablet"]) {
        icons::Kind::Tablet
    } else if has(&["tv", "chromecast"]) {
        icons::Kind::Tv
    } else if has(&["desktop", "imac", "-pc"]) {
        icons::Kind::Desktop
    } else {
        icons::Kind::Laptop
    }
}

/// The overview of a connected router, laid out like the sample one but holding only what
/// the router reported.
fn dashboard(ui: &mut Ui, sim: &Sim, st: &mut State) {
    let p = pal(ui);
    let t = ui.ctx().input(|i| i.time);
    let Some((kind, live)) = &st.rt else { return };
    let kind = *kind;
    let snap = if kind.is_none() { sim.real.as_ref().map(|r| &r.snap) } else { None };
    let empty = Status::default();
    let s = live.status.as_ref().unwrap_or(&empty);
    let list: &[Client] = s.clients.as_deref().unwrap_or_default();
    let extra = |label: &str| s.extra.iter().find(|(l, _)| *l == label).map(|(_, v)| v.clone());
    let (u, d) = live.rate();
    let mut cmds = Vec::new();
    let mut settings = false;

    let left = |ui: &mut Ui, settings: &mut bool| {
        ui.add_space(14.0);
        let ports: Vec<bool> = (1..=4).map(|n| list.iter().any(|c| c.link == format!("LAN{n}"))).collect();
        super::overview::chassis(ui, t, &ports);
        ui.vertical_centered(|ui| {
            let model = s.model.clone().unwrap_or_else(|| "Router".into());
            let up = s.uptime_s.map(|u| format!(" · up {}d {}h {}m", u / 86400, u / 3600 % 24, u / 60 % 60)).unwrap_or_default();
            muted(ui, &format!("{model}{up}"));
        });
        ui.add_space(10.0);
        if s.clients.is_some() {
            let mut stats = vec![(list.len().to_string(), "clients")];
            if list.iter().any(|c| !c.link.is_empty()) {
                let wifi = list.iter().filter(|c| c.link.starts_with("Wi-Fi")).count();
                stats.push((wifi.to_string(), "Wi-Fi"));
                stats.push((list.iter().filter(|c| c.link.starts_with("LAN")).count().to_string(), "LAN"));
            }
            if let Some(c) = snap.and_then(|s| s.containers.as_ref()) {
                stats.push((c.iter().filter(|c| c.running).count().to_string(), "Docker"));
            }
            super::overview::mini_stats(ui, &stats);
            ui.add_space(10.0);
        }
        ui.horizontal(|ui| {
            if kind.is_some() {
                badge(ui, "read only", p.ink2, p.subtle);
            }
            if link(ui, "Settings").clicked() {
                *settings = true;
            }
        });
        if let Some(e) = &live.error {
            ui.label(rt(crate::i18n::trf("Router problem: {}", &[e]), 13.0, p.bad));
        }
        ui.add_space(6.0);
        kv(ui, "WAN IPv4", val(ui, s.wan_ip.clone().unwrap_or_else(|| MISSING.into())));
        let cpu = extra("Processor").zip(extra("Memory used")).map(|(c, m)| format!("{c}  {m}"));
        let load = s.load1.zip(s.mem_total.zip(s.mem_free)).filter(|(_, (t, _))| *t > 0).map(|(l, (t, f))| format!("{l:.2}  {:.0}% / {}", (1.0 - f as f64 / t as f64) * 100.0, size(Some(t))));
        kv(ui, if cpu.is_some() { "CPU / memory" } else { "Load / memory" }, val(ui, cpu.or(load).unwrap_or_else(|| MISSING.into())));
        if let Some(temp) = extra("Optics temperature").or_else(|| snap.and_then(|s| s.temp_c).map(|t| format!("{t:.0}°C"))) {
            kv(ui, "Temperature", val(ui, temp));
        }
        ui.add_space(8.0);
        hline(ui);
        ui.add_space(12.0);
        title(ui, "Internet");
        kv(ui, "Received", val(ui, size(s.wan_rx_bytes)));
        kv(ui, "Sent", val(ui, size(s.wan_tx_bytes)));
        ui.horizontal(|ui| {
            ui.label(rt("Live rate", 13.0, p.ink2));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                rl(ui, format!("↓ {}", speed(d)), 13.0, p.down);
                rl(ui, format!("↑ {}", speed(u)), 13.0, p.up);
            });
        });
        let rest: Vec<_> = s.extra.iter().filter(|(l, _)| !["Processor", "Memory used", "Optics temperature"].contains(l)).collect();
        if !rest.is_empty() {
            ui.add_space(8.0);
            hline(ui);
            ui.add_space(12.0);
            title(ui, "Device");
            for (label, value) in rest {
                kv(ui, label, val(ui, value.clone()));
            }
        }
        ui.add_space(16.0);
    };

    let right = |ui: &mut Ui, cmds: &mut Vec<Cmd>| {
        ui.add_space(18.0);
        ui.horizontal(|ui| {
            ui.label(rt("Live internet throughput", 16.0, p.ink).strong());
            ui.add_space(8.0);
            rl(ui, format!("↑ {}", speed(u)), 13.5, p.up);
            rl(ui, format!("↓ {}", speed(d)), 13.5, p.down);
        });
        ui.add_space(8.0);
        if live.status.is_none() {
            muted(ui, "Waiting for the first reading…");
            return;
        }
        if s.wan_rx_bytes.is_none() && s.wan_tx_bytes.is_none() {
            muted(ui, "This router does not report traffic counters.");
        } else {
            chart(ui, live, 190.0);
            ui.horizontal(|ui| {
                if live.hist.len() < 2 {
                    muted(ui, "Measuring the speed…");
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| muted(ui, "Now"));
            });
        }
        ui.add_space(14.0);
        if s.clients.is_none() {
            muted(ui, "This router does not report its clients.");
        } else {
            ui.label(rt("Connected devices", 12.5, p.ink2));
            ui.add_space(6.0);
            let n = ((ui.available_width() / 118.0) as usize).clamp(3, 7);
            let cw = ui.available_width() / n as f32;
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 92.0), Sense::hover());
            let short = |c: &Client| {
                let name = if c.name.is_empty() { &c.ip } else { &c.name };
                if name.chars().count() > 16 { format!("{}…", name.chars().take(14).collect::<String>()) } else { name.clone() }
            };
            for (k, c) in list.iter().take(n).enumerate() {
                let cx = row.left() + cw * (k as f32 + 0.5);
                icons::device_glyph(ui.painter(), Rect::from_center_size(pos2(cx, row.top() + 22.0), vec2(46.0, 46.0)), glyph_of(&c.name), ui.visuals().dark_mode);
                ui.painter().text(pos2(cx, row.top() + 58.0), egui::Align2::CENTER_CENTER, short(c), egui::FontId::proportional(12.5), p.ink);
                ui.painter().text(pos2(cx, row.top() + 76.0), egui::Align2::CENTER_CENTER, &c.link, egui::FontId::proportional(12.0), p.ink3);
            }
            ui.add_space(8.0);
            hline(ui);
            ui.add_space(14.0);
            title(ui, "Devices");
            ui.add_space(8.0);
            let paused = snap.and_then(|s| s.paused.as_deref());
            egui::Grid::new("dash-clients").min_row_height(28.0).num_columns(5).spacing([28.0, 8.0]).show(ui, |ui| {
                for h in ["Name", "Connection", "Address", "MAC", ""] {
                    th(ui, h);
                }
                ui.end_row();
                for c in list {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                        icons::device_glyph(ui.painter(), r, glyph_of(&c.name), ui.visuals().dark_mode);
                        ui.label(rt(if c.name.is_empty() { "—" } else { &c.name }, 13.0, p.ink).strong());
                    });
                    for text in [&c.link, &c.ip, &c.mac] {
                        ui.label(rt(if text.is_empty() { "—" } else { text }, 13.0, p.ink2));
                    }
                    if let Some(paused) = paused {
                        let blocked = paused.iter().any(|m| m.eq_ignore_ascii_case(&c.mac));
                        if link(ui, if blocked { "Resume internet" } else { "Pause internet" }).clicked() {
                            cmds.push(Cmd::Pause { mac: c.mac.clone(), pause: !blocked });
                        }
                    }
                    ui.end_row();
                }
            });
        }
        if kind.is_none() {
            ui.add_space(16.0);
            containers(ui, snap, cmds);
        }
        ui.add_space(20.0);
    };

    egui::Panel::left("rt_left").exact_size(380.0).resizable(false).frame(egui::Frame::new().fill(p.canvas)).show(ui, |ui| {
        let r = ui.max_rect();
        ui.painter().line_segment([pos2(r.right(), r.top()), pos2(r.right(), r.bottom())], egui::Stroke::new(1.0_f32, p.hairline));
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 24, right: 26, top: 0, bottom: 0 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                left(ui, &mut settings);
            });
        });
    });
    egui::CentralPanel::default().frame(egui::Frame::new().fill(p.canvas)).show(ui, |ui| {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 32, right: 30, top: 0, bottom: 0 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                right(ui, &mut cmds);
            });
        });
    });
    st.cmds.append(&mut cmds);
    if settings {
        st.go(Module::Settings, 0);
    }
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    let module = st.module;
    if module == Module::Overview {
        return dashboard(ui, sim, st);
    }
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
        let paused = snap.and_then(|s| s.paused.as_deref());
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
