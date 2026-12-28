
use super::{list, shown, size, word, Act, Ask, Data};
use crate::i18n::{tr, trf};
use crate::icons::Icon;
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::search_field;
use crate::{Module, State};
use egui::Ui;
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

pub(super) fn show(ui: &mut Ui, st: &mut State, status: &Value, data: &Data, act: &mut Option<Act>) {
    let p = pal(ui);
    let job = &status["job"];
    let running = job["running"] == true;
    ui.horizontal_wrapped(|ui| {
        search_field(ui, &mut st.proxy.query, "Search groups or nodes", 240.0);
        if button(ui, "Test all", false).clicked() && !running {
            *act = Some(Act::Delay(String::new()));
        }
        if button(ui, "Update rules", false).clicked() && !running {
            *act = Some(Act::UpdateRules);
        }
        if running {
            muted(ui, "Working…");
        } else if job["kind"] == "rules" {
            muted(ui, &trf("Rule sets updated: {}, failed: {}", &[&job["done"].to_string(), &job["failed"].to_string()]));
        } else if job["failed"].as_u64().is_some_and(|f| f > 0) {
            muted(ui, &trf("Groups that could not be tested: {}", &[&job["failed"].to_string()]));
        }
    });
    ui.add_space(10.0);
    seg(ui, &mut st.proxy.kind, &["Groups", "Regions", "Rules and names"], false);
    ui.add_space(10.0);
    if st.proxy.kind == 2 {
        rule_sets(ui, status);
        ui.add_space(14.0);
        if let Some(v) = &data.nikki {
            super::nikki::show(ui, &mut st.proxy.form, v, act);
        }
        return;
    }
    let region = st.proxy.kind == 1;
    let q = st.proxy.query.trim().to_lowercase();
    let groups: Vec<&Value> = list(status, "groups")
        .iter()
        .filter(|g| regional(word(g, "name")) == region)
        .filter(|g| q.is_empty() || word(g, "name").to_lowercase().contains(&q) || list(g, "all").iter().any(|n| n.as_str().is_some_and(|n| n.to_lowercase().contains(&q))))
        .collect();
    let chosen = groups.iter().find(|g| Some(word(g, "name")) == st.proxy.group.as_deref()).or(groups.first()).copied();
    let wide = ui.available_width() >= 820.0;
    let groups_list = |ui: &mut Ui, st: &mut State| {
        for g in &groups {
            let on = chosen.is_some_and(|c| c["name"] == g["name"]);
            let text = format!("{}  ·  {}", shown(word(g, "name")), delay_text(status, word(g, "now")));
            let clicked = ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                crate::icons::draw(ui.painter(), group_icon(word(g, "name"), word(g, "type")), r, if on { p.blue } else { p.ink2 });
                ui.add(egui::Button::new(raw(text, 13.0, if on { p.blue } else { p.ink })).selected(on)).clicked()
            }).inner;
            if clicked {
                st.proxy.group = Some(word(g, "name").to_string());
            }
        }
    };
    let detail = |ui: &mut Ui, st: &mut State, act: &mut Option<Act>| {
    if let Some(g) = chosen {
        card(ui, |ui| {
            let name = word(g, "name");
            ui.horizontal_wrapped(|ui| {
                ui.label(raw(shown(name), 16.0, p.ink).strong());
                badge(ui, kind(word(g, "type")), p.ink2, p.subtle);
                muted(ui, &trf("{} nodes", &[&list(g, "all").len().to_string()]));
                if link(ui, "Test group").clicked() && !running {
                    *act = Some(Act::Delay(name.to_string()));
                }
            });
            let steps: Vec<String> = path(status, g).into_iter().map(shown).collect();
            ui.horizontal_wrapped(|ui| {
                ui.label(rt("Current path:", 12.5, p.ink2));
                ui.label(raw(steps.join("  >  "), 12.5, p.ink));
            });
            ui.add_space(6.0);
            let manual = g["type"] == "Selector";
            ui.horizontal_wrapped(|ui| {
                for node in list(g, "all").iter().filter_map(Value::as_str) {
                    let on = g["now"] == node;
                    let text = format!("{}  ·  {}", shown(node), delay_text(status, node));
                    let color = if on { p.blue } else { p.ink };
                    if !manual {
                        ui.label(raw(text, 13.0, color));
                    } else if ui.add(egui::Button::new(raw(text, 13.0, color)).selected(on)).clicked() && !on {
                        *act = Some(Act::Select(name.to_string(), node.to_string()));
                    }
                }
            });
            if !manual {
                muted(ui, "Only Selector groups can be switched by hand.");
            }
        });
    } else {
        muted(ui, "No matching groups");
    }
    if let Some(g) = chosen {
        ui.add_space(14.0);
        telemetry(ui, st, word(g, "name"), data);
    }
    ui.add_space(14.0);
    if let Some(pilot) = &data.pilot {
        autopilot(ui, pilot, act);
        ui.add_space(14.0);
    }
    };
    if wide {
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(260.0, 0.0), egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                ui.set_width(260.0);
                groups_list(ui, st);
            });
            ui.add_space(6.0);
            ui.vertical(|ui| detail(ui, st, act));
        });
    } else {
        ui.horizontal_wrapped(|ui| groups_list(ui, st));
        ui.add_space(10.0);
        detail(ui, st, act);
    }
}

fn rule_sets(ui: &mut Ui, status: &Value) {
    let p = pal(ui);
    card(ui, |ui| {
        title(ui, "Rule sets");
        if list(status, "providers").is_empty() {
            muted(ui, "No rule sets");
        }
        egui::Grid::new("rule_sets").num_columns(4).spacing([24.0, 6.0]).show(ui, |ui| {
            for r in list(status, "providers") {
                ui.label(raw(word(r, "name"), 13.0, p.ink));
                ui.label(raw(word(r, "behavior"), 12.5, p.ink2));
                let count = r["count"].as_u64().map_or_else(|| "—".into(), |c| c.to_string());
                ui.label(rt(trf("{} rules", &[&count]), 12.5, p.ink2));
                ui.label(raw(word(r, "updated").chars().take(16).collect::<String>().replace('T', " "), 12.5, p.ink3));
                ui.end_row();
            }
        });
    });
}

/// What went and goes through a group.
fn telemetry(ui: &mut Ui, st: &mut State, group: &str, data: &Data) {
    let p = pal(ui);
    card(ui, |ui| {
        title(ui, "Traffic of this group");
        let row = data.traffic.as_ref().and_then(|t| list(t, "groups").iter().find(|r| r["key"] == group));
        let day = row.map_or_else(|| "—".into(), |r| size(r["up"].as_u64().unwrap_or(0).saturating_add(r["down"].as_u64().unwrap_or(0))));
        kv(ui, "Last 24 h", raw_val(ui, day));
        let through: Vec<&Value> = data.flows.as_ref().map_or(&[][..], |f| list(f, "conns")).iter().filter(|c| list(c, "chain").iter().any(|n| n == group)).collect();
        kv(ui, "Active connections", raw_val(ui, through.len().to_string()));
        let mut rules: Vec<&str> = through.iter().map(|c| word(c, "rule")).filter(|r| !r.is_empty()).collect();
        rules.sort_unstable();
        rules.dedup();
        if !rules.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(rt("Matching rules:", 12.5, p.ink2));
                ui.label(raw(rules.into_iter().take(8).collect::<Vec<_>>().join(", "), 12.5, p.ink));
            });
        }
        if !through.is_empty() && link(ui, "Show these connections").clicked() {
            st.conn_query = group.to_string();
            st.proxy.filter = 0;
            st.go(Module::Proxy, 2);
        }
    });
}

fn autopilot(ui: &mut Ui, v: &Value, act: &mut Option<Act>) {
    let p = pal(ui);
    card(ui, |ui| {
        title(ui, "Autopilot");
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
