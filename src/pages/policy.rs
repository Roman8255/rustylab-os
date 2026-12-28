//! Security & policy: the zone matrix, all policies in one table, and per-device limits. Laid
use super::body;
use super::control::{self, ask};
use crate::i18n::{tr, trf};
use crate::sim::Sim;
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::{search_field, select, table_header, table_row, text_input, toggle};
use crate::State;
use egui::Ui;
use serde_json::{json, Value};
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(10);

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn items<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map(Vec::as_slice).unwrap_or(&[])
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Cell { Same, Allowed, Limited, Blocked }

/// What traffic from one zone to another meets: the forwarding, and rules that open or close ports.
pub(super) fn cell(zones: &Value, src: &str, dest: &str) -> Cell {
    if src == dest { return Cell::Same; }
    let open = items(zones, "forwardings").iter().any(|f| f[0] == src && f[1] == dest);
    let rules: Vec<&Value> = items(zones, "rules").iter().filter(|r| r["enabled"] == true && r["src"] == src && r["dest"] == dest && !text(r, "id").starts_with("rustylab_pause_")).collect();
    // a rule about one device or address says nothing about the whole zone
    let all_ports = |r: &&&Value| r["narrow"] != true && text(r, "port").is_empty() && matches!(text(r, "proto"), "" | "all");
    let accept = |r: &&Value| text(r, "action") == "ACCEPT";
    if rules.iter().filter(|r| all_ports(r)).any(|r| !accept(r)) { return Cell::Blocked; }
    let exceptions = rules.iter().any(|r| accept(r) != open);
    match (open || rules.iter().filter(|r| all_ports(r)).any(|r| accept(r)), exceptions) {
        (_, true) => Cell::Limited,
        (true, false) => Cell::Allowed,
        (false, false) => Cell::Blocked,
    }
}

/// A device policy in words.
pub(super) fn describe(policy: &Value) -> String {
    let mut all = Vec::new();
    for (k, label) in [("down", "Download {} Mbps"), ("up", "Upload {} Mbps")] {
        if let Some(v) = policy[k].as_u64().filter(|v| *v > 0) {
            all.push(trf(label, &[&v.to_string()]));
        }
    }
    let hours: u32 = items(policy, "week").iter().filter_map(Value::as_u64).map(|d| d.count_ones()).sum();
    if hours > 0 {
        all.push(trf("Offline {} hours a week", &[&hours.to_string()]));
    }
    if all.is_empty() { "—".into() } else { all.join(" · ") }
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State, tab: usize) {
    let zones = ask(sim, st, "/api/policy/zones", EVERY);
    let status = ask(sim, st, "/api/control/status", EVERY);
    let clients = ask(sim, st, "/api/clients", EVERY).unwrap_or_default();
    // `?mac=` opens that device's editor
    if let Some(mac) = st.route_mac.clone().filter(|_| st.control.editor.is_none()) {
        if let (Ok(status), Some(c)) = (&status, items(&clients, "clients").iter().find(|c| c["mac"] == mac.as_str())) {
            let policy = control::of(status, &mac).map_or(Value::Null, |d| d["policy"].clone());
            control::edit(st, &mac, text(c, "name"), &policy);
        }
    }
    let p = pal(ui);
    body(ui, |ui| {
        control::error_line(ui, st);
        let failed = |ui: &mut Ui, why: Option<String>| match why {
            Some(e) => { ui.label(raw(super::messages::error(&e), 13.0, p.bad)); }
            None => muted(ui, "Loading…"),
        };
        match tab {
            0 => match zones {
                Ok(z) => matrix(ui, st, &z),
                Err(why) => failed(ui, why),
            },
            1 => unified(ui, st, &zones.unwrap_or_default(), &status.unwrap_or_default(), &clients),
            _ => match status {
                Ok(s) => devices(ui, sim, st, &s, &clients),
                Err(why) => failed(ui, why),
            },
        }
    });
}

fn change(st: &mut State, what: String, body: Value) {
    control::question(st, "Change the firewall", what, "Apply", "/api/policy/zones", body, "zone.change", "firewall");
}

fn matrix(ui: &mut Ui, st: &mut State, z: &Value) {
    let p = pal(ui);
    let names: Vec<&str> = items(z, "zones").iter().map(|z| text(z, "name")).collect();
    ui.label(rt("Zone matrix", 18.0, p.ink).strong());
    muted(ui, "Rows are the source zone, columns the destination. Click a cell to filter the rules.");
    ui.add_space(12.0);
    egui::ScrollArea::horizontal().id_salt("matrix").show(ui, |ui| {
        egui::Grid::new("zones").spacing([10.0, 10.0]).min_col_width(100.0).show(ui, |ui| {
            ui.label("");
            for z in &names { ui.label(raw(*z, 12.5, p.ink3)); }
            ui.end_row();
            for src in &names {
                ui.label(raw(*src, 13.0, p.ink).strong());
                for dest in &names {
                    let (label, fg, bg) = match cell(z, src, dest) {
                        Cell::Same => ("Same zone", p.ink3, p.subtle),
                        Cell::Allowed => ("Allowed", p.ok, p.ok_soft),
                        Cell::Limited => ("Port limited", p.warn, p.subtle),
                        Cell::Blocked => ("Blocked", p.bad, p.bad_soft),
                    };
                    let picked = st.control.zone_pick.as_ref().is_some_and(|z| z.0 == *src && z.1 == *dest);
                    let line = if picked { egui::Stroke::new(1.5, p.blue) } else { egui::Stroke::NONE };
                    let b = egui::Button::new(rt(label, 12.5, fg).strong()).fill(bg).stroke(line).min_size(egui::vec2(96.0, 34.0));
                    if ui.add(b).clicked() {
                        st.control.zone_pick = (!picked).then(|| (src.to_string(), dest.to_string()));
                    }
                }
                ui.end_row();
            }
        });
    });
    ui.add_space(14.0);
    card(ui, |ui| {
        title(ui, "Zone rules");
        let pick = st.control.zone_pick.clone();
        let rules: Vec<&Value> = items(z, "rules").iter().filter(|r| pick.as_ref().is_none_or(|p| r["src"] == p.0.as_str() && r["dest"] == p.1.as_str())).collect();
        if rules.is_empty() { muted(ui, "No rules"); }
        for r in rules {
            ui.horizontal_wrapped(|ui| {
                let mut on = r["enabled"] == true;
                if ui.add_enabled_ui(r["own"] == true, |ui| toggle(ui, &mut on, "Active")).inner.changed() {
                    change(st, trf("Switch the rule {}?", &[text(r, "name")]), json!({"action": "toggle", "id": r["id"], "enabled": on}));
                }
                ui.label(raw(text(r, "name"), 13.0, p.ink).strong());
                ui.label(raw(format!("{} > {} · {} {} {}", text(r, "src"), text(r, "dest"), text(r, "action"), text(r, "proto"), text(r, "port")), 12.5, p.ink2));
                if r["own"] == true && link(ui, "Delete").clicked() {
                    change(st, trf("Delete the rule {}?", &[text(r, "name")]), json!({"action": "delete", "id": r["id"]}));
                }
            });
            hline(ui);
        }
        ui.add_space(8.0);
        ui.label(rt("Add zone rule", 13.0, p.ink).strong());
        ui.horizontal_wrapped(|ui| {
            let new = &mut st.control.new_rule;
            text_input(ui, &mut new.0, "Name", 160.0, false);
            let labels: Vec<&str> = names.clone();
            select(ui, "rule_src", &mut new.1, &labels, 90.0);
            ui.label(raw(">", 13.0, p.ink2));
            select(ui, "rule_dest", &mut new.2, &labels, 90.0);
            select(ui, "rule_action", &mut new.3, &["Block", "Allow"], 90.0);
            text_input(ui, &mut new.4, "Port (optional)", 120.0, false);
            if button(ui, "Add", true).clicked() {
                let (name, src, dest) = (new.0.trim().to_string(), names.get(new.1).copied().unwrap_or(""), names.get(new.2).copied().unwrap_or(""));
                let body = json!({"action": "add", "name": name, "src": src, "dest": dest, "target": if new.3 == 1 { "allow" } else { "block" }, "port": new.4.trim()});
                change(st, trf("Add the rule {}?", &[&name]), body);
            }
        });
        muted(ui, "A change of the firewall is taken back after 30 seconds unless you keep it.");
    });
}

fn name_of<'a>(clients: &'a Value, mac: &'a str) -> &'a str {
    items(clients, "clients").iter().find(|c| c["mac"] == mac).map_or(mac, |c| text(c, "name"))
}

fn unified(ui: &mut Ui, st: &mut State, zones: &Value, status: &Value, clients: &Value) {
    let p = pal(ui);
    ui.label(rt("Policy table", 18.0, p.ink).strong());
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        seg(ui, &mut st.control.kind, &["All", "Zones", "Devices"], false);
        search_field(ui, &mut st.control.search, "Search", 200.0);
    });
    ui.add_space(10.0);
    // name, type, applies to, action, status, device
    let mut rows: Vec<(String, &'static str, String, String, bool, Option<String>)> = Vec::new();
    if st.control.kind != 2 {
        for r in items(zones, "rules") {
            rows.push((text(r, "name").into(), "Zone", format!("{} > {}", text(r, "src"), text(r, "dest")), format!("{} {}", text(r, "action"), text(r, "port")), r["enabled"] == true, None));
        }
    }
    if st.control.kind != 1 {
        for d in items(status, "devices") {
            let mac = text(d, "mac");
            let paused = d["paused"] == true;
            if paused || d["policy"].is_object() {
                let action = if paused { tr("Pause internet") } else { describe(&d["policy"]) };
                rows.push((name_of(clients, mac).into(), "Device", mac.into(), action, paused || d["policy"]["enabled"] == true, Some(mac.into())));
            }
        }
    }
    let q = st.control.search.trim().to_lowercase();
    rows.retain(|r| q.is_empty() || format!("{} {} {}", r.0, r.2, r.3).to_lowercase().contains(&q));
    if rows.is_empty() {
        muted(ui, "No matches");
        return;
    }
    let width = (ui.available_width() - 24.0).max(560.0);
    let columns = [("Rule", width * 0.26), ("Type", width * 0.12), ("Applies to", width * 0.24), ("Action", width * 0.26), ("Status", width * 0.12)];
    let widths = columns.map(|c| c.1);
    table_header(ui, &columns);
    for (i, r) in rows.iter().enumerate() {
        let row = table_row(ui, i, &widths, |ui, c| match c {
            0 => { ui.add(egui::Label::new(raw(r.0.as_str(), 13.0, p.ink).strong()).truncate()); }
            1 => { ui.label(rt(r.1, 13.0, p.ink2)); }
            2 => { ui.add(egui::Label::new(raw(r.2.as_str(), 13.0, p.ink2)).truncate()); }
            3 => { ui.add(egui::Label::new(raw(r.3.as_str(), 13.0, p.ink2)).truncate()); }
            _ => if r.4 { badge(ui, "Active", p.ok, p.ok_soft) } else { badge(ui, "Off", p.ink3, p.subtle) },
        });
        if let (true, Some(mac)) = (row.clicked(), &r.5) {
            let policy = control::of(status, mac).map_or(Value::Null, |d| d["policy"].clone());
            control::edit(st, mac, &r.0, &policy);
        }
    }
}

fn devices(ui: &mut Ui, sim: &mut Sim, st: &mut State, status: &Value, clients: &Value) {
    let p = pal(ui);
    ui.label(rt("Device limits", 18.0, p.ink).strong());
    ui.add_space(8.0);
    search_field(ui, &mut st.control.search, "Search", 220.0);
    if status["watching"] != true {
        ui.horizontal_wrapped(|ui| {
            muted(ui, "New devices are not announced yet.");
            if button(ui, "Announce new devices", false).clicked() {
                control::send(sim, st, "/api/control/trust", json!({"mac": ""}));
            }
        });
    }
    let q = st.control.search.trim().to_lowercase();
    let all: Vec<&Value> = items(clients, "clients").iter().filter(|c| q.is_empty() || format!("{} {} {}", text(c, "name"), text(c, "ip"), text(c, "mac")).to_lowercase().contains(&q)).collect();
    let configured = |c: &&&Value| control::of(status, text(c, "mac")).is_some_and(|d| d["paused"] == true || d["policy"].is_object());
    for (heading, set) in [("Configured devices", true), ("Other devices", false)] {
        let group: Vec<&&Value> = all.iter().filter(|c| configured(c) == set).collect();
        if group.is_empty() { continue; }
        ui.add_space(10.0);
        card(ui, |ui| {
            title(ui, heading);
            for c in group {
                let (mac, name) = (text(c, "mac"), text(c, "name"));
                let d = control::of(status, mac);
                ui.horizontal_wrapped(|ui| {
                    ui.label(raw(name, 13.0, p.ink).strong());
                    if d.is_some_and(|d| d["paused"] == true) {
                        badge(ui, "Paused", p.bad, p.bad_soft);
                    }
                    let policy = d.map_or(Value::Null, |d| d["policy"].clone());
                    if policy.is_object() {
                        ui.label(raw(describe(&policy), 12.5, p.ink2));
                        if policy["enabled"] != true { badge(ui, "Off", p.ink3, p.subtle); }
                    }
                    if link(ui, "Edit").clicked() {
                        control::edit(st, mac, name, &policy);
                    }
                    if set && link(ui, "Restore").clicked() {
                        control::send(sim, st, "/api/control/device", json!({"mac": mac, "action": "release"}));
                    }
                });
                hline(ui);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_matrix_tells_open_limited_and_closed() {
        let z = json!({"forwardings": [["lan", "wan"]], "rules": [{"enabled": true, "src": "iot", "dest": "lan", "action": "ACCEPT", "port": "445", "proto": "tcp"},
            {"enabled": false, "src": "lan", "dest": "wan", "action": "REJECT", "port": "25"}]});
        assert_eq!(cell(&z, "lan", "lan"), Cell::Same);
        assert_eq!(cell(&z, "lan", "wan"), Cell::Allowed);
        assert_eq!(cell(&z, "iot", "lan"), Cell::Limited);
        assert_eq!(cell(&z, "wan", "lan"), Cell::Blocked);
        let one = json!({"forwardings": [["lan", "wan"]], "rules": [{"id": "rustylab_pause_1", "enabled": true, "src": "lan", "dest": "wan", "action": "REJECT", "narrow": true}]});
        assert_eq!(cell(&one, "lan", "wan"), Cell::Allowed);
        assert_eq!(describe(&json!({"down": 20, "week": [3, 0, 0, 0, 0, 0, 0]})), "Download 20 Mbps · Offline 2 hours a week");
    }
}
