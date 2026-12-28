
use super::{list, shown, size, speed, word, Act, Ask};
use crate::i18n::{tr, trf};
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::{modal, search_field, table_header, table_row};
use crate::State;
use egui::Ui;
use serde_json::Value;

const WIDTHS: [f32; 7] = [130.0, 210.0, 60.0, 170.0, 130.0, 150.0, 90.0];

pub(super) fn show(ui: &mut Ui, st: &mut State, flows: Option<&Value>, act: &mut Option<Act>) {
    let p = pal(ui);
    let Some(flows) = flows else {
        muted(ui, "Loading…");
        return;
    };
    let all = list(flows, "conns");
    ui.horizontal_wrapped(|ui| {
        // "Direct" is also a choice of the mode above
        ui.push_id("filter", |ui| seg(ui, &mut st.proxy.filter, &["All", "Proxy", "Direct", "Blocked"], false));
        search_field(ui, &mut st.conn_query, "Filter connections", 260.0);
        if !all.is_empty() && button(ui, "Close all", false).clicked() {
            *act = Some(Act::Ask(Ask::CloseAll));
        }
    });
    let total = flows["total"].as_u64().unwrap_or(0);
    if total > all.len() as u64 {
        muted(ui, &trf("Showing the {} busiest of {} connections", &[&all.len().to_string(), &total.to_string()]));
    }
    ui.add_space(8.0);
    let q = st.conn_query.trim().to_lowercase();
    let filter = st.proxy.filter;
    let rows: Vec<&Value> = all
        .iter()
        .filter(|c| match filter {
            1 => c["proxy"] == true,
            2 => c["proxy"] != true && c["blocked"] != true,
            3 => c["blocked"] == true,
            _ => true,
        })
        .filter(|c| q.is_empty() || format!("{} {} {} {} {}", word(c, "host"), word(c, "client"), word(c, "name"), word(c, "rule"), c["chain"]).to_lowercase().contains(&q))
        .collect();
    card(ui, |ui| {
        if rows.is_empty() {
            muted(ui, "No matching connections");
            return;
        }
        egui::ScrollArea::horizontal().show(ui, |ui| {
            let names = ["Client", "Destination", "Protocol", "Rule", "Exit", "Rate", "Total"];
            let columns: Vec<(&str, f32)> = names.into_iter().zip(WIDTHS).collect();
            table_header(ui, &columns);
            for c in rows {
                let chain: Vec<String> = list(c, "chain").iter().rev().filter_map(Value::as_str).map(shown).collect();
                let host = match word(c, "port") { "" => word(c, "host").to_string(), port => format!("{}:{port}", word(c, "host")) };
                let client = c["name"].as_str().unwrap_or_else(|| word(c, "client"));
                let exit = list(c, "chain").first().and_then(Value::as_str).map_or_else(|| "—".into(), shown);
                let color = if c["blocked"] == true { p.bad } else if c["proxy"] == true { p.blue } else { p.ink2 };
                let number = |k: &str| c[k].as_u64().unwrap_or(0);
                let row = table_row(ui, word(c, "id"), &WIDTHS, |ui, i| {
                    let cell = |ui: &mut Ui, text: &str, color| {
                        let w = ui.available_width();
                        ui.label(raw(fit(ui, text, 12.5, w), 12.5, color));
                    };
                    match i {
                        0 => cell(ui, client, p.ink2),
                        1 => cell(ui, &host, p.ink),
                        2 => cell(ui, &word(c, "network").to_uppercase(), p.ink3),
                        3 => cell(ui, word(c, "rule"), p.ink3),
                        4 => cell(ui, &exit, color),
                        5 => {
                            rl(ui, format!("↑ {}", speed(&c["up_rate"])), 11.5, p.up);
                            rl(ui, format!("↓ {}", speed(&c["down_rate"])), 11.5, p.down);
                        }
                        _ => cell(ui, &size(number("up") + number("down")), p.ink),
                    }
                });
                // the whole chain, and closing, in a menu of the row
                if row.clicked() {
                    st.proxy.open = Some(word(c, "id").to_string());
                }
                row.on_hover_text(chain.join("  >  ")).context_menu(|ui| {
                    if ui.button(crate::i18n::tr("Disconnect")).clicked() {
                        *act = Some(Act::Close(word(c, "id").to_string()));
                        ui.close();
                    }
                });
            }
        });
    });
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
