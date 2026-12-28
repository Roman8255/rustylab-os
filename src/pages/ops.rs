//! The operations sections of Settings: scheduled tasks, AI & API, system & firmware.
//! They read the router agent through `st.agent`; with sample data on they show made-up
//! values and change nothing.

use super::events::{ask_agent, day_and_time};
use crate::i18n::{tr, trf};
use crate::theme::{fs, pal};
use crate::widgets::*;
use crate::widgets_controls::{checkbox, confirm, kv_copy, select, text_input};
use crate::State;
use egui::{Align, Layout, Ui};
use serde_json::{json, Value};

/// Places of these sections among the Settings tabs (`route::PAGES`).
pub const CRON: usize = 9;
pub const AI: usize = 10;
pub const SYSTEM: usize = 11;

const LIFE: [&str; 4] = ["7 days", "30 days", "90 days", "No expiry"];
const DAYS: [u64; 4] = [7, 30, 90, 0];

/// A change the user has not said yes to yet.
struct Ask {
    title: &'static str,
    text: String,
    path: &'static str,
    body: Value,
    /// (operation, target) of the one-use token.
    token: Option<(&'static str, String)>,
}

#[derive(Default)]
pub struct Ops {
    schedule: String,
    command: String,
    comment: String,
    name: String,
    life: usize,
    /// The secret of the token just made; shown until closed.
    secret: Option<String>,
    /// (restore point, file) whose differences are shown.
    diff: Option<(String, String)>,
    ask: Option<Ask>,
    error: Option<String>,
}

fn source(ui: &mut Ui, st: &mut State, path: &str, sample: Value) -> Option<Value> {
    if st.sample {
        return Some(sample);
    }
    let v = ask_agent(ui, st, path)?;
    if v["available"] == false {
        muted(ui, v["reason"].as_str().unwrap_or("Nothing to show here yet"));
        return None;
    }
    Some(v)
}

/// Sends what the user asked for; with sample data on only says that nothing happens.
fn send(st: &mut State, now: f64, path: &str, body: Value, token: Option<(&str, &str)>) {
    st.ops.error = None;
    if st.sample {
        st.notify_toast(now, tr("Sample data: nothing is changed."));
    } else if let Some((op, target)) = token {
        st.agent.post_confirmed(path, body, op, target);
    } else {
        st.agent.post(path, body);
    }
}

fn answers(st: &mut State, now: f64) {
    for path in ["/api/cron", "/api/snapshots", "/api/snapshots/restore", "/api/tokens", "/api/action"] {
        while let Some(r) = st.agent.take_result(path) {
            match r {
                Ok(v) => {
                    if path == "/api/tokens" {
                        if let Some(secret) = v["note"].as_str() {
                            st.ops.secret = Some(secret.into());
                        }
                    }
                    st.notify_toast(now, tr("Done."));
                }
                Err(e) => st.ops.error = Some(e),
            }
        }
    }
}

pub fn show(ui: &mut Ui, st: &mut State, section: usize) {
    let now = ui.ctx().input(|i| i.time);
    answers(st, now);
    if let Some(e) = &st.ops.error {
        let p = pal(ui);
        ui.label(rt(super::messages::error(e), fs::BASE, p.bad));
    }
    match section {
        CRON => cron(ui, st),
        AI => ai(ui, st, now),
        _ => system(ui, st, now),
    }
    if let Some(a) = &st.ops.ask {
        let answer = confirm(ui.ctx(), egui::Id::unique("ops-confirm"), true, a.title, &a.text, "Confirm", true);
        if let Some(yes) = answer {
            let a = st.ops.ask.take().unwrap();
            if yes {
                send(st, now, a.path, a.body, a.token.as_ref().map(|(op, t)| (*op, t.as_str())));
            }
        }
    } else {
        confirm(ui.ctx(), egui::Id::unique("ops-confirm"), false, "", "", "Confirm", true);
    }
}

fn sample_jobs() -> Value {
    json!({"available": true, "jobs": [
        {"id": "a", "schedule": "0 4 * * 0", "command": "/usr/bin/acme.sh --cron", "comment": "certificates", "enabled": true, "system": true},
        {"id": "b", "schedule": "30 3 * * *", "command": "/root/backup.sh", "comment": "nightly copy", "enabled": true, "system": false},
        {"id": "c", "schedule": "*/15 * * * *", "command": "/root/check-line.sh", "comment": "", "enabled": false, "system": false},
    ]})
}

fn cron(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    let Some(v) = source(ui, st, "/api/cron", sample_jobs()) else { return };
    card(ui, |ui| {
        title(ui, "Scheduled tasks");
        muted(ui, "Tasks the router runs by the clock. They run with full rights.");
        ui.add_space(8.0);
        let jobs = v["jobs"].as_array().cloned().unwrap_or_default();
        if jobs.is_empty() {
            muted(ui, "No scheduled tasks.");
        }
        for j in &jobs {
            let word = |k: &str| j[k].as_str().unwrap_or("").to_string();
            let (id, sched, command, on) = (word("id"), word("schedule"), word("command"), j["enabled"] == true);
            ui.horizontal(|ui| {
                dot(ui, if on { p.ok } else { p.offline });
                ui.label(raw(&sched, fs::SM, p.ink2).monospace());
                ui.add(egui::Label::new(raw(&command, fs::BASE, p.ink)).truncate());
            });
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.label(raw(word("comment"), fs::SM, p.ink3));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if j["system"] == true {
                        muted(ui, "Protected system task");
                        return;
                    }
                    let mut ask = |action: &str, title: &'static str| {
                        st.ops.ask = Some(Ask { title, text: format!("{sched} {command}"), path: "/api/cron", body: json!({"action": action, "id": id}), token: Some(("cron.write", format!("{action}:{id}"))) });
                    };
                    if link(ui, "Delete").clicked() {
                        ask("delete", "Delete this task?");
                    }
                    if link(ui, if on { "Turn off" } else { "Turn on" }).clicked() {
                        ask("toggle", if on { "Turn this task off?" } else { "Turn this task on?" });
                    }
                });
            });
            hline(ui);
        }
    });
    ui.add_space(12.0);
    card(ui, |ui| {
        title(ui, "Add a task");
        muted(ui, "Schedule: minute, hour, day, month, weekday.");
        ui.add_space(6.0);
        text_input(ui, &mut st.ops.schedule, "0 3 * * *", 280.0, false);
        text_input(ui, &mut st.ops.command, "Command", 420.0, false);
        text_input(ui, &mut st.ops.comment, "Note", 280.0, false);
        ui.add_space(6.0);
        let (s, c) = (st.ops.schedule.split_whitespace().collect::<Vec<_>>(), st.ops.command.trim().to_string());
        if ui.add_enabled_ui(s.len() == 5 && !c.is_empty(), |ui| button(ui, "Add", true)).inner.clicked() {
            // the agent confirms exactly what it is sent
            let sched = st.ops.schedule.trim().to_string();
            let body = json!({"action": "create", "schedule": sched, "command": c, "comment": st.ops.comment.trim()});
            st.ops.ask = Some(Ask { title: "Add this task?", text: format!("{sched} {c}"), path: "/api/cron", body, token: Some(("cron.write", format!("create:{sched} {c}"))) });
        }
    });
}

fn ai(ui: &mut Ui, st: &mut State, now: f64) {
    let p = pal(ui);
    let sample = json!({"available": true, "mcp": true, "password": true, "now": 0,
        "tokens": st.tokens.iter().enumerate().map(|(i, (n, d))| json!({"id": i.to_string(), "name": n, "note": d})).collect::<Vec<_>>()});
    let Some(v) = source(ui, st, "/api/tokens", sample) else { return };
    let usable = v["password"] == true;
    card(ui, |ui| {
        title(ui, "MCP for assistants");
        muted(ui, "Lets an assistant read the router. Its tools change nothing.");
        ui.add_space(6.0);
        if !usable {
            muted(ui, "Set a password for the console first.");
        }
        ui.add_enabled_ui(usable, |ui| {
            let mut on = v["mcp"] == true;
            if checkbox(ui, &mut on, "MCP access").changed() {
                send(st, now, "/api/tokens", json!({"action": "mcp", "on": on}), None);
            }
        });
        let base = if st.sample || st.agent_url.trim().is_empty() { "http://192.0.2.1:4180" } else { st.agent_url.trim().trim_end_matches('/') };
        kv_copy(ui, "Endpoint", &format!("{base}/mcp"));
        kv_copy(ui, "Header", "Authorization: Bearer <token>");
    });
    ui.add_space(12.0);
    card(ui, |ui| {
        title(ui, "AI access tokens");
        ui.add_space(6.0);
        if let Some(secret) = st.ops.secret.clone() {
            muted(ui, "Copy the token now, it is not shown again.");
            kv_copy(ui, "Token", &secret);
            if link(ui, "I have copied it").clicked() {
                st.ops.secret = None;
            }
            hline(ui);
        }
        let tokens = v["tokens"].as_array().cloned().unwrap_or_default();
        if tokens.is_empty() {
            muted(ui, "No tokens yet.");
        }
        let time = v["now"].as_u64().unwrap_or(0);
        for t in &tokens {
            let word = |k: &str| t[k].as_str().unwrap_or("").to_string();
            let ends = t["expires"].as_u64().unwrap_or(0);
            let note = if t["note"].is_string() {
                word("note")
            } else if ends == 0 {
                tr("No expiry")
            } else if ends <= time {
                tr("Expired")
            } else {
                trf("{} days left", &[&(ends - time).div_ceil(86400).to_string()])
            };
            ui.horizontal(|ui| {
                ui.label(raw(word("name"), fs::BASE, p.ink).strong());
                ui.label(raw(note, fs::SM, p.ink3));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if link(ui, "Revoke").clicked() {
                        if st.sample {
                            let i = word("id").parse::<usize>().unwrap_or(usize::MAX);
                            if i < st.tokens.len() {
                                st.tokens.remove(i);
                            }
                        } else {
                            st.ops.ask = Some(Ask { title: "Revoke this token?", text: word("name"), path: "/api/tokens", body: json!({"action": "revoke", "id": word("id")}), token: None });
                        }
                    }
                });
            });
            hline(ui);
        }
        ui.add_space(6.0);
        ui.add_enabled_ui(usable, |ui| {
            ui.horizontal(|ui| {
                text_input(ui, &mut st.ops.name, "Name", 220.0, false);
                select(ui, "token-life", &mut st.ops.life, &LIFE, 120.0);
                if button(ui, "Create token", true).clicked() {
                    if st.sample {
                        let n = st.tokens.len() + 1;
                        st.tokens.push((format!("New token {n}"), "read-only · 7 days".into()));
                        st.notify_toast(now, tr("Token created (sample only — no real key is generated)"));
                    } else if !st.ops.name.trim().is_empty() {
                        let name = std::mem::take(&mut st.ops.name);
                        send(st, now, "/api/tokens", json!({"action": "create", "name": name.trim(), "days": DAYS[st.ops.life.min(3)]}), None);
                    }
                }
            });
        });
    });
}

fn unix_now() -> u64 {
    crate::clock::SystemTime::now().duration_since(crate::clock::SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn sample_points() -> Value {
    json!({"available": true, "list": [{"id": "1", "at": 0, "files": [
        {"name": "dhcp", "restorable": true, "changed": true},
        {"name": "sqm", "restorable": true, "changed": false},
        {"name": "wireless", "restorable": false, "changed": false},
    ]}]})
}

fn system(ui: &mut Ui, st: &mut State, now: f64) {
    let p = pal(ui);
    card(ui, |ui| {
        title(ui, "Router");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            for (label, name, title, text) in [
                ("Reconnect WAN", "wan", "Reconnect the internet?", "The connection drops for a moment."),
                ("Restart router", "reboot", "Restart the router?", "Everything loses its connection for a few minutes."),
            ] {
                if button(ui, label, false).clicked() {
                    st.ops.ask = Some(Ask { title, text: tr(text), path: "/api/action", body: json!({"name": name}), token: None });
                }
            }
        });
    });
    ui.add_space(12.0);
    card(ui, |ui| {
        title(ui, "Restore points");
        muted(ui, "Copies of the settings on the router. Passwords are left out of them.");
        ui.add_space(6.0);
        if button(ui, "Take a restore point", true).clicked() {
            send(st, now, "/api/snapshots", json!({"action": "take"}), None);
        }
        let Some(v) = source(ui, st, "/api/snapshots", sample_points()) else { return };
        let list = v["list"].as_array().cloned().unwrap_or_default();
        if list.is_empty() {
            muted(ui, "No restore points yet.");
        }
        for point in &list {
            let id = point["id"].as_str().unwrap_or("").to_string();
            let at = point["at"].as_u64().unwrap_or(0);
            ui.add_space(8.0);
            let when = if at == 0 { tr("Today") } else { day_and_time(unix_now().saturating_sub(at)) };
            ui.label(raw(when, fs::BASE, p.ink).strong());
            for f in point["files"].as_array().cloned().unwrap_or_default() {
                let name = f["name"].as_str().unwrap_or("").to_string();
                let changed = f["changed"] == true;
                ui.horizontal(|ui| {
                    ui.label(raw(&name, fs::BASE, p.ink2));
                    muted(ui, if changed { "Differs from now" } else { "Same as now" });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if changed && f["restorable"] == true && link(ui, "Restore").clicked() {
                            let body = json!({"id": id, "file": name});
                            let text = trf("The file {} goes back to this copy. You then have 30 seconds to keep it.", &[&name]);
                            st.ops.ask = Some(Ask { title: "Restore this file?", text, path: "/api/snapshots/restore", body, token: Some(("snapshot.restore", format!("{id}:{name}"))) });
                        }
                        if changed && !st.sample && link(ui, "Differences").clicked() {
                            let this = Some((id.clone(), name.clone()));
                            st.ops.diff = if st.ops.diff == this { None } else { this };
                        }
                    });
                });
                if st.ops.diff.as_ref().is_some_and(|(i, f)| *i == id && *f == name) {
                    if let Some(d) = ask_agent(ui, st, &format!("/api/snapshots/diff?id={id}&file={name}")) {
                        for l in d["lines"].as_array().into_iter().flatten() {
                            let back = l["t"] == "+";
                            let text = format!("{} {}", if back { "+" } else { "-" }, l["s"].as_str().unwrap_or(""));
                            ui.label(raw(text, fs::SM, if back { p.ok } else { p.bad }).monospace());
                        }
                    }
                }
            }
            hline(ui);
        }
    });
    ui.add_space(12.0);
    card(ui, |ui| {
        title(ui, "Audit log");
        muted(ui, "What was changed from this console.");
        ui.add_space(6.0);
        super::events::audit(ui, st);
    });
}
