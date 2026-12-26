use super::body;
use crate::icons;
use crate::sim::*;
use crate::theme::pal;
use crate::widgets::*;
use crate::State;
use egui::{vec2, Align, Layout, Sense, Ui};

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State, tab: usize) {
    if tab == 1 { return bluetooth(ui, sim); }
    if let Some(i) = st.cl_sel { return detail(ui, sim, st, i); }
    list(ui, sim, st);
}

fn list(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    let t = sim.time;
    body(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(rt(crate::i18n::trf("{} clients online", &[&sim.clients_online().to_string()]), 18.0, p.ink).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(egui::TextEdit::singleline(&mut st.cl_query).hint_text(crate::i18n::tr("Filter by name, IP or MAC")).desired_width(240.0));
            });
        });
        ui.add_space(10.0);
        tabs(ui, &mut st.cl_filter, &["All", "Wired", "5 GHz", "2.4 GHz", "IoT"]);
        ui.add_space(14.0);
        let q = st.cl_query.to_lowercase();
        egui::Grid::new("clients").num_columns(6).min_col_width(110.0).spacing([20.0, 4.0]).show(ui, |ui| {
            for h in ["Device", "IP address", "Access", "Signal", "Live rate", "24h traffic"] { th(ui, h); }
            ui.end_row();
            for (i, d) in sim.devices.iter().enumerate() {
                let ok = match st.cl_filter { 1 => d.band == Band::Wired, 2 => d.band == Band::G5, 3 => d.band == Band::G24, 4 => d.band == Band::Iot, _ => true };
                if !ok || (!q.is_empty() && !(d.name.to_lowercase().contains(&q) || d.ip.contains(&q) || d.mac.to_lowercase().contains(&q))) { continue; }
                let (u, dn) = sim.device_rate(d, t);
                let r = ui.horizontal(|ui| {
                    ui.set_min_height(34.0);
                    let (r, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
                    icons::device_glyph(ui.painter(), r, d.kind, ui.visuals().dark_mode);
                    ui.vertical(|ui| {
                        ui.label(raw(d.name, 13.0, p.ink).strong());
                        if d.paused { ui.label(rt("Paused", 11.0, p.warn)); }
                    });
                }).response.interact(Sense::click());
                ui.label(rt(d.ip, 13.0, p.ink2));
                ui.label(rt(d.band.label(), 13.0, p.ink2));
                ui.label(rt(if d.band == Band::Wired { format!("{} · 2.5G", crate::i18n::trf("Port {}", &[&d.port.to_string()])) } else { format!("{} dBm", d.dbm) }, 13.0, p.ink2));
                ui.horizontal(|ui| {
                    rl(ui, format!("↑ {}", fmt_rate(u)), 12.5, p.up);
                    rl(ui, format!("↓ {}", fmt_rate(dn)), 12.5, p.down);
                });
                ui.label(rt(fmt_gb(d.gb24), 13.0, p.ink2));
                ui.end_row();
                if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() { st.cl_sel = Some(i); }
            }
        });
    });
}

fn detail(ui: &mut Ui, sim: &mut Sim, st: &mut State, i: usize) {
    let p = pal(ui);
    let t = sim.time;
    let now = ui.ctx().input(|x| x.time);
    body(ui, |ui| {
        if link(ui, "< All clients").clicked() { st.cl_sel = None; return; }
        ui.add_space(10.0);
        let (name, kind, ip, mac, model, band, dbm, port, gb) = { let d = &sim.devices[i]; (d.name, d.kind, d.ip, d.mac.clone(), d.model, d.band, d.dbm, d.port, d.gb24) };
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
            icons::device_glyph(ui.painter(), r, kind, ui.visuals().dark_mode);
            ui.vertical(|ui| {
                ui.label(raw(name, 20.0, p.ink).strong());
                ui.label(raw(format!("{model} · {ip}"), 13.0, p.ink2));
            });
        });
        ui.add_space(14.0);
        let (u, d) = sim.device_rate(&sim.devices[i], t);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                title(ui, "Live traffic");
                arrow_text(ui, u, d, 13.0);
            });
            ui.add_space(6.0);
            let seed = sim.devices[i].seed;
            let (bu, bd, paused) = { let dv = &sim.devices[i]; (dv.up, dv.down, dv.paused) };
            mirror_chart(ui, sim, move |_s, t| {
                if paused { return (0.0, 0.0) }
                let f = 0.35 + hash(t.floor() as u64 * 13 + seed) * 1.3;
                (bu * f, bd * f)
            }, 130.0, true);
        });
        ui.add_space(12.0);
        card(ui, |ui| {
            title(ui, "Details");
            ui.add_space(4.0);
            kv(ui, "MAC address", val(ui, mac));
            kv(ui, "Access", val(ui, band.label()));
            kv(ui, "Connected to", val(ui, if band == Band::Wired { crate::i18n::trf("Gateway port {}", &[&port.to_string()]) } else { sim.aps[sim.devices[i].ap.saturating_sub(1).min(1)].name.to_string() }));
            if band != Band::Wired { kv(ui, "Signal", val(ui, format!("{dbm} dBm"))); }
            kv(ui, "24h traffic", val(ui, fmt_gb(gb)));
            kv(ui, "Latency", val(ui, format!("{:.1} ms", 2.0 + hash(sim.devices[i].seed + t as u64 / 5) * 6.0)));
        });
        ui.add_space(12.0);
        card(ui, |ui| {
            title(ui, "Controls");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let paused = sim.devices[i].paused;
                if button(ui, if paused { "Resume internet" } else { "Pause internet" }, !paused).clicked() {
                    sim.devices[i].paused = !paused;
                    let mac = sim.devices[i].mac.clone();
                    st.cmds.push(crate::openwrt::Cmd::Pause { mac, pause: !paused });
                    st.notify_toast(now, crate::i18n::trf(if paused { "{} resumed" } else { "{} paused" }, &[name]));
                }
                let lim = sim.devices[i].limit;
                for (l, v) in [("No limit", None), ("50 Mbps", Some(50u32)), ("10 Mbps", Some(10))] {
                    let on = lim == v;
                    if button(ui, l, on).clicked() {
                        sim.devices[i].limit = v;
                        st.notify_toast(now, format!("{}{}", crate::i18n::trf("Speed limit for {}: {}", &[name, &crate::i18n::tr(l)]), if sim.real.is_some() { crate::i18n::tr(" (shown in this app only — not sent to the router)") } else { String::new() }));
                    }
                }
            });
        });
    });
}

fn bluetooth(ui: &mut Ui, sim: &mut Sim) {
    let p = pal(ui);
    body(ui, |ui| {
        ui.label(rt("Bluetooth devices", 18.0, p.ink).strong());
        muted(ui, "Shown by manual alias, then registry name, then device number.");
        ui.add_space(12.0);
        let rows = [("Desk keyboard", "F4:3A:9B:00:12:01", -48, 92), ("Trackpad", "F4:3A:9B:00:12:02", -50, 71), ("Door sensor", "C8:1D:77:00:A2:10", -66, 100), ("Thermometer hall", "C8:1D:77:00:A2:11", -72, 88), ("Headphones", "A0:5C:11:00:00:7E", -58, 40), ("Tracker tag", "A0:5C:11:00:00:7F", -81, 63)];
        egui::Grid::new("bt").num_columns(4).min_col_width(140.0).spacing([24.0, 6.0]).show(ui, |ui| {
            for h in ["Name", "Address", "Signal", "Battery"] { th(ui, h); }
            ui.end_row();
            for (n, a, s, b) in rows {
                ui.label(rt(n, 13.0, p.ink).strong());
                ui.label(rt(a, 13.0, p.ink2));
                ui.label(rt(format!("{s} dBm"), 13.0, if s > -70 { p.ok } else { p.warn }));
                ui.label(rt(format!("{b}%"), 13.0, if b > 50 { p.ink2 } else { p.warn }));
                ui.end_row();
            }
        });
        let _ = sim;
    });
}
