//! Host services: what the user wrote down as running on the gateway or on a device.

use super::{list, word, Act, Ask, View, NONE};
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::{select, text_input};
use egui::Ui;
use serde_json::{json, Value};

const PROTOCOLS: [&str; 6] = ["http", "https", "tcp", "udp", "ssh", "smb"];

/// The form, open while a service is written or changed.
#[derive(Default)]
pub(super) struct Editor {
    open: Option<Form>,
}

#[derive(Default)]
struct Form {
    id: Option<u64>,
    name: String,
    protocol: usize,
    port: String,
    path: String,
    note: String,
    mac: String,
}

impl Form {
    fn of(s: &Value) -> Form {
        Form {
            id: s["id"].as_u64(), name: word(s, "name").into(), protocol: PROTOCOLS.iter().position(|p| *p == word(s, "protocol")).unwrap_or(0),
            port: s["port"].as_u64().map_or_else(String::new, |p| p.to_string()), path: word(s, "path").into(), note: word(s, "note").into(), mac: word(s, "mac").into(),
        }
    }

    /// What is sent; the agent checks all of it.
    fn value(&self) -> Value {
        json!({"id": self.id, "name": self.name, "protocol": PROTOCOLS[self.protocol.min(PROTOCOLS.len() - 1)], "port": self.port.trim().parse::<u64>().unwrap_or(0),
            "path": self.path, "note": self.note, "mac": self.mac})
    }
}

/// The address a service is opened at, only for web pages and only at a plain address.
fn url(s: &Value) -> Option<String> {
    let protocol = word(s, "protocol");
    let ip: std::net::IpAddr = s["ip"].as_str()?.parse().ok()?;
    let port = s["port"].as_u64()?;
    matches!(protocol, "http" | "https").then(|| format!("{protocol}://{}:{port}{}", if ip.is_ipv6() { format!("[{ip}]") } else { ip.to_string() }, word(s, "path")))
}

pub(super) fn card(ui: &mut Ui, view: &mut View, services: Option<&Value>, act: &mut Option<Act>) {
    let p = pal(ui);
    crate::widgets::card(ui, |ui| {
        ui.horizontal(|ui| {
            title(ui, "Host services");
            if let Some(n) = services.filter(|v| v["available"] == true).map(|v| list(v, "services").len()) {
                ui.label(raw(n.to_string(), 12.0, p.ink3));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if button(ui, "Add service", false).clicked() {
                    view.services.open = Some(Form::default());
                }
            });
        });
        match services {
            None => muted(ui, "Loading…"),
            Some(v) if v["available"] != true => muted(ui, word(v, "reason")),
            Some(v) if list(v, "services").is_empty() => muted(ui, "No service is written down yet."),
            Some(v) => {
                for s in list(v, "services") {
                    ui.add_space(6.0);
                    hline(ui);
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        // name over what and where, the actions at the right edge
                        ui.allocate_ui_with_layout(egui::vec2((ui.available_width() - 190.0).max(120.0), 34.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add(egui::Label::new(egui::RichText::new(word(s, "name")).size(13.0).color(p.ink).strong()).truncate());
                            let host = s["host"].as_str().or_else(|| s["mac"].as_str().filter(|m| !m.is_empty())).map_or_else(|| crate::i18n::tr("Gateway"), String::from);
                            let port = s["port"].as_u64().map_or_else(|| NONE.into(), |p| p.to_string());
                            let line = format!("{} / {port}{} · {host}", word(s, "protocol").to_uppercase(), word(s, "path"));
                            ui.add(egui::Label::new(raw(line, 11.0, p.ink3)).truncate());
                            if !word(s, "note").is_empty() {
                                ui.add(egui::Label::new(raw(word(s, "note"), 11.0, p.ink3)).truncate());
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if link(ui, "Delete").clicked() {
                                if let Some(id) = s["id"].as_u64() {
                                    *act = Some(Act::Ask(Ask::Delete(id, word(s, "name").into())));
                                }
                            }
                            if link(ui, "Edit").clicked() {
                                view.services.open = Some(Form::of(s));
                            }
                            if let Some(url) = url(s) {
                                if link(ui, "Open").clicked() {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                                }
                            }
                        });
                    });
                }
            }
        }
        let Some(form) = &mut view.services.open else { return };
        ui.add_space(10.0);
        hline(ui);
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            text_input(ui, &mut form.name, "Name", 180.0, false);
            select(ui, "service-protocol", &mut form.protocol, &PROTOCOLS, 90.0);
            text_input(ui, &mut form.port, "Port", 70.0, false);
            text_input(ui, &mut form.path, "Path", 140.0, false);
        });
        ui.horizontal_wrapped(|ui| {
            text_input(ui, &mut form.mac, "MAC address, empty for the gateway", 250.0, false);
            text_input(ui, &mut form.note, "Note", 260.0, false);
        });
        let mut close = false;
        ui.horizontal(|ui| {
            if button(ui, "Save", true).clicked() {
                *act = Some(Act::Save(form.value()));
                close = true;
            }
            close |= button(ui, "Cancel", false).clicked();
        });
        if close {
            view.services.open = None;
        }
    });
}
