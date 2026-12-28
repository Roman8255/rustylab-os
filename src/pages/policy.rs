//! Security & policy: the zone matrix, all policies in one table, and per-device limits. Laid
use super::control::{self, ask};
use super::{body, kit};
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::sim::Sim;
use crate::theme::{fs, pal, r};
use crate::widgets::*;
use crate::widgets_controls::{empty_state, search_field, select, table_header, table_row, text_input, toggle};
use crate::State;
use egui::{pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, Sense, Stroke, StrokeKind, Ui};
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

/// Hours a week the schedule keeps a device offline.
fn week_hours(policy: &Value) -> u32 {
    items(policy, "week").iter().filter_map(Value::as_u64).map(|d| d.count_ones()).sum()
}

/// A device policy in words.
pub(super) fn describe(policy: &Value) -> String {
    let mut all = Vec::new();
    for (k, label) in [("down", "Download {} Mbps"), ("up", "Upload {} Mbps")] {
        if let Some(v) = policy[k].as_u64().filter(|v| *v > 0) {
            all.push(trf(label, &[&v.to_string()]));
        }
    }
    let hours = week_hours(policy);
    if hours > 0 {
        all.push(trf("Offline {} hours a week", &[&hours.to_string()]));
    }
    if all.is_empty() { "—".into() } else { all.join(" · ") }
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State, tab: usize) {
    let zones = ask(sim, st, "/api/policy/zones", EVERY);
    let status = ask(sim, st, "/api/control/status", EVERY);
    let listed = ask(sim, st, "/api/clients", EVERY);
    let clients = listed.clone().unwrap_or_default();
    // `?mac=` opens that device's editor
    if let Some(mac) = st.route_mac.clone() {
        st.control.picked = mac.to_uppercase();
        if let (None, Ok(status), Some(c)) = (&st.control.editor, &status, items(&clients, "clients").iter().find(|c| text(c, "mac").eq_ignore_ascii_case(&mac))) {
            let policy = control::of(status, &mac).map_or(Value::Null, |d| d["policy"].clone());
            control::edit(st, &mac, text(c, "name"), &policy);
        }
    }
    match tab {
        0 => body(ui, |ui| {
            control::error_line(ui, st);
            match &zones {
                Ok(z) => matrix(ui, st, z),
                Err(why) => failed(ui, why),
            }
        }),
        1 => body(ui, |ui| {
            control::error_line(ui, st);
            unified(ui, st, &zones, &status, &clients);
        }),
        _ => match status.as_ref().and_then(|s| listed.as_ref().map(|_| s)) {
            Ok(s) => devices(ui, sim, st, s, &clients),
            Err(why) => body(ui, |ui| {
                control::error_line(ui, st);
                failed(ui, why);
            }),
        },
    }
}

/// What is shown instead of a page while its answer is on the way, or did not come.
fn failed(ui: &mut Ui, why: &Option<String>) {
    let p = pal(ui);
    match why {
        Some(e) => { ui.label(raw(super::messages::error(e), 13.0, p.bad)); }
        None => muted(ui, "Loading…"),
    }
}

fn change(st: &mut State, what: String, body: Value) {
    control::question(st, "Change the firewall", what, "Apply", "/api/policy/zones", body, "zone.change", "firewall");
}

/// The rules of the firewall without those that pause one device.
fn zone_rules(zones: &Value) -> impl Iterator<Item = &Value> {
    items(zones, "rules").iter().filter(|r| !text(r, "id").starts_with("rustylab_pause_"))
}

/// Is the rule about traffic from `src` to `dest`?
fn between(rule: &Value, src: &str, dest: &str) -> bool {
    rule["src"] == src && rule["dest"] == dest
}

/// The word of a rule's target and whether it lets traffic pass; other targets stay as they are.
fn action(target: &str) -> (&str, Option<bool>) {
    match target {
        "ACCEPT" => ("Allow", Some(true)),
        "REJECT" | "DROP" => ("Block", Some(false)),
        other => (other, None),
    }
}

/// Protocol and ports of a rule. Without a protocol the router means TCP and UDP.
fn ports(proto: &str, port: &str) -> String {
    let proto = match proto {
        "" | "tcp udp" | "tcpudp" => "TCP/UDP".into(),
        "all" => String::new(),
        other => other.to_uppercase(),
    };
    match (proto.is_empty(), port.is_empty()) {
        (true, true) => "ALL".into(),
        (false, true) => proto,
        (true, false) => port.replace(' ', " / "),
        (false, false) => format!("{proto} {}", port.replace(' ', " / ")),
    }
}

fn direction(rule: &Value) -> String {
    let dest = match text(rule, "dest") {
        "*" => tr("Any zone"),
        d => d.into(),
    };
    format!("{} › {dest}", text(rule, "src"))
}

/// A badge of its own height: in a table cell the shared one fills the whole row.
fn chip(ui: &mut Ui, s: &str, fg: Color32, bg: Color32) {
    let text = tr(s);
    let w = text_width(ui, &text, fs::XS);
    let (rect, _) = ui.allocate_exact_size(vec2(w + 14.0, 20.0), Sense::hover());
    ui.painter().rect_filled(rect, f32::from(r::XS), bg);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(fs::XS), fg);
}

fn action_badge(ui: &mut Ui, target: &str) {
    let p = pal(ui);
    let (word, passes) = action(target);
    let (fg, bg) = match passes {
        Some(true) => (p.ok, p.ok_soft),
        Some(false) => (p.bad, p.bad_soft),
        None => (p.ink2, p.subtle),
    };
    chip(ui, word, fg, bg);
}

/// One line of text in a painted cell, cut to the width.
fn paint(ui: &Ui, at: egui::Pos2, align: Align2, s: &str, size: f32, color: Color32, width: f32) {
    let cut = fit(ui, s, size, width);
    ui.painter().text(at, align, cut, FontId::proportional(size), color);
}

/// A box of the matrix: a line of text and a quieter one under it.
fn boxed(ui: &Ui, rect: Rect, fill: Color32, line: Color32, center: bool, first: (&str, Color32), second: &str) {
    let p = pal(ui);
    ui.painter().rect(rect, f32::from(r::SM), fill, Stroke::new(1.0, line), StrokeKind::Inside);
    let (x, align) = if center { (rect.center().x, Align2::CENTER_CENTER) } else { (rect.left() + 12.0, Align2::LEFT_CENTER) };
    let width = rect.width() - 16.0;
    if second.is_empty() {
        paint(ui, pos2(x, rect.center().y), align, first.0, 12.5, first.1, width);
    } else {
        paint(ui, pos2(x, rect.center().y - 7.5), align, first.0, 12.5, first.1, width);
        paint(ui, pos2(x, rect.center().y + 8.5), align, second, fs::XS, p.ink3, width);
    }
}

/// What the colours mean; `reverse` for a layout that fills from the right.
fn legend(ui: &mut Ui, reverse: bool) {
    let p = pal(ui);
    let mut all = [("Allowed", p.ok, p.ok_soft), ("Port limited", p.blue, p.blue_soft), ("Blocked", p.bad, p.bad_soft)];
    if reverse {
        all.reverse();
    }
    for (label, fg, bg) in all {
        let dot = |ui: &mut Ui| {
            let (r, _) = ui.allocate_exact_size(vec2(10.0, 14.0), Sense::hover());
            ui.painter().circle(r.center(), 4.5, bg, Stroke::new(1.0, fg.gamma_multiply(0.6)));
        };
        if !reverse {
            dot(ui);
        }
        ui.label(rt(label, 12.0, p.ink2));
        if reverse {
            dot(ui);
        }
        ui.add_space(8.0);
    }
}

fn zone_note(name: &str) -> String {
    match name {
        "lan" => tr("Home network"),
        "wan" => tr("Internet"),
        _ => String::new(),
    }
}

/// The coloured table of what may pass from which zone to which. A click picks a pair.
fn grid(ui: &mut Ui, st: &mut State, z: &Value, names: &[&str]) {
    let p = pal(ui);
    let (gap, first, head, high) = (6.0, 160.0, 34.0, 46.0);
    let n = names.len().max(1) as f32;
    let ring = 3.0;
    let column = ((ui.available_width() - first - gap * n - ring) / n).max(116.0);
    let size = vec2(first + n * (column + gap) + ring, head + n * (high + gap) + ring);
    egui::ScrollArea::horizontal().id_salt("matrix").show(ui, |ui| {
        let (all, _) = ui.allocate_exact_size(size, Sense::hover());
        let x = |i: usize| all.left() + first + gap + i as f32 * (column + gap);
        let y = |i: usize| all.top() + head + gap + i as f32 * (high + gap);
        paint(ui, pos2(all.left() + 8.0, all.top() + head / 2.0), Align2::LEFT_CENTER, &tr("From (rows) to (columns)"), 12.0, p.ink3, first);
        for (i, name) in names.iter().enumerate() {
            let top = Rect::from_min_size(pos2(x(i), all.top()), vec2(column, head));
            boxed(ui, top, p.subtle, Color32::TRANSPARENT, true, (name, p.ink2), "");
            let side = Rect::from_min_size(pos2(all.left(), y(i)), vec2(first, high));
            boxed(ui, side, p.subtle, Color32::TRANSPARENT, false, (name, p.ink), &zone_note(name));
        }
        for (i, src) in names.iter().enumerate() {
            for (j, dest) in names.iter().enumerate() {
                let rect = Rect::from_min_size(pos2(x(j), y(i)), vec2(column, high));
                let state = cell(z, src, dest);
                if state == Cell::Same {
                    boxed(ui, rect, p.subtle.gamma_multiply(0.6), p.hairline, true, ("—", p.ink3), "");
                    continue;
                }
                let (label, fg, bg) = match state {
                    Cell::Allowed => (tr("Allowed"), p.ok, p.ok_soft),
                    Cell::Limited => (tr("Port limited"), p.blue, p.blue_soft),
                    _ => (tr("Blocked"), p.bad, p.bad_soft),
                };
                let count = zone_rules(z).filter(|r| r["enabled"] == true && between(r, src, dest)).count();
                let note = if count > 0 {
                    trf("Rules: {}", &[&count.to_string()])
                } else if state == Cell::Allowed {
                    tr("Forwarding")
                } else {
                    tr("No forwarding")
                };
                let picked = st.control.zone_pick.as_ref().is_some_and(|z| z.0 == *src && z.1 == *dest);
                let resp = ui.interact(rect, ui.scope_id().with(("zone", i, j)), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), format!("{src} › {dest}: {label}")));
                boxed(ui, rect, bg, fg.gamma_multiply(if resp.hovered() { 0.6 } else { 0.28 }), true, (&label, fg), &note);
                if picked {
                    ui.painter().rect_stroke(rect.expand(2.0), f32::from(r::SM) + 2.0, Stroke::new(2.0, p.blue), StrokeKind::Outside);
                }
                focus_ring(ui, rect, f32::from(r::SM), &resp);
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    st.control.zone_pick = (!picked).then(|| (src.to_string(), dest.to_string()));
                    prefill(st, names);
                }
            }
        }
    });
}

/// The new rule is for the picked pair; without one, from the home network to the internet.
fn prefill(st: &mut State, names: &[&str]) {
    let at = |name: &str, other: usize| names.iter().position(|n| *n == name).unwrap_or(other);
    let (src, dest) = st.control.zone_pick.as_ref().map_or(("lan", "wan"), |p| (&p.0, &p.1));
    (st.control.new_rule.1, st.control.new_rule.2) = (at(src, 0), at(dest, 0));
}

fn add_form(ui: &mut Ui, st: &mut State, names: &[&str]) {
    let p = pal(ui);
    egui::Frame::new().fill(p.surface).stroke(Stroke::new(1.0, p.hairline)).corner_radius(r::PANEL).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(rt("Add zone rule", fs::BASE, p.ink).strong());
            let new = &mut st.control.new_rule;
            text_input(ui, &mut new.0, "Name", 200.0, false);
            select(ui, "rule_src", &mut new.1, names, 90.0);
            ui.label(raw("›", 13.0, p.ink2));
            select(ui, "rule_dest", &mut new.2, names, 90.0);
            select(ui, "rule_action", &mut new.3, &["Block", "Allow"], 110.0);
            text_input(ui, &mut new.4, "Port (optional)", 130.0, false);
            let name = new.0.trim().to_string();
            if ui.add_enabled_ui(!name.is_empty(), |ui| button(ui, "Add", true)).inner.clicked() {
                let (src, dest) = (names.get(new.1).copied().unwrap_or(""), names.get(new.2).copied().unwrap_or(""));
                let body = json!({"action": "add", "name": name, "src": src, "dest": dest, "target": if new.3 == 1 { "allow" } else { "block" }, "port": new.4.trim()});
                st.control.adding = false;
                change(st, trf("Add the rule {}?", &[&name]), body);
            }
            if button(ui, "Cancel", false).clicked() {
                st.control.adding = false;
            }
        });
        muted(ui, "A change of the firewall is taken back after 30 seconds unless you keep it.");
    });
}

fn matrix(ui: &mut Ui, st: &mut State, z: &Value) {
    let names: Vec<&str> = items(z, "zones").iter().map(|z| text(z, "name")).collect();
    let wide = ui.available_width() >= 760.0;
    let count = trf("Zones: {}", &[&names.len().to_string()]);
    let mut open = false;
    kit::section_head(ui, "Zone firewall matrix", &count, |ui| {
        if button(ui, "Add zone rule", true).clicked() {
            open = true;
        }
        if wide {
            ui.add_space(12.0);
            legend(ui, true);
        }
    });
    if !wide {
        ui.horizontal_wrapped(|ui| legend(ui, false));
    }
    ui.add_space(6.0);
    grid(ui, st, z, &names);
    muted(ui, "Rows are the source zone, columns the destination. Click a cell to filter the rules.");
    if open {
        st.control.adding = true;
        prefill(st, &names);
    }
    if st.control.adding {
        ui.add_space(12.0);
        add_form(ui, st, &names);
    }
    ui.add_space(16.0);
    hline(ui);
    ui.add_space(12.0);
    rules(ui, st, z, &names);
}

/// The rules between zones, all of them or those of the picked pair.
fn rules(ui: &mut Ui, st: &mut State, z: &Value, names: &[&str]) {
    let p = pal(ui);
    let pick = st.control.zone_pick.clone();
    let shown: Vec<&Value> = zone_rules(z).filter(|r| pick.as_ref().is_none_or(|p| between(r, &p.0, &p.1))).collect();
    ui.horizontal_wrapped(|ui| {
        let head = match &pick {
            Some((src, dest)) => trf("Rules from {} to {}", &[src, dest]),
            None => trf("All zone rules ({})", &[&shown.len().to_string()]),
        };
        ui.label(raw(head, fs::BASE, p.ink).strong());
        if pick.is_some() {
            if link(ui, "Clear selection").clicked() {
                st.control.zone_pick = None;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Add a rule for this pair", false).clicked() {
                    st.control.adding = true;
                    prefill(st, names);
                }
            });
        }
    });
    ui.add_space(6.0);
    egui::ScrollArea::horizontal().id_salt("rules").show(ui, |ui| {
        let width = (ui.available_width() - 24.0).max(680.0);
        // the switch and the delete button always fit
        let last = 88.0;
        let columns = [("Rule name", 0.33), ("Zone direction", 0.20), ("Action", 0.13), ("Protocol & port", 0.22), ("Status", 0.12), ("Switch", 0.0)].map(|(n, s)| (n, if s > 0.0 { s * (width - last) } else { last }));
        let widths = columns.map(|c| c.1);
        table_header(ui, &columns);
        if shown.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(18.0);
                muted(ui, if pick.is_some() { "No rules for this pair; the forwarding between the zones decides." } else { "No rules between zones; the forwardings decide." });
                ui.add_space(18.0);
            });
            return;
        }
        for (i, rule) in shown.iter().enumerate() {
            let own = rule["own"] == true;
            let enabled = rule["enabled"] == true;
            let row = table_row(ui, i, &widths, |ui, c| match c {
                0 => { ui.add(egui::Label::new(raw(text(rule, "name"), 13.0, p.ink).strong()).truncate()); }
                1 => { ui.label(raw(direction(rule), 13.0, p.ink2)); }
                2 => action_badge(ui, text(rule, "action")),
                3 => { ui.add(egui::Label::new(raw(ports(text(rule, "proto"), text(rule, "port")), 12.5, p.ink2)).truncate()); }
                4 => if enabled { chip(ui, "Active", p.ok, p.ok_soft) } else { chip(ui, "Off", p.ink3, p.subtle) },
                _ => {
                    let mut on = enabled;
                    let switch = ui.add_enabled_ui(own, |ui| toggle(ui, &mut on, "Active")).inner;
                    if switch.on_disabled_hover_text(tr("Only rules made here can be changed.")).changed() {
                        change(st, trf("Switch the rule {}?", &[text(rule, "name")]), json!({"action": "toggle", "id": rule["id"], "enabled": on}));
                    }
                    if own && icon_action(ui, Icon::Close, Variant::Ghost, "Delete").clicked() {
                        change(st, trf("Delete the rule {}?", &[text(rule, "name")]), json!({"action": "delete", "id": rule["id"]}));
                    }
                }
            });
            if row.clicked() && names.contains(&text(rule, "src")) && names.contains(&text(rule, "dest")) {
                st.control.zone_pick = Some((text(rule, "src").into(), text(rule, "dest").into()));
                prefill(st, names);
            }
        }
    });
}

fn name_of<'a>(clients: &'a Value, mac: &'a str) -> &'a str {
    client(clients, mac).map_or(mac, |c| text(c, "name"))
}

fn client<'a>(clients: &'a Value, mac: &str) -> Option<&'a Value> {
    items(clients, "clients").iter().find(|c| text(c, "mac").eq_ignore_ascii_case(mac))
}

/// Has the device a pause, a limit or a schedule?
fn configured(device: &Value) -> bool {
    device["paused"] == true || device["policy"].is_object()
}

/// The badge of a device with restrictions.
fn state_badge(ui: &mut Ui, device: &Value) {
    let p = pal(ui);
    if device["paused"] == true {
        chip(ui, "Paused", p.bad, p.bad_soft);
    } else if device["lifted"].is_u64() {
        chip(ui, "Temporarily allowed", p.warn, p.warn_soft);
    } else if device["policy"]["enabled"] == true {
        chip(ui, "Limited", p.ok, p.ok_soft);
    } else if device["policy"].is_object() {
        chip(ui, "Off", p.ink3, p.subtle);
    }
}

struct PolicyRow {
    name: String,
    device: Option<Value>,
    kind: &'static str,
    applies: String,
    target: String,
    detail: String,
    enabled: bool,
}

/// Zone rules and restricted devices in one list.
fn policies(zones: &Value, status: &Value, clients: &Value) -> Vec<PolicyRow> {
    let zone = zone_rules(zones).map(|r| PolicyRow {
        name: text(r, "name").into(),
        device: None,
        kind: "Zone",
        applies: direction(r),
        target: text(r, "action").into(),
        detail: ports(text(r, "proto"), text(r, "port")),
        enabled: r["enabled"] == true,
    });
    let device = items(status, "devices").iter().filter(|d| configured(d)).map(|d| {
        let mac = text(d, "mac");
        let ip = client(clients, mac).map_or("", |c| text(c, "ip"));
        PolicyRow {
            name: name_of(clients, mac).into(),
            device: Some(d.clone()),
            kind: "Device",
            applies: if ip.is_empty() { mac.into() } else { ip.into() },
            target: String::new(),
            detail: if d["paused"] == true { tr("Pause internet") } else { describe(&d["policy"]) },
            enabled: d["paused"] == true || d["policy"]["enabled"] == true,
        }
    });
    zone.chain(device).collect()
}

/// Do the words match the name, what it applies to, the action or the MAC address?
fn matches(row: &PolicyRow, q: &str) -> bool {
    let mac = row.device.as_ref().map_or("", |d| text(d, "mac"));
    q.is_empty() || format!("{} {} {} {} {mac}", row.name, row.applies, action(&row.target).0, row.detail).to_lowercase().contains(q)
}

fn unified(ui: &mut Ui, st: &mut State, zones: &Result<Value, Option<String>>, status: &Result<Value, Option<String>>, clients: &Value) {
    let p = pal(ui);
    let none = Value::Null;
    let (z, s) = (zones.as_ref().unwrap_or(&none), status.as_ref().unwrap_or(&none));
    let all = policies(z, s, clients);
    let devices = all.iter().filter(|r| r.device.is_some()).count();
    let labels = [("All {}", all.len()), ("Zones {}", all.len() - devices), ("Devices {}", devices)].map(|(l, n)| trf(l, &[&n.to_string()]));
    ui.horizontal_wrapped(|ui| {
        seg_raw(ui, &mut st.control.kind, &labels.each_ref().map(String::as_str));
        search_field(ui, &mut st.control.search, "Search policy, device or zone", 260.0);
    });
    ui.add_space(12.0);
    let kind = st.control.kind;
    let wanted = [zones.as_ref().err().filter(|_| kind != 2), status.as_ref().err().filter(|_| kind != 1)];
    for why in wanted.into_iter().flatten() {
        failed(ui, why);
    }
    let of_kind: Vec<&PolicyRow> = all.iter().filter(|r| kind == 0 || (kind == 2) == r.device.is_some()).collect();
    let q = st.control.search.trim().to_lowercase();
    let rows: Vec<&&PolicyRow> = of_kind.iter().filter(|r| matches(r, &q)).collect();
    if rows.is_empty() {
        if !of_kind.is_empty() {
            empty_state(ui, Icon::Search, "No matches", None);
        } else if wanted.iter().all(Option::is_none) {
            match kind {
                _ if all.is_empty() => nothing(ui, z),
                2 => { empty_state(ui, Icon::Laptop, "No device has a pause, limit or schedule.", None); }
                _ => { empty_state(ui, Icon::Shield, "No zone rules", None); }
            }
        }
        return;
    }
    egui::ScrollArea::horizontal().id_salt("policies").show(ui, |ui| {
        let width = (ui.available_width() - 24.0).max(640.0);
        let state = ["Temporarily allowed", "Limited", "Paused", "Active"].iter().map(|l| text_width(ui, &tr(l), fs::XS) + 24.0).fold(0.0, f32::max);
        let columns = [("Policy name", 0.33), ("Type", 0.11), ("Applies to", 0.21), ("Action", 0.35), ("Status", 0.0)].map(|(n, s)| (n, if s > 0.0 { s * (width - state) } else { state }));
        let widths = columns.map(|c| c.1);
        table_header(ui, &columns);
        for (i, r) in rows.iter().enumerate() {
            let row = table_row(ui, i, &widths, |ui, c| match c {
                0 => { ui.add(egui::Label::new(raw(r.name.as_str(), 13.0, p.ink).strong()).truncate()); }
                1 => { ui.label(rt(r.kind, 13.0, p.ink3)); }
                2 => { ui.add(egui::Label::new(raw(r.applies.as_str(), 13.0, p.ink2)).truncate()); }
                3 => {
                    if r.device.is_none() {
                        action_badge(ui, &r.target);
                    }
                    ui.add(egui::Label::new(raw(r.detail.as_str(), 12.5, p.ink2)).truncate());
                }
                _ => match &r.device {
                    Some(d) => state_badge(ui, d),
                    None if r.enabled => chip(ui, "Active", p.ok, p.ok_soft),
                    None => chip(ui, "Off", p.ink3, p.subtle),
                },
            });
            if let (true, Some(d)) = (row.clicked(), &r.device) {
                control::edit(st, text(d, "mac"), &r.name, &d["policy"]);
            }
        }
    });
}

/// No rules and no restricted device: say so, and what the zones do without them.
fn nothing(ui: &mut Ui, zones: &Value) {
    let names: Vec<&str> = items(zones, "zones").iter().map(|z| text(z, "name")).collect();
    let mut facts: Vec<(String, String)> = Vec::new();
    for src in &names {
        for dest in names.iter().filter(|d| *d != src) {
            let word = match cell(zones, src, dest) {
                Cell::Allowed => "Allowed",
                Cell::Limited => "Port limited",
                _ => "Blocked",
            };
            facts.push((format!("{src} › {dest}"), tr(word)));
        }
    }
    let facts: Vec<(&str, String)> = facts.iter().take(6).map(|(a, b)| (a.as_str(), b.clone())).collect();
    kit::unavailable(ui, Icon::Shield, "No policies yet", "No firewall rule joins two zones and no device has a pause, limit or schedule.", &facts);
}

/// A short line about a device's restrictions, for the list.
fn brief(device: &Value) -> String {
    if device["paused"] == true {
        tr("Paused")
    } else if device["policy"]["enabled"] != true {
        format!("{} · {}", tr("Off"), describe(&device["policy"]))
    } else {
        describe(&device["policy"])
    }
}

fn glyph(ui: &Ui, rect: Rect, name: &str) {
    icons::device_glyph(ui.painter(), rect, super::router::glyph_of(name), ui.visuals().dark_mode);
}

fn device_row(ui: &mut Ui, st: &mut State, c: &Value, device: Option<&Value>, picked: bool) {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
    let name = text(c, "name");
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
    if picked || resp.hovered() {
        ui.painter().rect_filled(rect, f32::from(r::SM), if picked { p.selected } else { p.hover });
    }
    glyph(ui, Rect::from_center_size(pos2(rect.left() + 24.0, rect.center().y), vec2(28.0, 28.0)), name);
    let (x, width) = (rect.left() + 48.0, rect.width() - 72.0);
    let sub = device.filter(|d| configured(d)).map_or_else(|| text(c, "ip").to_string(), brief);
    paint(ui, pos2(x, rect.center().y - 8.0), Align2::LEFT_CENTER, name, 13.0, if picked { p.blue } else { p.ink }, width);
    paint(ui, pos2(x, rect.center().y + 9.0), Align2::LEFT_CENTER, &sub, fs::XS, p.ink3, width);
    if c["online"] == true {
        ui.painter().circle_filled(pos2(rect.right() - 12.0, rect.center().y), 3.0, p.ok);
    } else {
        ui.painter().circle_stroke(pos2(rect.right() - 12.0, rect.center().y), 3.0, Stroke::new(1.0, p.offline));
    }
    ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, p.hairline.gamma_multiply(0.75)));
    focus_ring(ui, rect, f32::from(r::SM), &resp);
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        st.control.picked = text(c, "mac").to_uppercase();
        st.route_mac = None;
    }
}

fn group(ui: &mut Ui, st: &mut State, heading: &str, set: &[&Value], status: &Value, picked: &str) {
    if set.is_empty() {
        return;
    }
    let p = pal(ui);
    ui.add_space(8.0);
    ui.label(raw(trf(heading, &[&set.len().to_string()]), fs::XS, p.ink3));
    for c in set {
        let mac = text(c, "mac");
        device_row(ui, st, c, control::of(status, mac), mac.eq_ignore_ascii_case(picked));
    }
}

/// The list's head: how many are configured, and the search.
fn list_head(ui: &mut Ui, st: &mut State, set: usize) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.label(rt("Controlled devices", fs::BASE, p.ink).strong());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(raw(trf("{} configured", &[&set.to_string()]), fs::XS, p.ink3));
        });
    });
    ui.add_space(6.0);
    let width = ui.available_width();
    search_field(ui, &mut st.control.search, "Search device name or IP", width);
}

fn announcing(ui: &mut Ui, sim: &mut Sim, st: &mut State, status: &Value) {
    hline(ui);
    ui.add_space(8.0);
    if status["watching"] == true {
        muted(ui, "New devices are announced.");
    } else {
        muted(ui, "New devices are not announced yet.");
        if button(ui, "Announce new devices", false).clicked() {
            control::send(sim, st, "/api/control/trust", json!({"mac": ""}));
        }
    }
}

fn devices(ui: &mut Ui, sim: &mut Sim, st: &mut State, status: &Value, clients: &Value) {
    let p = pal(ui);
    let everyone: Vec<&Value> = items(clients, "clients").iter().collect();
    let is_set = |c: &&Value| control::of(status, text(c, "mac")).is_some_and(configured);
    // the chosen device, else the first configured one, else the first
    let chosen = client(clients, &st.control.picked).or_else(|| everyone.iter().copied().find(is_set)).or_else(|| everyone.first().copied());
    let picked = chosen.map_or("", |c| text(c, "mac")).to_string();
    let q = st.control.search.trim().to_lowercase();
    let found = everyone.iter().copied().filter(|c| q.is_empty() || format!("{} {} {}", text(c, "name"), text(c, "ip"), text(c, "mac")).to_lowercase().contains(&q));
    let (set, other): (Vec<&Value>, Vec<&Value>) = found.partition(is_set);
    let count = everyone.iter().filter(|c| is_set(c)).count();
    let list = |ui: &mut Ui, st: &mut State| {
        group(ui, st, "Configured ({})", &set, status, &picked);
        group(ui, st, "Other devices ({})", &other, status, &picked);
        if set.is_empty() && other.is_empty() {
            empty_state(ui, Icon::Laptop, if everyone.is_empty() { "No devices yet" } else { "No matches" }, None);
        }
    };
    let wide = ui.available_width() >= 700.0;
    if wide {
        egui::Panel::left("policy_devices").exact_size(284.0).resizable(false).frame(egui::Frame::new().fill(p.surface).inner_margin(16)).show(ui, |ui| {
            list_head(ui, st, count);
            egui::Panel::bottom("policy_announce").frame(egui::Frame::new()).show_separator_line(false).show(ui, |ui| announcing(ui, sim, st, status));
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| list(ui, st));
        });
    }
    body(ui, |ui| {
        control::error_line(ui, st);
        match chosen {
            Some(c) => detail(ui, sim, st, c, status),
            None => { empty_state(ui, Icon::Laptop, "No devices yet", None); }
        }
        if !wide {
            ui.add_space(16.0);
            card(ui, |ui| {
                list_head(ui, st, count);
                list(ui, st);
                announcing(ui, sim, st, status);
            });
        }
    });
}

/// A line of the detail that opens the editor; true when clicked.
fn setting(ui: &mut Ui, label: &str, value: &str) -> bool {
    let p = pal(ui);
    hline(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    let text = tr(label);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), format!("{text}: {value}")));
    if resp.hovered() {
        ui.painter().rect_filled(rect, f32::from(r::SM), p.hover);
    }
    let y = rect.center().y;
    paint(ui, pos2(rect.left() + 4.0, y), Align2::LEFT_CENTER, &text, 13.0, p.ink, rect.width() * 0.5);
    paint(ui, pos2(rect.right() - 22.0, y), Align2::RIGHT_CENTER, value, 13.0, p.ink2, rect.width() * 0.45);
    let tip = pos2(rect.right() - 6.0, y);
    for dy in [-4.0, 4.0] {
        ui.painter().line_segment([tip + vec2(-4.0, dy), tip], Stroke::new(1.5, p.ink3));
    }
    focus_ring(ui, rect, f32::from(r::SM), &resp);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// The chosen device: who it is, its limits and schedule, pause and restore.
fn detail(ui: &mut Ui, sim: &mut Sim, st: &mut State, c: &Value, status: &Value) {
    let p = pal(ui);
    let (mac, name) = (text(c, "mac"), text(c, "name"));
    let device = control::of(status, mac);
    let policy = device.map_or(Value::Null, |d| d["policy"].clone());
    let width = ui.available_width().min(740.0);
    ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                glyph(ui, r, name);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(raw(name, 16.0, p.ink).strong());
                        if let Some(d) = device {
                            state_badge(ui, d);
                        }
                    });
                    ui.label(raw(format!("{} / {}", mac.to_uppercase(), text(c, "ip")), 12.0, p.ink2));
                });
            });
            ui.add_space(10.0);
            let limit = |k: &str| policy[k].as_u64().filter(|v| *v > 0).map_or_else(|| tr("No limit"), |v| format!("{v} Mbps"));
            let hours = week_hours(&policy);
            let schedule = if hours > 0 { trf("Offline {} hours a week", &[&hours.to_string()]) } else { tr("Off") };
            let mut edit = setting(ui, "Upload limit", &limit("up"));
            edit |= setting(ui, "Download limit", &limit("down"));
            edit |= setting(ui, "Scheduled offline", &schedule);
            if edit {
                control::edit(st, mac, name, &policy);
            }
            hline(ui);
            ui.add_space(10.0);
            control::pause_controls(ui, sim, st, status, mac, name);
            // the pause controls offer it only for some of what can be taken back
            let offered = status["armed"] == true && device.is_some_and(|d| d["paused"] == true || d["lifted"].is_u64()) || policy["enabled"] == true;
            if device.is_some_and(configured) && !offered && button_as(ui, "Restore", Variant::Danger).clicked() {
                control::send(sim, st, "/api/control/device", json!({"mac": mac, "action": "release"}));
            }
        });
    });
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

    #[test]
    fn rules_in_words() {
        assert_eq!((action("ACCEPT"), action("DROP"), action("DNAT")), (("Allow", Some(true)), ("Block", Some(false)), ("DNAT", None)));
        assert_eq!((ports("", ""), ports("all", ""), ports("esp", ""), ports("tcp udp", "22 80")), ("TCP/UDP".into(), "ALL".into(), "ESP".into(), "TCP/UDP 22 / 80".into()));
    }

    #[test]
    fn one_list_of_rules_and_restricted_devices() {
        let zones = json!({"rules": [{"id": "rustylab_zone_1", "name": "No mail", "src": "lan", "dest": "wan", "action": "REJECT", "port": "25", "enabled": true},
            {"id": "rustylab_pause_1", "name": "pause", "src": "lan", "dest": "wan", "action": "REJECT"}]});
        let status = json!({"devices": [{"mac": "AA:BB", "policy": {"down": 20, "enabled": true}}, {"mac": "CC:DD", "policy": null, "paused": false}]});
        let all = policies(&zones, &status, &json!({"clients": [{"mac": "aa:bb", "name": "tablet", "ip": "192.0.2.5"}]}));
        assert_eq!(all.iter().map(|r| (r.name.as_str(), r.applies.as_str())).collect::<Vec<_>>(), [("No mail", "lan › wan"), ("tablet", "192.0.2.5")]);
        assert!(matches(&all[1], "aa:bb") && matches(&all[0], "block") && !matches(&all[0], "tablet"));
    }
}
