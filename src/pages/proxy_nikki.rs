
use super::{list, word, Act, Ask};
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::text_input;
use egui::Ui;
use serde_json::{json, Value};

/// What is being typed.
#[derive(Default)]
pub(super) struct Form {
    rule: String,
    domain: String,
    a: String,
    aaaa: String,
}

pub(super) fn show(ui: &mut Ui, form: &mut Form, v: &Value, act: &mut Option<Act>) {
    // without Nikki's settings there is nothing to start and no rules of its own
    if v["version"].is_string() {
        controls(ui, form, v, act);
        ui.add_space(14.0);
    }
    names(ui, form, v, act);
}

fn controls(ui: &mut Ui, form: &mut Form, v: &Value, act: &mut Option<Act>) {
    let p = pal(ui);
    card(ui, |ui| {
        title(ui, "Nikki");
        ui.horizontal_wrapped(|ui| {
            for (label, action) in [("Start", "start"), ("Stop", "stop"), ("Restart", "restart"), ("Update subscription", "update")] {
                if button(ui, label, false).clicked() {
                    *act = Some(Act::Ask(Ask::Nikki(action)));
                }
            }
        });
    });
    ui.add_space(14.0);
    card(ui, |ui| {
        title(ui, "Own rules");
        let Some(version) = v["version"].as_str() else {
            muted(ui, "Nikki's settings file cannot be read.");
            return;
        };
        let change = |mut body: Value| {
            body["version"] = json!(version);
            Some(Act::Rules(body))
        };
        let rules = list(v, "rules");
        if rules.is_empty() {
            muted(ui, "No own rules");
        }
        for (i, rule) in rules.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                ui.label(raw(rule.as_str().unwrap_or(""), 13.0, p.ink));
                if i > 0 && link(ui, "Earlier").clicked() {
                    *act = change(json!({"op": "move", "index": i, "to": i - 1}));
                }
                if i + 1 < rules.len() && link(ui, "Later").clicked() {
                    *act = change(json!({"op": "move", "index": i, "to": i + 1}));
                }
                if link(ui, "Delete").clicked() {
                    *act = change(json!({"op": "delete", "index": i}));
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            text_input(ui, &mut form.rule, "DOMAIN-SUFFIX,example.com,DIRECT", 320.0, false);
            if button(ui, "Add rule", false).clicked() && !form.rule.trim().is_empty() {
                *act = change(json!({"op": "add", "rule": form.rule.trim()}));
                form.rule.clear();
            }
        });
    });
}

/// Local DNS names are answered by dnsmasq, with or without Nikki.
fn names(ui: &mut Ui, form: &mut Form, v: &Value, act: &mut Option<Act>) {
    let p = pal(ui);
    card(ui, |ui| {
        title(ui, "Local DNS names");
        if list(v, "names").is_empty() {
            muted(ui, "No local names");
        }
        for n in list(v, "names") {
            ui.horizontal_wrapped(|ui| {
                ui.label(raw(word(n, "domain"), 13.0, p.ink));
                ui.label(raw(format!("{} {}", word(n, "a"), word(n, "aaaa")), 12.5, p.ink2));
                if link(ui, "Delete").clicked() {
                    *act = Some(Act::Ask(Ask::NameDelete(word(n, "domain").to_string())));
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            text_input(ui, &mut form.domain, "nas.home.arpa", 200.0, false);
            text_input(ui, &mut form.a, "IPv4", 130.0, false);
            text_input(ui, &mut form.aaaa, "IPv6", 180.0, false);
            if button(ui, "Add name", false).clicked() && !form.domain.trim().is_empty() {
                *act = Some(Act::Ask(Ask::NameAdd(form.domain.trim().to_lowercase(), form.a.trim().to_string(), form.aaaa.trim().to_string())));
            }
        });
        if v["synced"] == false && link(ui, "Copy the names into Nikki").clicked() {
            *act = Some(Act::SyncNames);
        }
    });
}
