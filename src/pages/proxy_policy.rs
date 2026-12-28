
use super::parts::{center, head, line, part, row, split, table_width, tag, Col};
use super::{delay_color, list, mode_seg, shown, size, total, trouble, word, Act, Ask, Data};
use crate::pages::kit;
use crate::i18n::{tr, trf};
use crate::icons::Icon;
use crate::theme::{self, pal};
use crate::widgets::*;
use crate::widgets_controls::{empty_state, search_field};
use crate::{Module, State};
use egui::{pos2, vec2, Align2, Sense, Ui};
use serde_json::Value;

fn kind(type_: &str) -> &'static str {
    match type_ {
        "Selector" => "Manual",
        "URLTest" => "Auto by latency",
        "Fallback" => "Failover",
        "LoadBalance" => "Load balancing",
        _ => "Other",
    }
}

fn delay_text(status: &Value, name: &str) -> String {
    // a group's delay is that of the node it uses
    let mut name = name.to_string();
    for _ in 0..4 {
        match list(status, "groups").iter().find(|g| g["name"] == name.as_str()) {
            Some(g) => name = word(g, "now").to_string(),
            None => break,
        }
    }
    match status["delays"][name.as_str()].as_u64() {
        Some(0) => tr("timeout"),
        Some(d) => format!("{d} ms"),
        None => "—".into(),
    }
}

/// The nodes a group leads to, group by group.
fn path<'a>(status: &'a Value, group: &'a Value) -> Vec<&'a str> {
    let mut steps = vec![word(group, "now")];
    for _ in 0..4 {
        let next = steps.last().and_then(|n| list(status, "groups").iter().find(|g| g["name"] == *n));
        match next {
            Some(g) => steps.push(word(g, "now")),
            None => break,
        }
    }
    steps
}

/// A group of one region: its name carries a flag or names a part of the world.
fn regional(name: &str) -> bool {
    name.chars().any(|c| ('\u{1F1E6}'..='\u{1F1FF}').contains(&c))
        || name.split(|c: char| !c.is_alphanumeric()).any(|w| ["US", "EU", "UK", "Europe", "Asia", "America", "Japan", "Germany", "Austria", "Netherlands", "Singapore"].iter().any(|r| w.eq_ignore_ascii_case(r) && (w.len() > 2 || w == *r)))
}

fn group_icon(name: &str, type_: &str) -> Icon {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if regional(name) || has(&["global"]) {
        Icon::Globe
    } else if has(&["ad", "block", "reject"]) && !has(&["load"]) {
        Icon::Shield
    } else if type_ != "Selector" {
        Icon::Gauge
    } else {
        Icon::Box
    }
}

/// Last measured delay; a group has that of the node it uses.
fn delay(status: &Value, name: &str) -> Option<u64> {
    let mut name = name;
    for _ in 0..4 {
        match list(status, "groups").iter().find(|g| g["name"] == name) {
            Some(g) => name = word(g, "now"),
            None => break,
        }
    }
    status["delays"][name].as_u64()
}

/// A rounded tile with an icon in it.
fn tile(ui: &mut Ui, icon: Icon, side: f32, on: bool) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    ui.painter().rect_filled(r, f32::from(theme::r::SM), if on { p.blue_soft } else { p.subtle });
    crate::icons::draw(ui.painter(), icon, r.shrink(side * 0.27), if on { p.blue } else { p.ink2 });
}

/// One line of the group list: icon, name over the node in use, delay.
fn group_row(ui: &mut Ui, status: &Value, g: &Value, on: bool) -> bool {
    let p = pal(ui);
    let name = word(g, "name");
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
    if on || resp.hovered() {
        ui.painter().rect_filled(r, f32::from(theme::r::SM), if on { p.selected } else { p.hover });
    }
    let icon = egui::Rect::from_min_size(pos2(r.left() + 8.0, r.center().y - 14.0), vec2(28.0, 28.0));
    ui.painter().rect_filled(icon, f32::from(theme::r::SM), if on { p.blue_soft } else { p.subtle });
    crate::icons::draw(ui.painter(), group_icon(name, word(g, "type")), icon.shrink(7.0), if on { p.blue } else { p.ink2 });
    let ms = delay(status, word(g, "now"));
    let figure = delay_text(status, word(g, "now"));
    let room = r.width() - 52.0 - text_width(ui, &figure, 12.0) - 14.0;
    let text = |ui: &Ui, at: egui::Pos2, align, s: &str, size, color| {
        ui.painter().text(at, align, s, egui::FontId::proportional(size), color);
    };
    let x = r.left() + 46.0;
    text(ui, pos2(x, r.top() + 13.0), Align2::LEFT_CENTER, &fit(ui, &shown(name), 13.0, room), 13.0, if on { p.blue } else { p.ink });
    text(ui, pos2(x, r.top() + 31.0), Align2::LEFT_CENTER, &fit(ui, &shown(word(g, "now")), 11.0, room), 11.0, p.ink3);
    text(ui, pos2(r.right() - 8.0, r.center().y), Align2::RIGHT_CENTER, &figure, 12.0, delay_color(p, ms));
    focus_ring(ui, r, f32::from(theme::r::SM), &resp);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, shown(name)));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// One node a group offers.
fn node_card(ui: &mut Ui, status: &Value, node: &str, on: bool, manual: bool) -> bool {
    let p = pal(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), if manual { Sense::click() } else { Sense::hover() });
    let fill = if on { p.blue_soft } else if manual && resp.hovered() { p.hover } else { p.surface };
    ui.painter().rect(r, f32::from(theme::r::PANEL), fill, egui::Stroke::new(1.0_f32, if on { p.blue } else { p.hairline }), egui::StrokeKind::Inside);
    let group = list(status, "groups").iter().find(|g| g["name"] == node);
    let under = match (group, node) {
        (Some(g), _) => shown(word(g, "now")),
        (None, "DIRECT") => tr("Local exit"),
        (None, "REJECT") => tr("Blocked"),
        _ => tr("Node"),
    };
    let figure = delay_text(status, node);
    let paint = |ui: &Ui, at: egui::Pos2, align, s: &str, size, color| {
        ui.painter().text(at, align, s, egui::FontId::proportional(size), color);
    };
    let room = r.width() - 28.0;
    paint(ui, pos2(r.left() + 14.0, r.top() + 22.0), Align2::LEFT_CENTER, &fit(ui, &shown(node), 13.0, room - 20.0), 13.0, if on { p.blue } else { p.ink });
    if on {
        crate::icons::draw(ui.painter(), Icon::Check, egui::Rect::from_center_size(pos2(r.right() - 20.0, r.top() + 22.0), vec2(14.0, 14.0)), p.blue);
    }
    paint(ui, pos2(r.left() + 14.0, r.bottom() - 19.0), Align2::LEFT_CENTER, &fit(ui, &under, 12.0, room - text_width(ui, &figure, 12.0) - 8.0), 12.0, p.ink3);
    paint(ui, pos2(r.right() - 14.0, r.bottom() - 19.0), Align2::RIGHT_CENTER, &figure, 12.0, delay_color(p, delay(status, node)));
    if manual {
        focus_ring(ui, r, f32::from(theme::r::PANEL), &resp);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, manual, shown(node)));
    let resp = if manual { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
    manual && resp.clicked()
}

pub(super) fn show(ui: &mut Ui, st: &mut State, status: &Value, data: &Data, act: &mut Option<Act>) {
    let running = status["job"]["running"] == true;
    let q = st.proxy.query.trim().to_lowercase();
    let region = st.proxy.kind == 1;
    let groups: Vec<&Value> = list(status, "groups")
        .iter()
        .filter(|g| regional(word(g, "name")) == region)
        .filter(|g| q.is_empty() || word(g, "name").to_lowercase().contains(&q) || list(g, "all").iter().any(|n| n.as_str().is_some_and(|n| n.to_lowercase().contains(&q))))
        .collect();
    let chosen = groups.iter().find(|g| Some(word(g, "name")) == st.proxy.group.as_deref()).or(groups.first()).copied();
    split(ui, "policy_rail", 288.0, |ui, rail| {
        if rail {
            list_rail(ui, st, status, &groups, chosen, act);
            return;
        }
        trouble(ui, st, data);
        if st.proxy.kind == 2 {
            kit::section_head(ui, "Rules and names", "", |ui| update_rules(ui, running, act));
            job(ui, status);
            rule_sets(ui, status);
            ui.add_space(14.0);
            if let Some(v) = &data.nikki {
                super::nikki::show(ui, &mut st.proxy.form, v, act);
            }
            return;
        }
        match chosen {
            Some(g) => group(ui, st, status, data, g, act),
            None => {
                card(ui, |ui| {
                    empty_state(ui, Icon::Search, "No matching groups", None);
                });
                if let Some(pilot) = &data.pilot {
                    ui.add_space(14.0);
                    autopilot(ui, pilot, &mut st.proxy.pilot_open, act);
                }
            }
        }
    });
}

fn list_rail(ui: &mut Ui, st: &mut State, status: &Value, groups: &[&Value], chosen: Option<&Value>, act: &mut Option<Act>) {
    let p = pal(ui);
    let running = status["job"]["running"] == true;
    seg(ui, &mut st.proxy.kind, &["Groups", "Regions", "Rule sets"], true);
    ui.add_space(4.0);
    mode_seg(ui, status, act, true);
    ui.add_space(4.0);
    search_field(ui, &mut st.proxy.query, "Search groups or nodes", ui.available_width());
    ui.add_space(4.0);
    if button(ui, "Test all", false).clicked() && !running {
        *act = Some(Act::Delay(String::new()));
    }
    part(ui);
    if st.proxy.kind != 2 {
        ui.horizontal(|ui| {
            ui.label(raw(format!("{} ({})", tr(if st.proxy.kind == 1 { "Regions" } else { "Groups" }), groups.len()), 11.0, p.ink3));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| muted(ui, "Latency"));
        });
        ui.spacing_mut().item_spacing.y = 2.0;
        for g in groups {
            if group_row(ui, status, g, chosen.is_some_and(|c| c["name"] == g["name"])) {
                st.proxy.group = Some(word(g, "name").to_string());
            }
        }
        ui.spacing_mut().item_spacing.y = 6.0;
        part(ui);
    }
    let rules = status["rules"].as_u64().map_or_else(|| "—".into(), |r| r.to_string());
    let memory = status["memory"].as_u64().map_or_else(|| "—".into(), size);
    ui.horizontal(|ui| {
        ui.label(raw(format!("{} / {memory}", status["version"].as_str().unwrap_or("—")), 11.0, p.ink3));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| muted(ui, &trf("{} rules", &[&rules])));
    });
}

fn update_rules(ui: &mut Ui, running: bool, act: &mut Option<Act>) {
    if button(ui, "Update rules", false).clicked() && !running {
        *act = Some(Act::UpdateRules);
    }
}

/// What the running or the last job did.
fn job(ui: &mut Ui, status: &Value) {
    let job = &status["job"];
    if job["running"] == true {
        muted(ui, "Working…");
    } else if job["kind"] == "rules" {
        muted(ui, &trf("Rule sets updated: {}, failed: {}", &[&job["done"].to_string(), &job["failed"].to_string()]));
    } else if job["failed"].as_u64().is_some_and(|f| f > 0) {
        muted(ui, &trf("Groups that could not be tested: {}", &[&job["failed"].to_string()]));
    }
}

fn group(ui: &mut Ui, st: &mut State, status: &Value, data: &Data, g: &Value, act: &mut Option<Act>) {
    let p = pal(ui);
    let running = status["job"]["running"] == true;
    let name = word(g, "name");
    let manual = g["type"] == "Selector";
    let nodes: Vec<&str> = list(g, "all").iter().filter_map(Value::as_str).collect();
    ui.horizontal(|ui| {
        tile(ui, group_icon(name, word(g, "type")), 30.0, true);
        ui.label(raw(shown(name), 16.0, p.ink).strong());
        ui.label(rt(kind(word(g, "type")), 11.0, p.ink2).background_color(p.subtle));
        let now = word(g, "now");
        ui.label(raw(delay_text(status, now), 12.0, delay_color(p, delay(status, now))));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| update_rules(ui, running, act));
    });
    let steps: Vec<String> = path(status, g).into_iter().map(shown).collect();
    ui.horizontal_wrapped(|ui| {
        ui.label(rt("Current path:", 12.0, p.ink3));
        ui.label(raw(steps.join("  >  "), 12.0, p.ink2));
    });
    job(ui, status);
    ui.add_space(10.0);
    if let Some(pilot) = &data.pilot {
        autopilot(ui, pilot, &mut st.proxy.pilot_open, act);
        ui.add_space(10.0);
    }
    kit::section_head(ui, &trf("{} nodes", &[&nodes.len().to_string()]), "", |ui| {
        if button(ui, "Test group", false).clicked() && !running {
            *act = Some(Act::Delay(name.to_string()));
        }
    });
    let gap = 10.0;
    let columns = (((ui.available_width() + gap) / (220.0 + gap)) as usize).max(1);
    let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
    for chunk in nodes.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for node in chunk {
                ui.allocate_ui_with_layout(vec2(width, 66.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(width);
                    let on = g["now"] == *node;
                    if node_card(ui, status, node, on, manual) && !on {
                        *act = Some(Act::Select(name.to_string(), node.to_string()));
                    }
                });
            }
        });
    }
    if !manual {
        muted(ui, "Only Selector groups can be switched by hand.");
    }
    ui.add_space(14.0);
    telemetry(ui, st, name, data);
}

fn rule_sets(ui: &mut Ui, status: &Value) {
    let p = pal(ui);
    card(ui, |ui| {
        title(ui, "Rule sets");
        if list(status, "providers").is_empty() {
            muted(ui, "No rule sets");
            return;
        }
        const COLS: [Col; 4] = [("Rule set", 2.4, false), ("Kind", 1.4, false), ("Rules", 1.0, true), ("Updated", 1.6, true)];
        let wide = table_width(ui, 520.0);
        egui::ScrollArea::horizontal().show(ui, |ui| {
            let widths = head(ui, &COLS, wide);
            for r in list(status, "providers") {
                let count = r["count"].as_u64().map_or_else(|| "—".into(), |c| c.to_string());
                let updated = word(r, "updated").chars().take(16).collect::<String>().replace('T', " ");
                row(ui, word(r, "name"), &COLS, &widths, 38.0, |ui, i| {
                    center(ui, 1);
                    match i {
                        0 => line(ui, word(r, "name"), 13.0, p.ink),
                        1 => line(ui, word(r, "behavior"), 12.0, p.ink2),
                        2 => line(ui, &count, 12.0, p.ink2),
                        _ => line(ui, &updated, 12.0, p.ink3),
                    }
                });
            }
        });
    });
}

/// What went and goes through a group. The rules are those of the connections open now.
fn telemetry(ui: &mut Ui, st: &mut State, group: &str, data: &Data) {
    let p = pal(ui);
    card(ui, |ui| {
        let row_of = data.traffic.as_ref().and_then(|t| list(t, "groups").iter().find(|r| r["key"] == group));
        let through: Vec<&Value> = data.flows.as_ref().map_or(&[][..], |f| list(f, "conns")).iter().filter(|c| list(c, "chain").iter().any(|n| n == group)).collect();
        // (rule, its exit, up, down, connections)
        let mut rules: Vec<(&str, &str, u64, u64, usize)> = Vec::new();
        for c in &through {
            let rule = word(c, "rule");
            if rule.is_empty() {
                continue;
            }
            let (up, down) = (c["up"].as_u64().unwrap_or(0), c["down"].as_u64().unwrap_or(0));
            match rules.iter_mut().find(|r| r.0 == rule) {
                Some(r) => (r.2, r.3, r.4) = (r.2.saturating_add(up), r.3.saturating_add(down), r.4 + 1),
                None => rules.push((rule, list(c, "chain").first().and_then(Value::as_str).unwrap_or("—"), up, down, 1)),
            }
        }
        rules.sort_by_key(|r| std::cmp::Reverse(r.2.saturating_add(r.3)));
        ui.horizontal(|ui| {
            title(ui, "Traffic of this group");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if link(ui, "Rule sets").clicked() {
                    st.proxy.kind = 2;
                }
                if !through.is_empty() && link(ui, "Show these connections").clicked() {
                    st.conn_query = group.to_string();
                    st.proxy.filter = 0;
                    st.go(Module::Proxy, 2);
                }
            });
        });
        ui.add_space(4.0);
        let day = row_of.map_or_else(|| "—".into(), |r| size(total(r)));
        let split = row_of.map_or_else(String::new, |r| format!("↑ {}  ↓ {}", size(r["up"].as_u64().unwrap_or(0)), size(r["down"].as_u64().unwrap_or(0))));
        ui.columns(3, |cols| {
            for (ui, (label, value, note)) in cols.iter_mut().zip([("Last 24 h", day, split), ("Active connections", through.len().to_string(), String::new()), ("Matching rules", rules.len().to_string(), String::new())]) {
                egui::Frame::new().fill(p.subtle).corner_radius(egui::CornerRadius::same(theme::r::SM)).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(rt(label, 11.0, p.ink3)).truncate());
                    ui.label(raw(value, 15.0, p.ink).strong());
                    rl(ui, if note.is_empty() { " ".into() } else { note }, 11.0, p.ink3);
                });
            }
        });
        if rules.is_empty() {
            return;
        }
        ui.add_space(6.0);
        const COLS: [Col; 5] = [("Rules of the open connections", 2.6, false), ("Current exit", 1.6, false), ("Upload / download", 1.8, true), ("Connections", 1.0, true), ("Traffic", 1.0, true)];
        let wide = table_width(ui, 720.0);
        egui::ScrollArea::horizontal().show(ui, |ui| {
            let widths = head(ui, &COLS, wide);
            for (rule, exit, up, down, n) in rules.into_iter().take(8) {
                row(ui, rule, &COLS, &widths, 38.0, |ui, i| {
                    if i == 1 {
                        ui.add_space(9.0);
                        tag(ui, &shown(exit), p.blue);
                        return;
                    }
                    center(ui, 1);
                    match i {
                        0 => line(ui, rule, 13.0, p.ink),
                        2 => line(ui, &format!("↑ {}   ↓ {}", size(up), size(down)), 12.0, p.ink2),
                        3 => line(ui, &n.to_string(), 12.0, p.ink2),
                        _ => line(ui, &size(up.saturating_add(down)), 13.0, p.ink),
                    }
                });
            }
        });
    });
}

/// A line that says how the autopilot stands and folds its card out.
pub(super) fn autopilot(ui: &mut Ui, v: &Value, open: &mut bool, act: &mut Option<Act>) {
    let p = pal(ui);
    card(ui, |ui| {
        ui.horizontal(|ui| {
            tile(ui, Icon::Shield, 22.0, v["mode"] == "managed");
            title(ui, "Autopilot");
            let mode = match (v["configured"] == true, v["mode"].as_str()) {
                (false, _) => "Not set up",
                (_, Some("managed")) => "Managed",
                (_, Some("paused")) => "Paused",
                _ => "Observe",
            };
            muted(ui, mode);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if link(ui, if *open { "Hide" } else { "Details" }).clicked() {
                    *open = !*open;
                }
            });
        });
        if !*open {
            return;
        }
        ui.add_space(6.0);
        if v["configured"] != true {
            muted(ui, "Not set up. List the groups it may look after in /etc/rustylab/autopilot.json on the router.");
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let words = ["observe", "managed", "paused"];
            let current = words.iter().position(|m| v["mode"] == *m).unwrap_or(0);
            let mut chosen = current;
            if seg(ui, &mut chosen, &["Observe", "Managed", "Paused"], false) && chosen != current {
                *act = Some(match chosen {
                    1 => Act::Ask(Ask::Managed),
                    _ => Act::Pilot(if chosen == 0 { "observe" } else { "paused" }),
                });
            }
            if button(ui, "Check now", false).clicked() {
                *act = Some(Act::Probe);
            }
            match v["checked_s"].as_u64() {
                Some(s) => muted(ui, &trf("Checked {}", &[&ago(s)])),
                None => muted(ui, "Not checked yet"),
            }
        });
        if v["warm"].is_object() {
            super::map::warm(ui, &v["warm"]);
        }
        for lane in list(v, "lanes") {
            ui.horizontal_wrapped(|ui| {
                let group = word(lane, "group");
                ui.label(raw(shown(group), 13.0, p.ink).strong());
                ui.label(raw(shown(lane["now"].as_str().unwrap_or("—")), 13.0, p.ink2));
                if let Some(d) = lane["delay"].as_u64() {
                    ui.label(raw(format!("{d} ms"), 12.5, p.ink3));
                }
                if let Some(to) = lane["recommended"].as_str() {
                    ui.label(raw(trf("Better: {}", &[&shown(to)]), 12.5, p.warn));
                }
                if lane["overridden"] == true {
                    badge(ui, "Changed by hand", p.warn, p.subtle);
                }
                let locked = lane["locked"] == true || lane["overridden"] == true;
                if link(ui, if locked { "Unlock" } else { "Lock" }).clicked() {
                    *act = Some(Act::Lock(group.to_string(), !locked));
                }
            });
        }
        if !list(v, "events").is_empty() {
            ui.add_space(8.0);
            ui.label(rt("Decisions", 13.0, p.ink2));
        }
        for e in list(v, "events").iter().take(12) {
            ui.horizontal_wrapped(|ui| {
                ui.label(raw(ago(e["age_s"].as_u64().unwrap_or(0)), 12.0, p.ink3));
                if !word(e, "group").is_empty() {
                    ui.label(raw(shown(word(e, "group")), 12.5, p.ink));
                }
                if !word(e, "to").is_empty() && e["kind"] != "mode" {
                    ui.label(raw(format!("{} > {}", shown(word(e, "from")), shown(word(e, "to"))), 12.5, p.ink2));
                }
                ui.label(raw(super::super::messages::error(word(e, "reason")), 12.5, p.ink2));
                if e["kind"] == "switch" && e["applied"] != true {
                    badge(ui, "Failed", p.bad, p.subtle);
                }
            });
        }
    });
}
