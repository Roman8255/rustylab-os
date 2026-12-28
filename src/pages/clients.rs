//! Network clients: the list, one device's page, and Bluetooth (sample only). Laid out after
//! The devices come from the router agent, or from the sample home.
use super::body;
use super::control::{self, ask};
use super::kit;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::sim::*;
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::{empty_state, search_field, select};
use crate::State;
use egui::{pos2, vec2, Align, Color32, Layout, Rect, Response, Sense, Stroke, Ui, UiBuilder};
use serde_json::{json, Value};
use std::time::Duration;

#[path = "clients_detail.rs"]
mod detail;
#[path = "clients_bluetooth.rs"]
mod bluetooth;

const EVERY: Duration = Duration::from_secs(5);

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State, tab: usize) {
    if tab == 1 { return bluetooth::show(ui); }
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    let answer = ask(sim, st, "/api/clients", EVERY);
    let status = ask(sim, st, "/api/control/status", EVERY).unwrap_or_default();
    let Ok(v) = answer else {
        let why = answer.err().flatten();
        return body(ui, |ui| match why {
            Some(e) => kit::unavailable(ui, Icon::Laptop, "Device list unavailable", &super::messages::error(&e), &[]),
            None => { card(ui, |ui| { empty_state(ui, Icon::Laptop, "Loading…", None); }); }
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
        Some(c) => detail::show(ui, sim, st, c, &status),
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

/// Where the device is connected: the network or port, and what kind it is. A device that is
/// neither on the router's Wi-Fi nor on a known port is not claimed to be wired.
fn uplink(c: &Value) -> (String, String) {
    let w = &c["wifi"];
    if !w.is_null() {
        let ssid = Some(text(w, "ssid")).filter(|s| !s.is_empty()).map_or_else(|| "Wi-Fi".to_string(), str::to_string);
        return (ssid, text(w, "band").to_string());
    }
    match c["port"].as_u64() {
        Some(n) => (trf("Port {}", &[&n.to_string()]), tr("Wired")),
        None => (tr("Home network"), tr("Not on the router's Wi-Fi")),
    }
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

/// A locally administered address: phones and laptops make one up for each network.
fn private_address(mac: &str) -> bool {
    mac.chars().nth(1).is_some_and(|c| "26AEae".contains(c))
}

/// What is said under the name.
fn subtitle(c: &Value) -> String {
    let name = text(c, "name");
    let other = [text(c, "hostname"), text(c, "model")].into_iter().find(|s| !s.is_empty() && !s.eq_ignore_ascii_case(name));
    match other {
        Some(s) => s.to_string(),
        None if private_address(text(c, "mac")) => tr("Private address"),
        None => String::new(),
    }
}

fn signal_color(ui: &Ui, dbm: i64) -> Color32 {
    let p = pal(ui);
    match dbm {
        -65.. => p.ok,
        -75..=-66 => p.warn,
        _ => p.bad,
    }
}

/// Four bars and the figure.
fn signal(ui: &mut Ui, dbm: i64) {
    let p = pal(ui);
    let color = signal_color(ui, dbm);
    let strength = match dbm { -55.. => 4, -65..=-56 => 3, -75..=-66 => 2, _ => 1 };
    let (r, _) = ui.allocate_exact_size(vec2(13.0, 12.0), Sense::hover());
    for i in 0..4 {
        let h = 3.0 + 3.0 * i as f32;
        let bar = Rect::from_min_size(pos2(r.left() + 3.5 * i as f32, r.bottom() - h), vec2(2.5, h));
        ui.painter().rect_filled(bar, 1.0, if i < strength { color } else { p.border_strong });
    }
    ui.label(raw(format!("{dbm} dBm"), 12.5, color));
}

/// One or two lines of a cell, together in the middle of the row.
fn lines(ui: &mut Ui, count: usize, right: bool, add: impl FnOnce(&mut Ui)) {
    let align = if right { Align::Max } else { Align::Min };
    let width = ui.available_width();
    let height = if count > 1 { 31.0 } else { 16.0 };
    ui.allocate_ui_with_layout(vec2(width, height), Layout::top_down(align), |ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        // rows inside are as tall as their text, not as a button
        ui.spacing_mut().interact_size.y = 14.0;
        add(ui);
    });
}

fn one_line(ui: &mut Ui, s: impl Into<String>, size: f32, color: Color32) {
    ui.add(egui::Label::new(raw(s.into(), size, color)).truncate());
}

/// The head of the table. The last column stands at the right edge.
fn header(ui: &mut Ui, columns: &[(&str, f32)]) {
    let p = pal(ui);
    let total: f32 = columns.iter().map(|c| c.1).sum::<f32>() + 24.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, 30.0), Sense::hover());
    let mut x = rect.left() + 12.0;
    for (i, (name, w)) in columns.iter().enumerate() {
        let cell = fit(ui, &tr(name), 11.0, w - 8.0);
        let (at, align) = if i + 1 == columns.len() && i > 1 { (x + w, egui::Align2::RIGHT_CENTER) } else { (x, egui::Align2::LEFT_CENTER) };
        ui.painter().text(pos2(at, rect.center().y), align, cell, egui::FontId::proportional(11.0), p.ink3);
        x += w;
    }
    ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, p.hairline));
}

/// A row of two lines under `header`.
fn row(ui: &mut Ui, id: &str, widths: &[f32], sense: Sense, mut cell: impl FnMut(&mut Ui, usize)) -> Response {
    let p = pal(ui);
    let total: f32 = widths.iter().sum::<f32>() + 24.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, 54.0), Sense::hover());
    let resp = ui.interact(rect, ui.scope_id().with(("row", id)), sense);
    if resp.hovered() && sense.senses_click() {
        ui.painter().rect_filled(rect, 8.0, p.hover);
    }
    let mut x = rect.left() + 12.0;
    for (i, w) in widths.iter().enumerate() {
        let at = Rect::from_min_size(pos2(x, rect.top()), vec2(w - 8.0, rect.height()));
        // the last one ends where the column does
        let at = if i + 1 == widths.len() { at.with_max_x(x + w) } else { at };
        let mut child = ui.new_child(UiBuilder::new().id_salt(("cell", i, resp.id)).max_rect(at).layout(Layout::left_to_right(Align::Center)));
        child.set_clip_rect(at.intersect(ui.clip_rect()));
        cell(&mut child, i);
        x += w;
    }
    ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, p.hairline));
    focus_ring(ui, rect, 8.0, &resp);
    if sense.senses_click() { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// The last moments of a sample device, up over down. A router keeps no such history.
fn sparkline(ui: &mut Ui, sim: &Sim, device: usize) {
    let p = pal(ui);
    let d = &sim.devices[device];
    let (r, _) = ui.allocate_exact_size(vec2(66.0, 28.0), Sense::hover());
    let samples: Vec<(f32, f32)> = (0..22).map(|i| sim.device_rate(d, sim.time.floor() - (21 - i) as f64)).collect();
    let peak = samples.iter().map(|s| s.0.max(s.1)).fold(0.01, f32::max);
    for (i, (up, down)) in samples.into_iter().enumerate() {
        let x = r.left() + i as f32 * 3.0;
        let mid = r.center().y;
        let h = |v: f32| (v / peak * 13.0).max(1.0);
        ui.painter().rect_filled(Rect::from_min_max(pos2(x, mid - h(up)), pos2(x + 2.0, mid - 0.5)), 0.0, p.up);
        ui.painter().rect_filled(Rect::from_min_max(pos2(x, mid + 0.5), pos2(x + 2.0, mid + h(down))), 0.0, p.down);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Col { Client, Ip, Uplink, Signal, Rate, Total, Mac, Status }

/// The columns that have something to say. A router that counts no signal or traffic gets the
/// address and the state of the device in their place.
fn columns(all: &[Value], wide: bool) -> Vec<(Col, f32)> {
    if !wide {
        return vec![(Col::Client, 0.62), (Col::Ip, 0.38)];
    }
    let has_signal = all.iter().any(|c| c["wifi"]["signal_dbm"].is_i64());
    let has_rate = all.iter().any(|c| rates(c).is_some());
    let has_total = all.iter().any(|c| c["total_gb"].is_number());
    let mut cols = vec![(Col::Client, 0.28), (Col::Ip, 0.15), (Col::Uplink, 0.19)];
    if !(has_signal && has_rate && has_total) { cols.push((Col::Mac, 0.18)); }
    if has_signal { cols.push((Col::Signal, 0.12)); }
    if has_rate { cols.push((Col::Rate, 0.16)); }
    if has_total { cols.push((Col::Total, 0.10)); } else { cols.push((Col::Status, 0.09)); }
    let sum: f32 = cols.iter().map(|c| c.1).sum();
    cols.into_iter().map(|(c, w)| (c, w / sum)).collect()
}

/// The filters, the search and, at the right, the sum of the live rates and the order.
fn toolbar(ui: &mut Ui, st: &mut State, all: &[Value], status: &Value) {
    let p = pal(ui);
    let on_band = bands(all);
    let order: Vec<usize> = [0, 1].into_iter().chain(4..4 + on_band.len()).chain([2, 3]).collect();
    let labels: Vec<String> = order.iter().map(|&f| {
        let name = match f { 0 => tr("All"), 1 => tr("Online"), // a router that tells no ports cannot say who is on a cable
            2 => tr(if all.iter().any(|c| c["port"].is_u64()) { "Wired" } else { "Home network" }), 3 => tr("Controlled"), n => on_band[n - 4].to_string() };
        format!("{name} {}", chosen(all, status, f, "", 2).len())
    }).collect();
    if !order.contains(&st.cl_filter) { st.cl_filter = 0; }
    let mut at = order.iter().position(|f| *f == st.cl_filter).unwrap_or(0);
    let sum = |k: &str| all.iter().filter_map(|c| c[k].as_f64()).fold(None, |a: Option<f64>, v| Some(a.unwrap_or(0.0) + v));
    let right = |ui: &mut Ui, st: &mut State| {
        select(ui, "client_sort", &mut st.control.sort, &["Total traffic", "Live rate", "Name"], 110.0);
        for (label, key, color) in [("Total download", "down_mbps", p.down), ("Total upload", "up_mbps", p.up)] {
            if let Some(v) = sum(key) {
                ui.add_space(8.0);
                ui.label(raw(fmt_rate(v as f32), 12.5, color));
                ui.label(rt(label, 12.0, p.ink2));
            }
        }
    };
    let wide = ui.available_width() > 1300.0;
    ui.horizontal(|ui| {
        let names: Vec<&str> = labels.iter().map(String::as_str).collect();
        if seg_raw(ui, &mut at, &names) { st.cl_filter = order[at]; }
        if wide {
            search_field(ui, &mut st.cl_query, "Filter by name, IP or MAC", 240.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| right(ui, st));
        }
    });
    if !wide {
        ui.horizontal_wrapped(|ui| {
            search_field(ui, &mut st.cl_query, "Filter by name, IP or MAC", 240.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| right(ui, st));
        });
    }
}

/// What the router knows about its home, above its list: few devices still make a full page.
fn figures(ui: &mut Ui, all: &[Value], status: &Value) {
    let count = |f: &dyn Fn(&Value) -> bool| all.iter().filter(|c| f(c)).count().to_string();
    kit::stat_tiles(ui, &[
        ("Clients online", count(&|c| c["online"] == true), trf("{} known to the router", &[&all.len().to_string()])),
        ("On the router's Wi-Fi", count(&|c| !c["wifi"].is_null()), tr("Signal and traffic are counted for these")),
        ("Fixed addresses", count(&|c| c["static_ip"].is_string()), tr("Reserved on the router")),
        ("Controlled", count(&|c| restricted(status, c)), tr("Paused, limited or scheduled")),
    ]);
}

fn list(ui: &mut Ui, sim: &mut Sim, st: &mut State, all: &[Value], status: &Value) {
    let p = pal(ui);
    body(ui, |ui| {
        if !st.sample {
            figures(ui, all, status);
            ui.add_space(6.0);
        }
        toolbar(ui, st, all, status);
        control::error_line(ui, st);
        ui.add_space(12.0);
        let shown = chosen(all, status, st.cl_filter, &st.cl_query, st.control.sort);
        if shown.is_empty() {
            card(ui, |ui| {
                let none = if all.is_empty() { "The router knows no devices yet" } else { "No matches" };
                empty_state(ui, Icon::Search, none, None);
            });
            return;
        }
        let width = ui.available_width() - 24.0;
        let cols = columns(all, width > 700.0);
        let total = if st.sample { "24h traffic" } else { "Since it joined" };
        let heads: Vec<(&str, f32)> = cols.iter().map(|(c, s)| {
            let name = match c { Col::Client => "Client", Col::Ip => "IP address", Col::Uplink => "Uplink", Col::Signal => "Signal", Col::Rate => "Live rate", Col::Total => total, Col::Mac => "MAC address", Col::Status => "Status" };
            (name, s * width)
        }).collect();
        let widths: Vec<f32> = heads.iter().map(|c| c.1).collect();
        header(ui, &heads);
        for c in shown {
            let mac = text(c, "mac");
            let paused = control::of(status, mac).is_some_and(|d| d["paused"] == true);
            let online = c["online"] == true;
            let device = st.sample.then(|| sim.devices.iter().position(|d| d.mac.eq_ignore_ascii_case(mac))).flatten();
            let resp = row(ui, mac, &widths, Sense::click(), |ui, i| match cols[i].0 {
                Col::Client => {
                    let (r, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                    icons::device_glyph(ui.painter(), r, super::router::glyph_of(text(c, "name")), ui.visuals().dark_mode);
                    ui.add_space(6.0);
                    let under = subtitle(c);
                    lines(ui, if under.is_empty() { 1 } else { 2 }, false, |ui| {
                        ui.horizontal(|ui| {
                            let name = fit(ui, text(c, "name"), 13.0, ui.available_width() - if paused { 70.0 } else { 16.0 });
                            ui.label(raw(name, 13.0, if online { p.ink } else { p.ink3 }).strong());
                            dot(ui, if online { p.ok } else { p.offline });
                            if paused { badge(ui, "Paused", p.bad, p.bad_soft); }
                        });
                        if !under.is_empty() { one_line(ui, under, 11.0, p.ink3); }
                    });
                }
                Col::Ip => lines(ui, if c["static_ip"].is_string() { 2 } else { 1 }, false, |ui| {
                    one_line(ui, Some(text(c, "ip")).filter(|s| !s.is_empty()).unwrap_or("—"), 12.5, p.blue);
                    if c["static_ip"].is_string() { ui.label(rt("Static IP", 11.0, p.ink3)); }
                }),
                Col::Uplink => {
                    let (top, under) = uplink(c);
                    lines(ui, if under.is_empty() { 1 } else { 2 }, false, |ui| {
                        one_line(ui, top, 12.5, p.ink);
                        if !under.is_empty() { one_line(ui, under, 11.0, p.ink3); }
                    });
                }
                Col::Signal => match c["wifi"]["signal_dbm"].as_i64() {
                    Some(dbm) => signal(ui, dbm),
                    None => one_line(ui, "—", 12.5, p.ink3),
                },
                Col::Rate => match rates(c) {
                    Some((u, d)) => {
                        // the figures come first: a narrow column has no room for both
                        if let Some(n) = device.filter(|_| ui.available_width() > 160.0) { sparkline(ui, sim, n); }
                        lines(ui, 2, false, |ui| { rl(ui, format!("↑ {}", fmt_rate(u)), 12.0, p.up); rl(ui, format!("↓ {}", fmt_rate(d)), 12.0, p.down); });
                    }
                    None => one_line(ui, "—", 12.5, p.ink3),
                },
                Col::Mac => one_line(ui, mac, 12.0, p.ink2),
                Col::Total => lines(ui, 1, true, |ui| one_line(ui, c["total_gb"].as_f64().map_or_else(|| "—".into(), |g| fmt_gb(g as f32)), 12.5, p.ink)),
                Col::Status => lines(ui, 1, true, |ui| {
                    if online { badge(ui, "Online", p.ok, p.ok_soft) } else { badge(ui, "Offline", p.ink3, p.subtle) }
                }),
            });
            if resp.clicked() { open(sim, st, mac); }
        }
        if !st.sample && !all.iter().any(|c| rates(c).is_some()) {
            ui.add_space(10.0);
            muted(ui, "Speeds and traffic are counted only for devices on the router's own Wi-Fi.");
        }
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
