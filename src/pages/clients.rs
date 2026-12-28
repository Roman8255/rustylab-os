//! Network clients: the list, one device's page, and Bluetooth (sample only). Laid out after
//! The devices come from the router agent, or from the sample home.
use super::body;
use super::control::{self, ask};
use crate::i18n::trf;
use crate::icons;
use crate::sim::*;
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::{search_field, select, table_header, table_row, text_input};
use crate::State;
use egui::{vec2, Align, Layout, Sense, Ui};
use serde_json::{json, Value};
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(5);

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State, tab: usize) {
    if tab == 1 { return bluetooth(ui, sim); }
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    let answer = ask(sim, st, "/api/clients", EVERY);
    let status = ask(sim, st, "/api/control/status", EVERY).unwrap_or_default();
    let Ok(v) = answer else {
        let why = answer.err().flatten();
        return body(ui, |ui| match why {
            Some(e) => { let p = pal(ui); ui.label(raw(super::messages::error(&e), 13.0, p.bad)); }
            None => muted(ui, "Loading…"),
        });
    };
    let mut all: Vec<Value> = v["clients"].as_array().cloned().unwrap_or_default();
    if !st.sample {
        counters(sim, st, &mut all);
    }
    let all = &all[..];
    // the sample home remembers the place, the router's devices are named only by address
    let open = st.cl_sel.filter(|_| st.sample).and_then(|i| sim.devices.get(i)).map(|d| d.mac.to_uppercase()).or_else(|| st.route_client.clone());
    match open.and_then(|m| all.iter().find(|c| c["mac"] == m.as_str())) {
        Some(c) => detail(ui, sim, st, c, &status),
        None => list(ui, sim, st, all, &status),
    }
}

/// The speeds and byte counts the router's access points tell (the window app reads them).
fn counters(sim: &Sim, st: &State, all: &mut [Value]) {
    let snap = sim.real.as_ref().map(|r| &r.snap);
    let fresh = st.rt.as_ref().is_some_and(|(_, l)| l.error.is_none());
    for c in all {
        let Some((_, s)) = super::router_devices::station(snap, c["mac"].as_str().unwrap_or("")) else { continue };
        let (up, down) = super::router_devices::now(s, fresh);
        c["up_mbps"] = up.into();
        c["down_mbps"] = down.into();
        c["total_gb"] = s.rx_bytes.zip(s.tx_bytes).map(|(a, b)| a.saturating_add(b) as f64 / 1.0e9).into();
    }
}

fn text<'a>(c: &'a Value, k: &str) -> &'a str {
    c[k].as_str().unwrap_or("")
}

fn uplink(c: &Value) -> String {
    let w = &c["wifi"];
    if w.is_null() { return c["port"].as_u64().map_or_else(|| "—".into(), |n| trf("Port {}", &[&n.to_string()])); }
    [text(w, "ssid"), text(w, "band")].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" · ")
}

fn rates(c: &Value) -> Option<(f32, f32)> {
    Some((c["up_mbps"].as_f64()? as f32, c["down_mbps"].as_f64()? as f32))
}

fn restricted(status: &Value, c: &Value) -> bool {
    control::of(status, text(c, "mac")).is_some_and(|d| d["paused"] == true || d["policy"]["enabled"] == true)
}

fn open(sim: &Sim, st: &mut State, mac: &str) {
    st.cl_sel = sim.devices.iter().position(|d| d.mac.eq_ignore_ascii_case(mac)).filter(|_| st.sample);
    st.route_client = st.cl_sel.is_none().then(|| mac.to_string());
}

/// The Wi-Fi bands that have devices, a filter each.
fn bands(all: &[Value]) -> Vec<&str> {
    let mut found: Vec<&str> = all.iter().filter_map(|c| c["wifi"]["band"].as_str()).collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// Those that pass the filter and the search, in the chosen order.
fn chosen<'a>(all: &'a [Value], status: &Value, filter: usize, query: &str, sort: usize) -> Vec<&'a Value> {
    let q = query.trim().to_lowercase();
    let on_band = bands(all);
    let mut list: Vec<&Value> = all
        .iter()
        .filter(|c| match filter { 0 => true, 1 => c["online"] == true, 2 => c["online"] == true && c["wifi"].is_null(), 3 => restricted(status, c), n => on_band.get(n - 4).is_some_and(|b| c["wifi"]["band"] == *b) })
        .filter(|c| q.is_empty() || ["name", "ip", "mac", "hostname"].iter().any(|k| text(c, k).to_lowercase().contains(&q)))
        .collect();
    let number = |c: &Value| match sort { 0 => c["total_gb"].as_f64(), _ => rates(c).map(|r| (r.0 + r.1) as f64) };
    match sort {
        2 => list.sort_by_key(|c| text(c, "name").to_lowercase()),
        _ => list.sort_by(|a, b| number(b).unwrap_or(-1.0).total_cmp(&number(a).unwrap_or(-1.0)).then_with(|| text(a, "name").cmp(text(b, "name")))),
    }
    list
}

fn list(ui: &mut Ui, sim: &mut Sim, st: &mut State, all: &[Value], status: &Value) {
    let p = pal(ui);
    body(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            let online = all.iter().filter(|c| c["online"] == true).count();
            ui.label(rt(trf("{} clients online", &[&online.to_string()]), 18.0, p.ink).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                search_field(ui, &mut st.cl_query, "Filter by name, IP or MAC", 220.0);
                select(ui, "client_sort", &mut st.control.sort, &["Total traffic", "Live rate", "Name"], 130.0);
            });
        });
        ui.add_space(10.0);
        let labels: Vec<&str> = ["All", "Online", "Wired", "Controlled"].into_iter().chain(bands(all)).collect();
        st.cl_filter = st.cl_filter.min(labels.len() - 1);
        tabs(ui, &mut st.cl_filter, &labels);
        control::error_line(ui, st);
        ui.add_space(14.0);
        let shown = chosen(all, status, st.cl_filter, &st.cl_query, st.control.sort);
        if shown.is_empty() {
            muted(ui, "No matches");
            return;
        }
        let width = ui.available_width() - 24.0;
        let wide = width > 700.0;
        let shares: &[(&str, f32)] = if wide { &[("Device", 0.28), ("IP address", 0.14), ("Access", 0.18), ("Signal", 0.09), ("Live rate", 0.21), (if st.sample { "24h traffic" } else { "Since it joined" }, 0.10)] } else { &[("Device", 0.62), ("IP address", 0.38)] };
        let columns: Vec<(&str, f32)> = shares.iter().map(|(n, s)| (*n, s * width)).collect();
        let widths: Vec<f32> = columns.iter().map(|c| c.1).collect();
        table_header(ui, &columns);
        for c in shown {
            let mac = text(c, "mac");
            let paused = control::of(status, mac).is_some_and(|d| d["paused"] == true);
            let row = table_row(ui, mac, &widths, |ui, i| match i {
                0 => {
                    status_dot_of(ui, c["online"] == true);
                    let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                    icons::device_glyph(ui.painter(), r, super::router::glyph_of(text(c, "name")), ui.visuals().dark_mode);
                    ui.add(egui::Label::new(raw(text(c, "name"), 13.0, p.ink).strong()).truncate());
                    if paused { ui.label(rt("Paused", 11.0, p.warn)); }
                }
                1 => { ui.label(raw(text(c, "ip"), 13.0, p.ink2)); }
                2 => { ui.add(egui::Label::new(raw(uplink(c), 13.0, p.ink2)).truncate()); }
                3 => { ui.label(raw(c["wifi"]["signal_dbm"].as_i64().map_or_else(|| "—".into(), |d| format!("{d} dBm")), 13.0, p.ink2)); }
                4 => match rates(c) {
                    Some((u, d)) => { rl(ui, format!("↑ {}", fmt_rate(u)), 12.5, p.up); rl(ui, format!("↓ {}", fmt_rate(d)), 12.5, p.down); }
                    None => { ui.label(raw("—", 13.0, p.ink3)); }
                },
                _ => { ui.label(raw(c["total_gb"].as_f64().map_or_else(|| "—".into(), |g| fmt_gb(g as f32)), 13.0, p.ink2)); }
            });
            if row.clicked() { open(sim, st, mac); }
        }
    });
}

fn status_dot_of(ui: &mut Ui, online: bool) {
    crate::widgets_controls::status_dot(ui, if online { crate::widgets_controls::Tone::Ok } else { crate::widgets_controls::Tone::Off });
}

fn detail(ui: &mut Ui, sim: &mut Sim, st: &mut State, c: &Value, status: &Value) {
    let p = pal(ui);
    let (mac, name, ip) = (text(c, "mac").to_string(), text(c, "name").to_string(), text(c, "ip").to_string());
    if st.control.fields.0 != mac {
        st.control.fields = (mac.clone(), name.clone(), c["static_ip"].as_str().unwrap_or(&ip).to_string());
    }
    let ping = ask(sim, st, "/api/clients/ping", EVERY).unwrap_or_default();
    body(ui, |ui| {
        if link(ui, "< All clients").clicked() { st.cl_sel = None; st.route_client = None; return; }
        control::error_line(ui, st);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
            icons::device_glyph(ui.painter(), r, super::router::glyph_of(&name), ui.visuals().dark_mode);
            ui.vertical(|ui| {
                ui.label(raw(name.as_str(), 20.0, p.ink).strong());
                ui.horizontal(|ui| {
                    if c["online"] == true { badge(ui, "Online", p.ok, p.ok_soft) } else { badge(ui, "Offline", p.ink3, p.subtle) }
                    if c["static_ip"].is_string() { badge(ui, "Static IP", p.blue, p.subtle) }
                });
            });
        });
        ui.horizontal_wrapped(|ui| {
            text_input(ui, &mut st.control.fields.1, "Name", 220.0, false);
            if button(ui, "Rename", false).clicked() {
                let new = st.control.fields.1.trim().to_string();
                control::send(sim, st, "/api/clients/alias", json!({"mac": mac, "name": new}));
            }
            if button(ui, "Latency test", false).clicked() {
                control::send(sim, st, "/api/clients/ping", json!({"mac": mac}));
            }
            if button(ui, "Wake-on-LAN", false).clicked() {
                control::send(sim, st, "/api/clients/wol", json!({"mac": mac}));
            }
        });
        if ping["mac"] == mac.as_str() {
            let ms = |k: &str| ping[k].as_f64().map_or_else(|| "—".into(), |v| format!("{v:.1} ms"));
            ui.label(raw(trf("{} of {} answered", &[&ping["received"].to_string(), &ping["sent"].to_string()]), 13.0, p.ink));
            ui.label(raw(format!("min {} · avg {} · max {}", ms("min"), ms("avg"), ms("max")), 12.5, p.ink2));
        }
        ui.add_space(12.0);
        if let Some(i) = st.cl_sel.filter(|i| st.sample && *i < sim.devices.len()) {
            let (u, d) = sim.device_rate(&sim.devices[i], sim.time);
            card(ui, |ui| {
                ui.horizontal(|ui| { title(ui, "Live traffic"); arrow_text(ui, u, d, 13.0); });
                ui.add_space(6.0);
                let dv = &sim.devices[i];
                let (seed, bu, bd, paused) = (dv.seed, dv.up, dv.down, dv.paused);
                mirror_chart(ui, sim, move |_s, t| {
                    if paused { return (0.0, 0.0) }
                    let f = 0.35 + hash(t.floor() as u64 * 13 + seed) * 1.3;
                    (bu * f, bd * f)
                }, 130.0, true);
            });
            ui.add_space(12.0);
        }
        card(ui, |ui| {
            title(ui, "Details");
            ui.add_space(4.0);
            let dash = |s: &str| if s.is_empty() { "—".to_string() } else { s.to_string() };
            kv(ui, "IP address", raw_val(ui, dash(&ip)));
            kv(ui, "MAC address", raw_val(ui, mac.clone()));
            kv(ui, "Hostname", raw_val(ui, dash(text(c, "hostname"))));
            if let Some(model) = c["model"].as_str() { kv(ui, "Model", raw_val(ui, model)); }
            kv(ui, "Access", raw_val(ui, uplink(c)));
            if let Some(dbm) = c["wifi"]["signal_dbm"].as_i64() { kv(ui, "Signal", raw_val(ui, format!("{dbm} dBm"))); }
            let link_rate = |k: &str| c["wifi"][k].as_f64();
            if let (Some(rx), Some(tx)) = (link_rate("rx_mbps"), link_rate("tx_mbps")) {
                kv(ui, "Link rate", raw_val(ui, format!("{rx:.0} / {tx:.0} Mbps")));
            }
        });
        ui.add_space(12.0);
        card(ui, |ui| {
            title(ui, "Controls");
            ui.add_space(6.0);
            control::pause_controls(ui, sim, st, status, &mac, &name);
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(rt("Static IP", 13.0, p.ink2));
                text_input(ui, &mut st.control.fields.2, "IP address", 140.0, false);
                if button(ui, "Save", false).clicked() {
                    let to = st.control.fields.2.trim().to_string();
                    let host = text(c, "hostname").to_string();
                    control::question(st, "Static IP", trf("Give {} the address {}?", &[&name, &to]), "Save", "/api/clients/static", json!({"mac": mac, "ip": to, "name": host}), "config.apply", &mac);
                }
                if c["static_ip"].is_string() && link(ui, "Remove").clicked() {
                    control::question(st, "Static IP", trf("Remove the fixed address of {}?", &[&name]), "Remove", "/api/clients/static", json!({"mac": mac, "ip": ""}), "config.apply", &mac);
                }
                if button(ui, "Speed limit and schedule", false).clicked() {
                    let policy = control::of(status, &mac).map_or(Value::Null, |d| d["policy"].clone());
                    control::edit(st, &mac, &name, &policy);
                }
            });
            if let Some(policy) = control::of(status, &mac).map(|d| &d["policy"]).filter(|p| p["enabled"] == true) {
                muted(ui, &super::policy::describe(policy));
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_search_and_order() {
        let all = [json!({"mac": "A", "name": "nas", "online": true, "wifi": null, "total_gb": 1.0}), json!({"mac": "B", "name": "Phone", "online": true, "wifi": {"ssid": "x"}, "total_gb": 9.0}), json!({"mac": "C", "name": "old", "online": false})];
        let status = json!({"devices": [{"mac": "C", "paused": true}]});
        let names = |f, q: &str, s| chosen(&all, &status, f, q, s).iter().map(|c| text(c, "name")).collect::<Vec<_>>();
        assert_eq!(names(0, "", 0), ["Phone", "nas", "old"]);
        assert_eq!(names(0, "", 2), ["nas", "old", "Phone"]);
        assert_eq!(names(2, "", 0), ["nas"]);
        assert_eq!(names(3, "", 0), ["old"]);
        assert_eq!(names(0, "pho", 0), ["Phone"]);
    }
}
