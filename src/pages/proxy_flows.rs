
use super::parts::{center, head, line, row, table_width, Col};
use super::{list, mode_seg, shown, size, speed, word, Act, Ask};
use crate::i18n::{tr, trf};
use crate::icons::Icon;
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::{empty_state, modal, search_field};
use crate::State;
use egui::Ui;
use serde_json::Value;

const COLS: [Col; 7] = [("Client", 1.7, false), ("Destination", 2.5, false), ("Protocol", 0.9, false), ("Matched rule", 1.6, false), ("Exit", 1.4, false), ("Traffic", 1.6, true), ("Actions", 1.0, true)];

/// The kind of the connection, as far as its port tells.
fn protocol(c: &Value) -> String {
    match (word(c, "network"), word(c, "port")) {
        ("tcp", "443") => "TCP/TLS".into(),
        ("udp", "443") => "QUIC/UDP".into(),
        (n, _) => n.to_uppercase(),
    }
}

pub(super) fn show(ui: &mut Ui, st: &mut State, status: &Value, flows: Option<&Value>, act: &mut Option<Act>) {
    let p = pal(ui);
    let Some(flows) = flows else {
        muted(ui, "Loading…");
        return;
    };
    let all = list(flows, "conns");
    let is = |c: &Value, filter: usize| match filter {
        1 => c["proxy"] == true,
        2 => c["proxy"] != true && c["blocked"] != true,
        3 => c["blocked"] == true,
        _ => true,
    };
    let labels: Vec<String> = ["All", "Proxy", "Direct", "Blocked"].iter().enumerate()
        .map(|(i, name)| format!("{} ({})", tr(name), all.iter().filter(|c| is(c, i)).count()))
        .collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let one_line = ui.available_width() >= 1000.0;
    let controls = |ui: &mut Ui, st: &mut State, act: &mut Option<Act>| {
        ui.push_id("filter", |ui| seg_raw(ui, &mut st.proxy.filter, &labels));
        ui.add_space(8.0);
        mode_seg(ui, status, act, false);
        if !all.is_empty() && button(ui, "Close all", false).clicked() {
            *act = Some(Act::Ask(Ask::CloseAll));
        }
    };
    if one_line {
        ui.horizontal(|ui| {
            controls(ui, st, act);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| search_field(ui, &mut st.conn_query, "Filter connections", 280.0));
        });
    } else {
        ui.horizontal_wrapped(|ui| controls(ui, st, act));
        search_field(ui, &mut st.conn_query, "Filter connections", 280.0);
    }
    let total = flows["total"].as_u64().unwrap_or(0);
    if total > all.len() as u64 {
        muted(ui, &trf("Showing the {} busiest of {} connections", &[&all.len().to_string(), &total.to_string()]));
    }
    ui.add_space(12.0);
    let q = st.conn_query.trim().to_lowercase();
    let filter = st.proxy.filter;
    let rows: Vec<&Value> = all
        .iter()
        .filter(|c| is(c, filter))
        .filter(|c| q.is_empty() || format!("{} {} {} {} {}", word(c, "host"), word(c, "client"), word(c, "name"), word(c, "rule"), c["chain"]).to_lowercase().contains(&q))
        .collect();
    if rows.is_empty() {
        card(ui, |ui| {
            empty_state(ui, Icon::Traffic, "No matching connections", None);
        });
    } else {
        let wide = table_width(ui, 900.0);
        egui::ScrollArea::horizontal().show(ui, |ui| {
            let widths = head(ui, &COLS, wide);
            for c in rows {
                let chain: Vec<String> = list(c, "chain").iter().rev().filter_map(Value::as_str).map(shown).collect();
                let host = match word(c, "port") { "" => word(c, "host").to_string(), port => format!("{}:{port}", word(c, "host")) };
                let name = c["name"].as_str();
                let ip = word(c, "client");
                let exit = list(c, "chain").first().and_then(Value::as_str).map_or_else(|| "—".into(), shown);
                let color = if c["blocked"] == true { p.bad } else if c["proxy"] == true { p.blue } else { p.ok };
                let number = |k: &str| c[k].as_u64().unwrap_or(0);
                let clicked = row(ui, word(c, "id"), &COLS, &widths, 52.0, |ui, i| match i {
                    0 => {
                        center(ui, if name.is_some() { 2 } else { 1 });
                        line(ui, name.unwrap_or(ip), 13.0, p.ink);
                        if name.is_some() {
                            line(ui, ip, 11.0, p.ink3);
                        }
                    }
                    4 => {
                        ui.add_space(16.0);
                        badge(ui, &exit, color, p.subtle);
                    }
                    5 => {
                        center(ui, 2);
                        line(ui, &size(number("up") + number("down")), 13.0, p.ink);
                        line(ui, &format!("↑ {}  ↓ {}", speed(&c["up_rate"]), speed(&c["down_rate"])), 11.0, p.ink3);
                    }
                    _ => {
                        center(ui, 1);
                        match i {
                            1 => line(ui, &host, 13.0, p.ink),
                            2 => line(ui, &protocol(c), 12.0, p.ink2),
                            3 => line(ui, word(c, "rule"), 12.0, p.ink2),
                            _ => {
                                if link(ui, "Disconnect").clicked() {
                                    *act = Some(Act::Close(word(c, "id").to_string()));
                                }
                            }
                        }
                    }
                });
                // the whole chain on hover, the details on a click
                if clicked.clicked() {
                    st.proxy.open = Some(word(c, "id").to_string());
                }
                clicked.on_hover_text(chain.join("  >  ")).context_menu(|ui| {
                    if ui.button(tr("Disconnect")).clicked() {
                        *act = Some(Act::Close(word(c, "id").to_string()));
                        ui.close();
                    }
                });
            }
        });
    }
    if let Some(id) = st.proxy.open.clone() {
        details(ui.ctx(), st, all.iter().find(|c| c["id"] == id.as_str()), act);
    }
}

fn details(ctx: &egui::Context, st: &mut State, conn: Option<&Value>, act: &mut Option<Act>) {
    let title = conn.map_or_else(|| tr("Connection ended"), |c| word(c, "host").to_string());
    let (_, close) = modal(ctx, egui::Id::unique("proxy_conn"), 520.0, &title, |ui| {
        let Some(c) = conn else { return };
        let chain: Vec<String> = list(c, "chain").iter().rev().filter_map(Value::as_str).map(shown).collect();
        let client = match c["name"].as_str() { Some(n) => format!("{n} ({})", word(c, "client")), None => word(c, "client").to_string() };
        let number = |k: &str| c[k].as_u64().unwrap_or(0);
        kv(ui, "Client", raw_val(ui, client));
        kv(ui, "Destination", raw_val(ui, format!("{}:{}", word(c, "host"), word(c, "port"))));
        kv(ui, "Protocol", raw_val(ui, format!("{} {}", word(c, "network").to_uppercase(), word(c, "type"))));
        kv(ui, "Rule", raw_val(ui, word(c, "rule")));
        kv(ui, "Path", raw_val(ui, chain.join("  >  ")));
        kv(ui, "Total", raw_val(ui, format!("{} / {}", size(number("up")), size(number("down")))));
        ui.add_space(8.0);
        if button(ui, "Disconnect", false).clicked() {
            *act = Some(Act::Close(word(c, "id").to_string()));
            st.proxy.open = None;
        }
    });
    if close {
        st.proxy.open = None;
    }
}
