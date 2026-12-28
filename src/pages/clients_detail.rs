//! connected, its traffic, what can be done with it and what the router knows about it.
use super::*;
use crate::widgets_controls::text_input;

pub(super) fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State, c: &Value, status: &Value) {
    let (mac, name, ip) = (text(c, "mac").to_string(), text(c, "name").to_string(), text(c, "ip").to_string());
    if st.control.fields.0 != mac {
        st.control.fields = (mac.clone(), name.clone(), c["static_ip"].as_str().unwrap_or(&ip).to_string());
    }
    let ping = ask(sim, st, "/api/clients/ping", EVERY).unwrap_or_default();
    let ping = (ping["mac"] == mac.as_str()).then_some(ping);
    body(ui, |ui| {
        if link(ui, "< All clients").clicked() { st.cl_sel = None; st.route_client = None; return; }
        control::error_line(ui, st);
        ui.add_space(10.0);
        head(ui, sim, st, c, status);
        ui.add_space(14.0);
        path(ui, st, c, ping.as_ref());
        ui.add_space(12.0);
        traffic(ui, sim, st, c);
        ui.add_space(12.0);
        let width = ui.available_width();
        if width < 820.0 {
            controls(ui, sim, st, c, status, ping.as_ref());
            ui.add_space(12.0);
            profile(ui, c);
            return;
        }
        let left = ((width - 12.0) * 0.6).floor();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.allocate_ui_with_layout(vec2(left, 0.0), Layout::top_down(Align::Min), |ui| controls(ui, sim, st, c, status, ping.as_ref()));
            ui.allocate_ui_with_layout(vec2(width - 12.0 - left, 0.0), Layout::top_down(Align::Min), |ui| profile(ui, c));
        });
    });
}

fn band_text(c: &Value) -> String {
    if !c["wifi"].is_null() {
        let band = text(&c["wifi"], "band");
        return if band.is_empty() { "Wi-Fi".into() } else { band.into() };
    }
    if c["port"].is_u64() { tr("Wired") } else { tr("Home network") }
}

/// Name, state and address; the figures the router has stand at the right.
fn head(ui: &mut Ui, sim: &mut Sim, st: &mut State, c: &Value, status: &Value) {
    let p = pal(ui);
    let (mac, name, ip) = (text(c, "mac"), text(c, "name"), text(c, "ip"));
    let device = control::of(status, mac);
    let mut figures: Vec<(&str, String)> = Vec::new();
    if let Some(dbm) = c["wifi"]["signal_dbm"].as_i64() { figures.push(("Signal", format!("{dbm} dBm"))); }
    if let Some(g) = c["total_gb"].as_f64() { figures.push((if st.sample { "24h traffic" } else { "Since it joined" }, fmt_gb(g as f32))); }
    if let Some((u, d)) = rates(c) { figures.push(("Live rate", format!("↑ {}   ↓ {}", fmt_rate(u), fmt_rate(d)))); }
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
        icons::device_glyph(ui.painter(), r, super::super::router::glyph_of(name), ui.visuals().dark_mode);
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                // badges as tall as their text, not as a button
                ui.spacing_mut().interact_size.y = 14.0;
                ui.label(raw(name, 18.0, p.ink).strong());
                if c["online"] == true { badge(ui, "Online", p.ok, p.ok_soft) } else { badge(ui, "Offline", p.ink3, p.subtle) }
                badge(ui, &band_text(c), p.ink2, p.subtle);
                if c["static_ip"].is_string() { badge(ui, "Static IP", p.blue, p.blue_soft) }
                if device.is_some_and(|d| d["paused"] == true) { badge(ui, "Paused", p.bad, p.bad_soft) }
                if device.is_some_and(|d| d["policy"]["enabled"] == true) { badge(ui, "Limits on", p.warn, p.warn_soft) }
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                for s in [ip, mac] {
                    if !s.is_empty() { ui.label(raw(s, 12.0, p.ink3)); }
                }
                if link(ui, "Latency test").clicked() {
                    control::send(sim, st, "/api/clients/ping", json!({"mac": mac}));
                }
            });
        });
        // beside the name when there is room for them
        if ui.available_width() > 130.0 * figures.len() as f32 + 60.0 {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for (label, value) in figures.iter().rev() {
                    let width = text_width(ui, value, 13.0).max(text_width(ui, &tr(label), 11.0)) + 16.0;
                    ui.allocate_ui_with_layout(vec2(width, 40.0), Layout::top_down(Align::Max), |ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        ui.label(rt(*label, 11.0, p.ink3));
                        rl(ui, value.as_str(), 13.0, p.ink);
                    });
                    ui.add_space(14.0);
                }
            });
        }
    });
}

/// The way of the device out: the device, the router, the internet.
fn path(ui: &mut Ui, st: &State, c: &Value, ping: Option<&Value>) {
    let online = c["online"] == true;
    let access = match c["wifi"]["signal_dbm"].as_i64() {
        Some(dbm) => format!("{} · {dbm} dBm", band_text(c)),
        None => band_text(c),
    };
    let answered = ping.and_then(|v| v["avg"].as_f64()).map(|v| format!("{v:.1} ms"));
    card(ui, |ui| {
        let p = pal(ui);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 92.0), Sense::hover());
        let xs = [r.left() + r.width() * 0.12, r.center().x, r.right() - r.width() * 0.12];
        let nodes = [(text(c, "name").to_string(), text(c, "ip").to_string(), online), (st.title().to_string(), tr("Router"), true), (tr("Internet"), String::new(), true)];
        let y = r.top() + 24.0;
        for (i, label) in [access, String::new()].into_iter().enumerate() {
            let (a, b) = (xs[i] + 34.0, xs[i + 1] - 34.0);
            let line = if i == 0 && !online { p.hairline } else { p.border_strong };
            ui.painter().line_segment([pos2(a, y), pos2(b, y)], Stroke::new(1.5, line));
            let label = match (&answered, i) { (Some(ms), 0) => format!("{label} · {ms}"), _ => label };
            if !label.is_empty() {
                let color = if online { p.ok } else { p.ink3 };
                let galley = ui.painter().layout_no_wrap(label, egui::FontId::proportional(11.0), color);
                let at = Rect::from_center_size(pos2((a + b) / 2.0, y), galley.size() + vec2(12.0, 4.0));
                ui.painter().rect_filled(at, 4.0, p.surface);
                ui.painter().galley(at.min + vec2(6.0, 2.0), galley, color);
            }
        }
        for (i, (name, under, up)) in nodes.into_iter().enumerate() {
            let icon = Rect::from_center_size(pos2(xs[i], y), vec2(44.0, 44.0));
            match i {
                0 => icons::device_glyph(ui.painter(), icon, super::super::router::glyph_of(&name), ui.visuals().dark_mode),
                1 => icons::device_glyph(ui.painter(), icon, icons::Kind::Ap, ui.visuals().dark_mode),
                _ => {
                    ui.painter().rect_filled(icon, 9.0, p.subtle);
                    icons::draw(ui.painter(), Icon::Globe, icon.shrink(11.0), p.ink2);
                }
            }
            let cell = r.width() * 0.22;
            let name = fit(ui, &name, 13.0, cell - 16.0);
            let shown = ui.painter().text(pos2(xs[i], y + 40.0), egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(13.0), p.ink);
            if i == 0 {
                ui.painter().circle_filled(pos2(shown.left() - 9.0, shown.center().y), 3.0, if up { p.ok } else { p.offline });
            }
            ui.painter().text(pos2(xs[i], y + 58.0), egui::Align2::CENTER_CENTER, under, egui::FontId::proportional(11.0), p.ink3);
        }
    });
}

/// The chart of the sample home; a router tells only the speed of now, and only over its Wi-Fi.
fn traffic(ui: &mut Ui, sim: &mut Sim, st: &mut State, c: &Value) {
    let p = pal(ui);
    if let Some(i) = st.cl_sel.filter(|i| st.sample && *i < sim.devices.len()) {
        let (u, d) = sim.device_rate(&sim.devices[i], sim.time);
        card(ui, |ui| {
            ui.horizontal(|ui| { title(ui, "Live traffic"); ui.with_layout(Layout::right_to_left(Align::Center), |ui| { rl(ui, format!("↓ {}", fmt_rate(d)), 12.5, p.down); rl(ui, format!("↑ {}", fmt_rate(u)), 12.5, p.up); }); });
            ui.add_space(6.0);
            let dv = &sim.devices[i];
            let (seed, bu, bd, paused) = (dv.seed, dv.up, dv.down, dv.paused);
            mirror_chart(ui, sim, move |_s, t| {
                if paused { return (0.0, 0.0) }
                let f = 0.35 + hash(t.floor() as u64 * 13 + seed) * 1.3;
                (bu * f, bd * f)
            }, 130.0, true);
        });
        return;
    }
    let Some((u, d)) = rates(c) else {
        let why = if c["wifi"].is_null() { "Speeds and traffic are counted only for devices on the router's own Wi-Fi." } else { "The router does not report the speed of this device now." };
        return kit::unavailable(ui, Icon::Traffic, "No live traffic for this device", why, &[]);
    };
    card(ui, |ui| {
        title(ui, "Live traffic");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            rl(ui, format!("↑ {}", fmt_rate(u)), 20.0, p.up);
            ui.add_space(20.0);
            rl(ui, format!("↓ {}", fmt_rate(d)), 20.0, p.down);
        });
        muted(ui, "The router keeps no speed history for a single device.");
    });
}

/// One setting of the controls card: its name at the left, what changes it at the right.
fn setting(ui: &mut Ui, label: &str, right: impl FnOnce(&mut Ui)) {
    let p = pal(ui);
    hline(ui);
    ui.horizontal(|ui| {
        ui.set_min_height(34.0);
        ui.label(rt(label, 13.0, p.ink));
        ui.with_layout(Layout::right_to_left(Align::Center), right);
    });
}

fn controls(ui: &mut Ui, sim: &mut Sim, st: &mut State, c: &Value, status: &Value, ping: Option<&Value>) {
    let p = pal(ui);
    let (mac, name) = (text(c, "mac"), text(c, "name"));
    card(ui, |ui| {
        title(ui, "Device controls");
        ui.add_space(6.0);
        setting(ui, "Name", |ui| {
            if button(ui, "Rename", false).clicked() {
                let new = st.control.fields.1.trim().to_string();
                control::send(sim, st, "/api/clients/alias", json!({"mac": mac, "name": new}));
            }
            text_input(ui, &mut st.control.fields.1, "Name", 200.0, false);
        });
        setting(ui, "Static IP", |ui| {
            if button(ui, "Save", false).clicked() {
                let to = st.control.fields.2.trim().to_string();
                let host = text(c, "hostname").to_string();
                control::question(st, "Static IP", trf("Give {} the address {}?", &[name, &to]), "Save", "/api/clients/static", json!({"mac": mac, "ip": to, "name": host}), "config.apply", mac);
            }
            text_input(ui, &mut st.control.fields.2, "IP address", 140.0, false);
            if c["static_ip"].is_string() && link(ui, "Remove").clicked() {
                control::question(st, "Static IP", trf("Remove the fixed address of {}?", &[name]), "Remove", "/api/clients/static", json!({"mac": mac, "ip": ""}), "config.apply", mac);
            }
        });
        hline(ui);
        control::pause_controls(ui, sim, st, status, mac, name);
        setting(ui, "Speed limit and schedule", |ui| {
            if button(ui, "Edit", false).clicked() {
                let policy = control::of(status, mac).map_or(Value::Null, |d| d["policy"].clone());
                control::edit(st, mac, name, &policy);
            }
            let policy = control::of(status, mac).map(|d| &d["policy"]).filter(|p| p["enabled"] == true);
            let now = policy.map_or_else(|| tr("Off"), super::super::policy::describe);
            ui.add(egui::Label::new(raw(now, 12.0, p.ink3)).truncate());
        });
        setting(ui, "Wake-on-LAN", |ui| {
            if button(ui, "Wake", false).clicked() {
                control::send(sim, st, "/api/clients/wol", json!({"mac": mac}));
            }
        });
        setting(ui, "Latency test", |ui| {
            if button(ui, "Test", false).clicked() {
                control::send(sim, st, "/api/clients/ping", json!({"mac": mac}));
            }
            if let Some(v) = ping {
                let ms = |k: &str| v[k].as_f64().map_or_else(|| "—".into(), |v| format!("{v:.1} ms"));
                ui.label(raw(format!("min {} · avg {} · max {}", ms("min"), ms("avg"), ms("max")), 12.0, p.ink3));
                ui.label(raw(trf("{} of {} answered", &[&v["received"].to_string(), &v["sent"].to_string()]), 12.0, p.ink));
            }
        });
    });
}

fn profile(ui: &mut Ui, c: &Value) {
    card(ui, |ui| {
        title(ui, "Device profile");
        ui.add_space(6.0);
        let dash = |s: &str| if s.is_empty() { "—".to_string() } else { s.to_string() };
        let (top, under) = uplink(c);
        let mut rows = vec![("IP address", dash(text(c, "ip"))), ("MAC address", text(c, "mac").to_string()), ("Hostname", dash(text(c, "hostname")))];
        if let Some(model) = c["model"].as_str() { rows.push(("Model", model.to_string())); }
        rows.push(("Access", if c["wifi"].is_null() && c["port"].is_null() { under } else { top }));
        if let Some(dbm) = c["wifi"]["signal_dbm"].as_i64() { rows.push(("Signal", format!("{dbm} dBm"))); }
        let link_rate = |k: &str| c["wifi"][k].as_f64();
        if let (Some(rx), Some(tx)) = (link_rate("rx_mbps"), link_rate("tx_mbps")) {
            rows.push(("Link rate", format!("{rx:.0} / {tx:.0} Mbps")));
        }
        rows.push(("Static IP", c["static_ip"].as_str().map_or_else(|| tr("None"), str::to_string)));
        for (label, value) in rows {
            hline(ui);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 30.0), Layout::top_down(Align::Min), |ui| {
                ui.add_space(3.0);
                kv(ui, label, raw_val(ui, value));
            });
        }
    });
}
