//! The overview: the core's rail beside throughput, visited regions and rankings. After

use super::parts::{center, head, line, part, row, split, table_width, Col};
use super::{delay_color, list, map, mbps, mode_seg, shown, size, total, trouble, word, Act, Data, View, DIMS, WINDOWS};
use crate::i18n::{tr, trf};
use crate::sim::fmt_rate;
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::search_field;
use crate::{Module, State};
use egui::{pos2, vec2, Color32, Rect, Sense, Ui};
use serde_json::Value;

/// Bars of the live chart.
const SAMPLES: usize = 160;
/// How often the agent looks at the connections, in seconds.
const EVERY_S: usize = 5;

pub(super) fn show(ui: &mut Ui, st: &mut State, status: &Value, data: &Data, act: &mut Option<Act>) {
    let mut open = None;
    let width = (ui.available_width() * 0.23).clamp(290.0, 340.0);
    split(ui, "proxy_rail", width, |ui, rail| {
        if rail {
            core(ui, status, data, act, &mut open);
            part(ui);
            split_bar(ui, st, data);
            part(ui);
            latency(ui, status, act);
            protocols(ui, data);
            apps(ui, st, data);
        } else {
            trouble(ui, st, data);
            throughput(ui, data);
            part(ui);
            regions(ui, st, data);
            part(ui);
            ranking(ui, st, data, &mut open);
        }
    });
    if let Some(tab) = open {
        st.go(Module::Proxy, tab);
    }
}

fn head_line(ui: &mut Ui, title: &str, right: impl FnOnce(&mut Ui)) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.label(rt(title, 13.0, p.ink).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
    ui.add_space(4.0);
}

fn core(ui: &mut Ui, status: &Value, data: &Data, act: &mut Option<Act>, open: &mut Option<usize>) {
    let p = pal(ui);
    head_line(ui, "Proxy core & routing", |ui| {
        ui.label(rt("Running", 12.0, p.ok));
    });
    mode_seg(ui, status, act, true);
    ui.add_space(6.0);
    kv(ui, "Core version", raw_val(ui, status["version"].as_str().unwrap_or("—")));
    let memory = status["memory"].as_u64().map_or_else(|| "—".into(), size);
    kv(ui, "Network stack / memory", raw_val(ui, format!("{} / {memory}", status["tun_stack"].as_str().unwrap_or("—"))));
    if let Some(n) = data.flows.as_ref().and_then(|f| f["total"].as_u64()) {
        ui.horizontal(|ui| {
            ui.label(rt("Active connections", 13.0, p.ink2));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if link(ui, &trf("{} connections", &[&n.to_string()])).clicked() {
                    *open = Some(2);
                }
            });
        });
    }
    let rules = status["rules"].as_u64().map_or_else(|| "—".into(), |r| r.to_string());
    ui.horizontal(|ui| {
        ui.label(rt("Routing", 13.0, p.ink2));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if link(ui, &trf("{} groups / {} rules", &[&list(status, "groups").len().to_string(), &rules])).clicked() {
                *open = Some(1);
            }
        });
    });
}

/// The counted traffic of the chosen window, when it is there.
fn counted<'a>(st: &State, data: &'a Data) -> Option<&'a Value> {
    data.traffic.as_ref().filter(|t| t["window"] == WINDOWS[st.proxy.window])
}

fn sums(t: &Value) -> (u64, u64) {
    let n = |k: &str| t[k].as_u64().unwrap_or(0);
    (n("proxy_up").saturating_add(n("proxy_down")), n("direct_up").saturating_add(n("direct_down")))
}

/// A bar of parts side by side.
fn stacked(ui: &mut Ui, parts: &[(f32, Color32)]) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    ui.painter().rect_filled(r, 3.0, p.subtle);
    let all: f32 = parts.iter().map(|x| x.0).sum::<f32>().max(1.0);
    let mut x = r.left();
    for (n, color) in parts {
        let w = r.width() * n / all;
        ui.painter().rect_filled(Rect::from_min_size(pos2(x, r.top()), vec2(w, r.height())), 3.0, *color);
        x += w;
    }
}

fn legend(ui: &mut Ui, color: Color32, name: &str, figure: &str) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        dot(ui, color);
        ui.label(rt(name, 13.0, p.ink2));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(raw(figure, 13.0, color).strong());
        });
    });
}

fn split_bar(ui: &mut Ui, st: &State, data: &Data) {
    let p = pal(ui);
    let t = counted(st, data).filter(|t| t["since_s"].is_u64());
    let (proxy, direct) = t.map_or((0, 0), sums);
    head_line(ui, "Traffic split", |ui| {
        if t.is_some() {
            ui.label(raw(trf("{} via proxy", &[&format!("{:.1}%", proxy as f64 * 100.0 / proxy.saturating_add(direct).max(1) as f64)]), 12.0, p.blue));
        }
    });
    let Some(t) = t else {
        muted(ui, if counted(st, data).is_some() { "Nothing has been counted yet." } else { "Loading…" });
        return;
    };
    stacked(ui, &[(proxy as f32, p.blue), (direct as f32, p.ok)]);
    ui.add_space(4.0);
    legend(ui, p.blue, "Proxy", &size(proxy));
    legend(ui, p.ok, "Direct", &size(direct));
    if t["past"].is_object() {
        kv(ui, "Past the proxy core", raw_val(ui, size(total(&t["past"]))));
    }
    muted(ui, &trf("Counted since {}", &[&ago(t["since_s"].as_u64().unwrap_or(0))]));
}

fn latency(ui: &mut Ui, status: &Value, act: &mut Option<Act>) {
    let p = pal(ui);
    head_line(ui, "Node latency", |ui| {
        if link(ui, "Test again").clicked() {
            *act = Some(Act::Delay(String::new()));
        }
    });
    let mut nodes: Vec<(&str, u64)> = status["delays"].as_object().into_iter().flatten()
        .filter(|(n, _)| !["DIRECT", "REJECT", "PASS"].contains(&n.as_str()) && !list(status, "groups").iter().any(|g| g["name"] == n.as_str()))
        .filter_map(|(n, d)| Some((n.as_str(), d.as_u64().filter(|d| *d > 0)?)))
        .collect();
    nodes.sort_by_key(|n| n.1);
    if nodes.is_empty() {
        muted(ui, "No node has been measured yet.");
    }
    for (name, delay) in nodes.into_iter().take(6) {
        ui.horizontal(|ui| {
            ui.label(raw(shown(name), 13.0, p.ink));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(raw(format!("{delay} ms"), 12.5, delay_color(p, Some(delay))));
            });
        });
    }
}

/// What kind of traffic the open connections carry, by their number.
fn protocol(c: &Value) -> usize {
    match (word(c, "network"), word(c, "port")) {
        (_, "53" | "853") => 2,
        ("tcp", _) => 0,
        ("udp", "443") => 1,
        _ => 3,
    }
}

fn protocols(ui: &mut Ui, data: &Data) {
    let p = pal(ui);
    let conns = data.flows.as_ref().map_or(&[][..], |f| list(f, "conns"));
    if conns.is_empty() {
        return;
    }
    part(ui);
    head_line(ui, "Live protocols", |_| {});
    let mut counts = [0usize; 4];
    conns.iter().for_each(|c| counts[protocol(c)] += 1);
    let colors = [p.blue, p.ok, p.warn, p.ink3];
    stacked(ui, &counts.iter().zip(colors).map(|(n, c)| (*n as f32, c)).collect::<Vec<_>>());
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        for ((name, n), color) in ["TCP", "QUIC", "DNS", "Other"].into_iter().zip(counts).zip(colors) {
            dot(ui, color);
            ui.label(rt(format!("{} {}%", tr(name), n * 100 / conns.len()), 12.0, p.ink2));
        }
    });
}

fn apps(ui: &mut Ui, st: &State, data: &Data) {
    let p = pal(ui);
    let apps = counted(st, data).map_or(&[][..], |t| list(t, "apps"));
    if apps.is_empty() {
        return;
    }
    part(ui);
    head_line(ui, "App categories", |_| {});
    for a in apps {
        ui.horizontal(|ui| {
            ui.label(rt(word(a, "key"), 13.0, p.ink));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(raw(size(a["bytes"].as_u64().unwrap_or(0)), 12.5, p.ink2));
            });
        });
    }
}

/// Upload blue upwards, download green downwards, one bar per sample, newest on the right.
fn live_chart(ui: &mut Ui, rates: &[Option<(f32, f32)>], height: f32) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let top = |i: fn(&(f32, f32)) -> f32| rates.iter().flatten().map(i).fold(0.1f32, f32::max);
    let (up_top, down_top) = (top(|r| r.0), top(|r| r.1));
    // one scale, with the middle line where both peaks fit
    let mid = r.top() + (up_top / (up_top + down_top)).clamp(0.2, 0.8) * r.height();
    let scale = ((mid - r.top()) / up_top).min((r.bottom() - mid - 1.0) / down_top);
    chart_grid(ui.painter(), ui, r);
    let step = r.width() / SAMPLES as f32;
    let half = (step * 0.3).max(1.0);
    for (i, rate) in rates.iter().rev().take(SAMPLES).enumerate() {
        let x = r.right() - step * (i as f32 + 0.5);
        if let Some((up, down)) = *rate {
            ui.painter().rect_filled(Rect::from_min_max(pos2(x - half, mid - up * scale), pos2(x + half, mid)), 0.0, p.up);
            ui.painter().rect_filled(Rect::from_min_max(pos2(x - half, mid + 1.0), pos2(x + half, mid + 1.0 + down * scale)), 0.0, p.down);
        }
    }
}

fn throughput(ui: &mut Ui, data: &Data) {
    let p = pal(ui);
    let rates: Vec<Option<(f32, f32)>> = data.flows.as_ref().map_or_else(Vec::new, |f| list(f, "history").iter().map(|r| Some((mbps(&r[0])?, mbps(&r[1])?))).collect());
    let minutes = rates.len().min(SAMPLES) * EVERY_S / 60;
    let peak = rates.iter().flatten().fold(None, |m: Option<(f32, f32)>, r| Some(m.map_or(*r, |m| (m.0.max(r.0), m.1.max(r.1)))));
    ui.horizontal_wrapped(|ui| {
        ui.label(rt("Proxy throughput", 16.0, p.ink).strong());
        match rates.last().copied().flatten() {
            Some((u, d)) => arrow_text(ui, u, d, 13.0),
            None => muted(ui, "—"),
        }
        if let Some((u, d)) = peak {
            ui.add_space(10.0);
            rl(ui, format!("{}  ↑ {}  ↓ {}", tr("Peak"), fmt_rate(u), fmt_rate(d)), 12.0, p.ink3);
        }
    });
    muted(ui, "Only traffic attributed to proxy connections");
    ui.add_space(6.0);
    live_chart(ui, &rates, 150.0);
    ui.horizontal(|ui| {
        if minutes > 0 {
            muted(ui, &trf("Last {} min", &[&minutes.to_string()]));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| muted(ui, "Now"));
    });
}

fn regions(ui: &mut Ui, st: &mut State, data: &Data) {
    let p = pal(ui);
    ui.horizontal_wrapped(|ui| {
        ui.label(rt("Traffic by region", 16.0, p.ink).strong());
        ui.add_space(8.0);
        seg(ui, &mut st.proxy.window, &["24 h", "7 days", "30 days", "90 days"], false);
        dot(ui, p.ok);
        ui.label(rt("Direct", 12.0, p.ink3));
        dot(ui, p.blue);
        ui.label(rt("Proxy", 12.0, p.ink3));
    });
    ui.add_space(8.0);
    let Some(t) = counted(st, data) else {
        muted(ui, "Loading…");
        return;
    };
    let rows = list(t, "countries");
    if rows.is_empty() {
        muted(ui, "No region has been counted yet.");
        return;
    }
    let (proxy, direct) = sums(t);
    let all = proxy.saturating_add(direct);
    let width = ui.available_width();
    let View { region, home, .. } = &mut st.proxy;
    let table = |ui: &mut Ui, region: &mut Option<String>| {
        const COLS: [Col; 4] = [("Region", 1.3, false), ("Direct", 1.0, true), ("Proxy", 1.0, true), ("Share", 1.1, true)];
        let wide = table_width(ui, 300.0);
        let widths = head(ui, &COLS, wide);
        for r in rows.iter().take(8) {
            let code = word(r, "key");
            let name = if code == "?" { tr("Unknown") } else { code.to_string() };
            let proxied = r["proxied"].as_u64().unwrap_or(0);
            let through = total(r).saturating_sub(proxied);
            let share = total(r) as f32 / all.max(1) as f32;
            let clicked = row(ui, code, &COLS, &widths, 34.0, |ui, i| {
                if i == 3 {
                    ui.add_space(5.0);
                    line(ui, &format!("{:.1}%", share * 100.0), 11.0, p.ink2);
                    progress(ui, share, if proxied * 2 >= total(r) { p.blue } else { p.ok }, 3.0);
                    return;
                }
                center(ui, 1);
                let figure = |n: u64| if n == 0 { "—".into() } else { size(n) };
                match i {
                    0 => line(ui, &name, 13.0, p.ink),
                    1 => line(ui, &figure(through), 12.0, p.ok),
                    _ => line(ui, &figure(proxied), 12.0, p.blue),
                }
            });
            if clicked.clicked() {
                *region = (region.as_deref() != Some(code)).then(|| code.to_string());
            }
        }
    };
    if width >= 760.0 {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            ui.allocate_ui_with_layout(vec2(width - 374.0, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(width - 374.0);
                map::map(ui, rows, region, home.as_deref());
            });
            ui.allocate_ui_with_layout(vec2(360.0, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(360.0);
                ui.spacing_mut().item_spacing.x = 8.0;
                table(ui, region);
            });
        });
    } else {
        map::map(ui, rows, region, home.as_deref());
        table(ui, region);
    }
    if let Some(chosen) = rows.iter().find(|r| Some(word(r, "key")) == region.as_deref()) {
        ui.add_space(8.0);
        card(ui, |ui| map::details(ui, chosen, all, region, home));
    }
}

fn ranking(ui: &mut Ui, st: &mut State, data: &Data, open: &mut Option<usize>) {
    let p = pal(ui);
    let kinds = ["Top domains", "Rule hits", "Exit nodes", "Clients"];
    if ui.available_width() >= 660.0 {
        ui.horizontal(|ui| {
            seg(ui, &mut st.proxy.rank, &kinds, false);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| search_field(ui, &mut st.proxy.find, "Filter", 220.0));
        });
    } else {
        seg(ui, &mut st.proxy.rank, &kinds, false);
        search_field(ui, &mut st.proxy.find, "Filter", 220.0);
    }
    ui.add_space(8.0);
    let Some(t) = counted(st, data) else {
        muted(ui, "Loading…");
        return;
    };
    let q = st.proxy.find.trim().to_lowercase();
    let rank = st.proxy.rank.min(3);
    let rows: Vec<&Value> = list(t, DIMS[rank]).iter().filter(|r| q.is_empty() || format!("{} {}", word(r, "key"), word(r, "name")).to_lowercase().contains(&q)).collect();
    if rows.is_empty() {
        muted(ui, "Nothing to rank");
        return;
    }
    let (proxy, direct) = sums(t);
    let all = proxy.saturating_add(direct).max(1) as f32;
    let name_head = ["Domain", "Rule", "Exit node", "Client"][rank];
    let cols: [Col; 6] = [(name_head, 2.6, false), ("Route", 0.9, false), ("Traffic share", 1.6, false), ("Upload / download", 1.7, true), ("Connections", 0.8, true), ("Total", 0.9, true)];
    let wide = table_width(ui, 680.0);
    egui::ScrollArea::horizontal().show(ui, |ui| {
        let widths = head(ui, &cols, wide);
        for r in rows {
            let name = r["name"].as_str().unwrap_or_else(|| word(r, "key"));
            let proxied = r["proxy"] == true;
            let color = if proxied { p.blue } else { p.ok };
            let clicked = row(ui, name, &cols, &widths, 40.0, |ui, i| {
                if i == 2 {
                    ui.add_space(17.0);
                    progress(ui, total(r) as f32 / all, color, 6.0);
                    return;
                }
                let number = |k: &str| r[k].as_u64().unwrap_or(0);
                if i == 1 {
                    ui.add_space(10.0);
                    badge(ui, if proxied { "Proxy" } else { "Direct" }, color, p.subtle);
                    return;
                }
                center(ui, 1);
                match i {
                    0 => line(ui, &shown(name), 13.0, p.ink),
                    3 => line(ui, &format!("↑ {}   ↓ {}", size(number("up")), size(number("down"))), 12.0, p.ink2),
                    4 => line(ui, &r["conns"].as_u64().map_or_else(|| "—".into(), |n| n.to_string()), 12.0, p.ink2),
                    _ => line(ui, &size(total(r)), 13.0, p.ink),
                }
            });
            if clicked.clicked() {
                st.conn_query = name.to_string();
                st.proxy.filter = 0;
                *open = Some(2);
            }
        }
    });
}
