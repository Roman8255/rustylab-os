//! The network sections of the settings: WAN, LAN & DHCP, DNS, port forwarding, exposure and
//! `settings_net_sample.rs`, so there is one way of drawing.

#[path = "settings_net_sample.rs"]
mod sample;
#[path = "settings_setup.rs"]
mod setup;
#[path = "settings_look.rs"]
pub(super) mod look;

use crate::agent::Reply;
use crate::icons::Icon;
use crate::i18n::{tr, trf};
use crate::theme::{self, pal};
use crate::widgets::*;
use crate::widgets_controls::{confirm, empty_state, search_field, select, text_input, toggle};
use crate::{Module, State};
use egui::{vec2, Sense, Ui, UiBuilder};
use serde_json::{json, Value};
use std::time::Duration;
use super::kit;
use look::{chip, entry, facts, line, mono, pad, panel, tag};

/// (place in the addresses of the settings page, name in the side list). Further sections of the
/// settings join here.
pub const SECTIONS: [(usize, &str); 14] = [(SETUP, "Easy setup"), (0, "General"), (1, "Security & zone firewall"), (2, "Broadband WAN"), (3, "LAN & DHCP"), (4, "Custom DNS"), (ADBLOCK, "Ad blocker"), (5, "Port forwarding"), (6, "Exposure & notifications"), (7, "VPN / Tailscale"), (8, "SQM traffic shaping"), (super::ops::CRON, "Scheduled tasks"), (super::ops::AI, "AI & API"), (super::ops::SYSTEM, "System & firmware")];
/// The section of the easy setup.
const SETUP: usize = 13;
/// The section of the ad blocker.
pub const ADBLOCK: usize = 12;
const POSTS: [&str; 8] = ["/api/adblock", "/api/gateway/forwards", "/api/gateway/upnp", "/api/gateway/sqm", "/api/gateway/dns", "/api/gateway/notify", "/api/gateway/notify-test", "/api/action"];
const EVERY: Duration = Duration::from_secs(10);
const KINDS: [&str; 5] = ["All categories", "Static reservation", "Dynamic lease", "Seen only", "Conflict"];
const KIND_IDS: [&str; 4] = ["static", "dynamic", "observed", "conflict"];
const PROTOS: [(&str, &str); 3] = [("tcp", "TCP"), ("udp", "UDP"), ("tcp udp", "TCP+UDP")];
const EVENTS: [(&str, &str); 3] = [("wan", "Internet drops or comes back"), ("address", "Public address changed"), ("device", "New device joins the network")];
const PREVIEW: usize = 12;

/// What the sections remember between two frames.
#[derive(Default)]
pub struct View {
    setup: setup::View,
    kind: usize,
    find: String,
    all: bool,
    /// The form of a new port forward is open.
    adding: bool,
    // new port forward
    name: String,
    proto: usize,
    outside: String,
    target: String,
    inside: String,
    // new local name
    domain: String,
    address: String,
    // ad blocker: the list chosen before it is on, and a name to let through
    blocklist: Option<usize>,
    allow: String,
    // SQM: what was typed, per queue
    queue: String,
    up: String,
    down: String,
    // notifications
    webhook: String,
    token: String,
    chat: String,
    ask: Option<Ask>,
    error: Option<String>,
}

/// A change that waits for the user's yes.
#[derive(Clone)]
struct Ask {
    title: String,
    text: String,
    path: &'static str,
    body: Value,
    /// Operation and target of the one-use token; none for changes the agent takes without.
    token: Option<(&'static str, String)>,
    danger: bool,
}

/// One entry of the side list; `wide` fills the column.
fn nav_item(ui: &mut Ui, at: usize, name: &str, on: bool, wide: bool) -> bool {
    let p = pal(ui);
    let text = tr(name);
    let width = if wide { ui.available_width() } else { text_width(ui, &text, 12.5) + 46.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 36.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, &text));
    let radius = f32::from(theme::r::SM);
    if on || resp.hovered() {
        ui.painter().rect_filled(rect, radius, if on { p.selected } else { p.hover });
    }
    let color = if on { p.blue } else { p.ink };
    let icon = egui::Rect::from_center_size(egui::pos2(rect.left() + 19.0, rect.center().y), vec2(14.0, 14.0));
    look::section_icon(ui.painter(), at, icon, color);
    let shown = fit(ui, &text, 12.5, width - 42.0);
    ui.painter().text(egui::pos2(rect.left() + 36.0, rect.center().y), egui::Align2::LEFT_CENTER, shown, egui::FontId::proportional(12.5), color);
    focus_ring(ui, rect, radius, &resp);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// The side list beside the section; a narrow window gets it above.
pub fn frame(ui: &mut Ui, st: &mut State, add: impl FnOnce(&mut Ui, &mut State)) {
    let p = pal(ui);
    let full = ui.available_rect_before_wrap();
    let tab = st.tab[Module::Settings.idx()];
    // a section without a page of its own shows the general one
    let on = if SECTIONS.iter().any(|s| s.0 == tab) { tab } else { 0 };
    let list = |ui: &mut Ui, st: &mut State, wide: bool| {
        for (i, name) in SECTIONS {
            if nav_item(ui, i, name, on == i, wide) {
                st.tab[Module::Settings.idx()] = i;
            }
        }
    };
    if full.width() < 760.0 {
        ui.horizontal_wrapped(|ui| list(ui, st, false));
        return add(ui, st);
    }
    let (side, rest) = full.split_left_right_at_x(full.left() + 228.0);
    let inner = side.shrink2(vec2(16.0, 16.0));
    ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            list(ui, st, true);
        })
    });
    // what runs here, at the foot of the list when there is room for it
    let foot = egui::Rect::from_min_max(egui::pos2(inner.left(), inner.bottom() - 48.0), inner.max);
    if foot.top() > inner.top() + 38.0 * SECTIONS.len() as f32 + 8.0 {
        ui.painter().line_segment([foot.left_top(), foot.right_top()], egui::Stroke::new(1.0, p.hairline));
        let left = foot.left() + 8.0;
        let name = concat!("RustyLab OS ", env!("CARGO_PKG_VERSION"));
        ui.painter().text(egui::pos2(left, foot.top() + 16.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(11.5), p.ink2);
        if !st.hostname.trim().is_empty() {
            let host = fit(ui, st.hostname.trim(), 11.0, foot.width() - 16.0);
            ui.painter().text(egui::pos2(left, foot.top() + 33.0), egui::Align2::LEFT_CENTER, host, egui::FontId::proportional(11.0), p.ink3);
        }
    }
    ui.painter().line_segment([side.right_top(), side.right_bottom()], egui::Stroke::new(1.0, p.hairline));
    ui.scope_builder(UiBuilder::new().max_rect(rest), |ui| add(ui, st));
}

/// Draws the section of this tab; `false`: it is not one of these.
pub fn show(ui: &mut Ui, st: &mut State, tab: usize) -> bool {
    if tab == 0 || !SECTIONS.iter().any(|s| s.0 == tab) {
        return false;
    }
    let now = ui.ctx().input(|i| i.time);
    for path in POSTS {
        if let Some(r) = st.agent.take_result(path) {
            match r {
                Ok(_) => st.net.error = None,
                Err(e) => st.net.error = Some(e),
            }
        }
    }
    super::body(ui, |ui| {
        // never wider than the window: that would cut off the right edge
        ui.set_max_width(look::WIDTH.min(ui.available_width()));
        let p = pal(ui);
        if let Some(e) = &st.net.error {
            ui.label(raw(tr(e), 12.5, p.bad));
            ui.add_space(8.0);
        }
        match tab {
            1 => firewall(ui, st),
            2 => wan(ui, st),
            3 => lan(ui, st),
            4 => dns(ui, st),
            ADBLOCK => adblock(ui, st),
            5 => forwards(ui, st),
            6 => {
                exposure(ui, st);
                ui.add_space(16.0);
                notify(ui, st, now);
            }
            7 => vpn(ui, st),
            SETUP => setup::show(ui, st),
            _ => sqm(ui, st),
        }
    });
    dialog(ui.ctx(), st, now);
    true
}

/// A change of the easy setup is looked after on every page.
pub fn follow_setup(ctx: &egui::Context, st: &mut State) {
    setup::follow(ctx, st);
}

/// Where the router went with it.
pub fn setup_hint(st: &State) -> Option<String> {
    setup::hint(&st.net.setup)
}

fn dialog(ctx: &egui::Context, st: &mut State, now: f64) {
    let ask = st.net.ask.clone();
    let (title, text, danger) = ask.as_ref().map_or_else(Default::default, |a| (a.title.clone(), a.text.clone(), a.danger));
    let Some(yes) = confirm(ctx, egui::Id::unique("net_ask"), ask.is_some(), &title, &text, "Confirm", danger) else { return };
    st.net.ask = None;
    if let Some(ask) = ask.filter(|_| yes) {
        send(st, ask.path, ask.body, ask.token, now);
    }
}

fn send(st: &mut State, path: &'static str, body: Value, token: Option<(&str, String)>, now: f64) {
    st.net.error = None;
    if st.sample {
        st.notify_toast(now, tr("Done in the sample home"));
        return;
    }
    match token {
        Some((op, target)) => st.agent.post_confirmed(path, body, op, &target),
        None => st.agent.post(path, body),
    };
}

/// The answer for `path`, or why there is none.
fn ask(st: &mut State, path: &str) -> Result<Value, String> {
    if st.sample {
        return Ok(sample::answer(path));
    }
    match st.agent.get(path, EVERY) {
        Reply::Ready(v) if v["available"] == false => Err(v["reason"].as_str().unwrap_or("Not available on this router.").to_string()),
        Reply::Ready(v) => Ok(v.clone()),
        Reply::Loading => Err("Loading…".into()),
        Reply::Failed(e) => Err(e.to_string()),
        Reply::Off => Err("These settings need the router agent. Enter its address under Router connection in General.".into()),
    }
}

/// The answer for a part of a panel, or `None` after saying why there is none.
fn read(ui: &mut Ui, st: &mut State, path: &str) -> Option<Value> {
    ask(st, path).map_err(|why| pad(ui, |ui| muted(ui, &why))).ok()
}

/// The answer a whole section lives on; without it a card says why and what the router does know.
fn need(ui: &mut Ui, st: &mut State, path: &str, icon: Icon, name: &str) -> Option<Value> {
    ask(st, path).map_err(|why| missing(ui, st, icon, name, &why)).ok()
}

fn missing(ui: &mut Ui, st: &mut State, icon: Icon, name: &str, why: &str) {
    let known = known_facts(st);
    kit::unavailable(ui, icon, name, &tr(why), &known);
}

/// What the router tells about itself and its network, whatever else it lacks.
pub(super) fn known_facts(st: &mut State) -> Vec<(&'static str, String)> {
    let mut facts = Vec::new();
    if let Ok(v) = ask(st, "/api/status") {
        for (label, key) in [("Router", "model"), ("Firmware", "release")] {
            facts.push((label, text(&v, key).to_string()));
        }
    }
    let network = ask(st, "/api/network").unwrap_or_default();
    let none = Value::Null;
    let lan = list(&network, "interfaces").iter().find(|i| text(i, "name") == "lan").unwrap_or(&none);
    let joined = |k: &str| list(lan, k).iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
    facts.extend([("Router address", joined("ipv4")), ("Gateway", text(lan, "gateway").to_string()), ("DNS servers", joined("dns"))]);
    facts.retain(|f| !f.1.is_empty());
    facts
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn or_dash(s: &str) -> String {
    if s.is_empty() { "—".into() } else { s.into() }
}

/// Two lines in a panel: a name and its details.
fn named(ui: &mut Ui, main: &str, detail: &str, end: impl FnOnce(&mut Ui)) {
    let p = pal(ui);
    entry(ui, 54.0, |ui| {
        line(ui, raw(main, 13.0, p.ink).strong());
        // only the monospace font has the arrow
        let detail = if detail.contains('→') { mono(detail, 11.5, p.ink3) } else { raw(detail, 12.0, p.ink3) };
        line(ui, detail);
    }, end);
}

pub(super) fn count(n: usize) -> String {
    if n == 1 {
        return tr("1 entry");
    }
    trf("{} entries", &[&n.to_string()])
}

pub(super) fn unix_seconds() -> u64 {
    crate::clock::SystemTime::now().duration_since(crate::clock::SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn age(t: Option<u64>) -> String {
    let now = unix_seconds();
    t.filter(|t| *t <= now).map_or_else(|| "—".into(), |t| ago(now - t))
}

fn firewall(ui: &mut Ui, st: &mut State) {
    let Some(v) = need(ui, st, "/api/policy/zones", Icon::Shield, "Zone firewall") else { return };
    let p = pal(ui);
    let (zones, rules) = (list(&v, "zones"), list(&v, "rules"));
    let on = rules.iter().filter(|r| r["enabled"] == true).count();
    kit::section_head(ui, "Zone firewall", "", |ui| {
        if button(ui, "Manage zone matrix", false).clicked() {
            st.go(Module::Policy, 0);
        }
    });
    kit::stat_tiles(ui, &[("Active", on.to_string(), String::new()), ("Disabled", (rules.len() - on).to_string(), String::new()), ("Zones", zones.len().to_string(), String::new())]);
    ui.add_space(4.0);
    panel(ui, "Zone rules", &count(rules.len()), |_| {}, |ui| {
        if rules.is_empty() {
            pad(ui, |ui| {
                empty_state(ui, Icon::Shield, "No rules between zones.", None);
            });
        }
        for r in rules {
            let (label, fg, bg) = match text(r, "action") {
                "ACCEPT" => ("Allow", p.ok, p.ok_soft),
                _ => ("Block", p.bad, p.bad_soft),
            };
            entry(ui, 54.0, |ui| {
                line(ui, raw(or_dash(text(r, "name")), 13.0, p.ink).strong());
                ui.horizontal(|ui| {
                    ui.label(mono(format!("{} → {}", text(r, "src"), text(r, "dest")), 11.0, p.ink3));
                    chip(ui, label, fg, bg);
                    ui.label(mono(format!("{} {}", text(r, "proto").to_uppercase(), text(r, "port")), 11.0, p.ink3));
                });
            }, |ui| {
                if r["enabled"] == true {
                    chip(ui, "Active", p.ok, p.ok_soft);
                } else {
                    chip(ui, "Disabled", p.ink3, p.subtle);
                }
            });
        }
    });
    ui.add_space(16.0);
    panel(ui, "Zones", &count(zones.len()), |_| {}, |ui| {
        if zones.is_empty() {
            pad(ui, |ui| muted(ui, "The router has no firewall zones."));
        }
        for z in zones {
            let name = text(z, "name");
            let reach: Vec<&str> = list(&v, "forwardings").iter().filter(|f| f[0] == name).filter_map(|f| f[1].as_str()).collect();
            let detail = match reach.is_empty() {
                true => tr("Forwards to no other zone"),
                false => trf("Forwards to {}", &[&reach.join(", ")]),
            };
            named(ui, name, &detail, |ui| tag(ui, &or_dash(text(z, "forward"))));
        }
    });
    ui.add_space(16.0);
    panel(ui, "Port forwarding & UPnP", "", |ui| {
        if button(ui, "Go to port forwarding", false).clicked() {
            st.tab[Module::Settings.idx()] = 5;
        }
    }, |_| {});
}

fn vpn(ui: &mut Ui, st: &mut State) {
    let name = "Tailscale subnet router";
    let Some(v) = need(ui, st, "/api/overview", Icon::Globe, name) else { return };
    let t = &v["tailscale"];
    if t["available"] != true {
        return missing(ui, st, Icon::Globe, name, t["reason"].as_str().unwrap_or("Tailscale is not installed or not running."));
    }
    let p = pal(ui);
    kit::section_head(ui, name, "", |ui| {
        if t["online"] == true {
            chip(ui, "Online", p.ok, p.ok_soft);
        } else {
            chip(ui, "Offline", p.ink3, p.subtle);
        }
    });
    let all = |k: &str| or_dash(&list(t, k).iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "));
    let number = |k: &str| t[k].as_u64().map_or_else(|| "—".into(), |n| n.to_string());
    card(ui, |ui| {
        facts(ui, &[
            ("Advertised subnets", raw_val(ui, all("routes"))),
            ("Tailscale version", raw_val(ui, or_dash(text(t, "version")))),
            ("Direct nodes", raw_val(ui, number("direct"))),
            ("Relay nodes", raw_val(ui, number("relay"))),
            ("Tailnet address", raw_val(ui, all("addresses"))),
            ("Devices online", raw_val(ui, number("peers"))),
        ]);
    });
}

fn wan(ui: &mut Ui, st: &mut State) {
    let Some(v) = need(ui, st, "/api/network", Icon::Globe, "Broadband") else { return };
    let p = pal(ui);
    let wan = list(&v, "interfaces").iter().find(|i| text(i, "name") == "wan");
    match wan {
        None => missing(ui, st, Icon::Globe, "No internet line of its own", "The router has no interface called wan."),
        Some(wan) => {
            kit::section_head(ui, "Broadband", "", |ui| {
                if button(ui, "Reconnect the line", false).clicked() {
                    st.net.ask = Some(Ask {
                        title: tr("Reconnect the internet?"),
                        text: tr("The internet is gone for a moment, for everyone at home."),
                        path: "/api/action",
                        body: json!({"name": "wan"}),
                        token: None,
                        danger: true,
                    });
                }
            });
            let all = |k: &str| or_dash(&list(wan, k).iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "));
            let up = wan["up"] == true;
            card(ui, |ui| {
                facts(ui, &[
                    ("Status", rt(if up { "Up" } else { "Down" }, 13.0, if up { p.ok } else { p.bad })),
                    ("Protocol", raw_val(ui, or_dash(text(wan, "proto")))),
                    ("IPv4 address", raw_val(ui, all("ipv4"))),
                    ("Uptime", raw_val(ui, wan["uptime_s"].as_u64().map_or_else(|| "—".into(), |s| hms(s.min(u64::from(u32::MAX)) as u32)))),
                    ("IPv6 addresses", raw_val(ui, all("ipv6"))),
                    ("Gateway", raw_val(ui, or_dash(text(wan, "gateway")))),
                    ("DNS servers", raw_val(ui, all("dns"))),
                ]);
            });
        }
    }
    ui.add_space(16.0);
    panel(ui, "Line events", "", |_| {}, |ui| {
        let Some(v) = read(ui, st, "/api/gateway/wan-events") else { return };
        if list(&v, "events").is_empty() {
            pad(ui, |ui| {
                empty_state(ui, Icon::Clock, "No changes noted since the agent watches.", None);
            });
        }
        for e in list(&v, "events").iter().take(30) {
            let (what, color) = match text(e, "kind") {
                "up" => ("Internet is back", p.ok),
                "down" => ("Internet is down", p.bad),
                "redial" => ("Internet connection was made anew", p.ink),
                "ipv4" => ("Public address changed", p.ink),
                _ => ("IPv6 prefix changed", p.ink),
            };
            entry(ui, 44.0, |ui| {
                ui.horizontal(|ui| {
                    ui.label(rt(what, 13.0, color).strong());
                    ui.label(mono(text(e, "detail"), 12.0, p.ink3));
                });
            }, |ui| muted(ui, &age(e["t"].as_u64())));
        }
    });
}

fn lan(ui: &mut Ui, st: &mut State) {
    let Some(v) = need(ui, st, "/api/gateway/ledger", Icon::Topology, "DHCP ledger") else { return };
    let p = pal(ui);
    let (kind, find) = (st.net.kind.checked_sub(1).map(|i| KIND_IDS[i.min(3)]), st.net.find.to_lowercase());
    let rows: Vec<&Value> = list(&v, "entries")
        .iter()
        .filter(|e| kind.is_none_or(|k| text(e, "kind") == k))
        .filter(|e| ["ip", "mac", "name"].iter().any(|k| text(e, k).to_lowercase().contains(&find)))
        .collect();
    let net = &mut st.net;
    let (mut picked, mut typed, mut all_shown) = (net.kind, std::mem::take(&mut net.find), net.all);
    panel(ui, "DHCP ledger", &count(rows.len()), |ui| {
        search_field(ui, &mut typed, "Search", 180.0);
        select(ui, "ledger-kind", &mut picked, &KINDS, 170.0);
    }, |ui| {
        if ["config", "leases", "neighbors"].iter().any(|k| v["sources"][k] == false) {
            pad(ui, |ui| muted(ui, "Part of the addresses could not be read."));
        }
        if !list(&v, "pools").is_empty() {
            pad(ui, |ui| {
                for pool in list(&v, "pools") {
                    let range = match (pool["start"].as_str(), pool["end"].as_str()) {
                        (Some(a), Some(b)) => format!("{a} – {b}"),
                        _ => "—".into(),
                    };
                    ui.label(raw(trf("{} pool {} / lease time {}", &[&text(pool, "interface").to_uppercase(), &range, &or_dash(text(pool, "lease"))]), 12.0, p.ink3));
                }
            });
        }
        if rows.is_empty() {
            pad(ui, |ui| {
                empty_state(ui, Icon::Laptop, "No matching address", None);
            });
        }
        for e in rows.iter().take(if all_shown { usize::MAX } else { PREVIEW }) {
            let kind = KIND_IDS.iter().position(|k| *k == text(e, "kind")).map_or("Seen only", |i| KINDS[i + 1]);
            let until = match e["expires"].as_u64() {
                None => String::new(),
                Some(0) => tr("does not expire"),
                Some(t) => {
                    let left = t.saturating_sub(unix_seconds());
                    trf("expires in {}", &[&hms(left.min(u64::from(u32::MAX)) as u32)])
                }
            };
            entry(ui, 54.0, |ui| {
                ui.horizontal(|ui| {
                    dot(ui, if e["online"] == true { p.ok } else { p.offline });
                    line(ui, raw(or_dash(text(e, "name")), 13.0, p.ink).strong());
                });
                line(ui, mono(format!("{}   {}", text(e, "ip"), or_dash(text(e, "mac"))), 11.5, p.ink3));
            }, |ui| {
                if !until.is_empty() {
                    ui.label(raw(until.as_str(), 11.0, p.ink3));
                }
                ui.label(rt(kind, 12.0, if text(e, "kind") == "conflict" { p.bad } else { p.ink2 }));
            });
        }
        pad(ui, |ui| {
            if rows.len() > PREVIEW && link(ui, if all_shown { "Show fewer" } else { "Show all" }).clicked() {
                all_shown = !all_shown;
            }
            muted(ui, "A fixed address for a device is set on its page under Network clients.");
        });
    });
    (net.kind, net.find, net.all) = (picked, typed, all_shown);
}

fn dns(ui: &mut Ui, st: &mut State) {
    let Some(v) = need(ui, st, "/api/gateway/dns", Icon::Menu, "DNS upstream") else { return };
    let p = pal(ui);
    kit::section_head(ui, "DNS upstream", "", |_| {});
    let upstreams: Vec<&str> = list(&v, "upstreams").iter().filter_map(Value::as_str).collect();
    let names = list(&v, "rewrites");
    card(ui, |ui| {
        facts(ui, &[
            ("Upstream servers", raw_val(ui, or_dash(&upstreams.join(", ")))),
            ("Cache hit rate", raw_val(ui, v["cacheHit"].as_u64().map_or_else(|| "—".into(), |h| format!("{h} %")))),
            ("Query log", val(ui, if v["logging"] == true { "On" } else { "Off" })),
        ]);
    });
    ui.add_space(16.0);
    panel(ui, "Local names", &count(names.len()), |_| {}, |ui| {
        if names.is_empty() {
            pad(ui, |ui| muted(ui, "No local names yet."));
        }
        for r in names {
            let (domain, ip) = (text(r, "domain"), text(r, "ip"));
            entry(ui, 44.0, |ui| {
                ui.horizontal(|ui| {
                    ui.label(mono(domain, 13.0, p.ink));
                    ui.label(mono(format!("→ {ip}"), 12.0, p.ink3));
                });
            }, |ui| {
                if button_as(ui, "Delete", Variant::Danger).clicked() {
                    st.net.ask = Some(name_ask("delete", domain, ip, tr("Delete the local name?")));
                }
            });
        }
        pad(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                text_input(ui, &mut st.net.domain, "nas.example", 200.0, false);
                text_input(ui, &mut st.net.address, "192.168.1.10", 150.0, false);
                if button(ui, "Add", true).clicked() && !st.net.domain.trim().is_empty() {
                    st.net.ask = Some(name_ask("add", st.net.domain.trim(), st.net.address.trim(), tr("Add the local name?")));
                }
            });
            muted(ui, "Devices that ask the router get this address. *.name covers all names below it.");
        });
    });
    ui.add_space(16.0);
    panel(ui, "Recent queries", "", |_| {}, |ui| {
        if v["logging"] != true {
            return pad(ui, |ui| {
                empty_state(ui, Icon::Search, "The router does not log DNS queries, so there is nothing to show.", None);
            });
        }
        for q in list(&v, "queries").iter().take(40) {
            entry(ui, 32.0, |ui| {
                ui.horizontal(|ui| {
                    ui.label(mono(text(q, "time"), 11.5, p.ink3));
                    ui.add_space(8.0);
                    ui.label(mono(text(q, "type"), 11.0, p.blue));
                    ui.add_space(8.0);
                    line(ui, mono(text(q, "domain"), 12.0, p.ink));
                });
            }, |ui| {
                ui.label(raw(text(q, "client"), 12.0, p.ink3));
            });
        }
    });
}

fn adblock(ui: &mut Ui, st: &mut State) {
    let Some(v) = need(ui, st, "/api/adblock", Icon::Shield, "Ad blocker") else { return };
    let p = pal(ui);
    let on = v["enabled"] == true;
    let lists: Vec<(&str, &str)> = list(&v, "lists").iter().map(|l| (text(l, "id"), text(l, "name"))).collect();
    kit::section_head(ui, "Ad blocker", "", |_| {});
    card(ui, |ui| {
        let count = v["count"].as_u64().map_or_else(|| "—".into(), |n| n.to_string());
        let age = v["updated"].as_u64().map_or_else(|| "—".into(), |t| age(Some(t)));
        facts(ui, &[
            ("Blocking", val(ui, if on { "On" } else { "Off" })),
            ("Blocked names", raw_val(ui, count)),
            ("List updated", raw_val(ui, age)),
        ]);
    });
    ui.add_space(16.0);
    panel(ui, "Settings", "", |_| {}, |ui| {
        let said = v["bypassed"] == true || v["running"] == true || v["error"].is_string();
        if said {
            pad(ui, |ui| {
            if v["bypassed"] == true {
                ui.label(raw(tr("Nikki answers DNS itself, so devices do not ask dnsmasq and nothing is blocked."), 12.5, p.bad));
            }
            if let Some(e) = v["error"].as_str() {
                ui.label(raw(tr(e), 12.5, p.bad));
            }
            if v["running"] == true {
                muted(ui, "Downloading the list…");
            }
            });
        }
        let mut wanted = on;
        let mut flipped = false;
        entry(ui, 48.0, |ui| line(ui, rt("Block ads and trackers", 13.0, p.ink)), |ui| {
            flipped = toggle(ui, &mut wanted, "Block ads and trackers").changed();
        });
        pad(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let now = lists.iter().position(|l| l.0 == text(&v, "list")).unwrap_or(0);
                if !on {
                    let names: Vec<&str> = lists.iter().map(|l| l.1).collect();
                    let mut picked = st.net.blocklist.unwrap_or(now).min(names.len().saturating_sub(1));
                    if select(ui, "blocklist", &mut picked, &names, 180.0) {
                        st.net.blocklist = Some(picked);
                    }
                } else {
                    ui.label(raw(lists.get(now).map_or("", |l| l.1), 13.0, p.ink));
                }
                if flipped {
                    let id = lists.get(st.net.blocklist.unwrap_or(now)).map_or("", |l| l.0);
                    let (action, id, title) = if on { ("off", "", "Turn off the ad blocker?") } else { ("on", id, "Turn on the ad blocker?") };
                    st.net.ask = Some(adblock_ask(action, id, "", tr(title), tr("It changes what names every device in the home can look up.")));
                }
                if on && button(ui, "Update now", false).clicked() {
                    st.net.ask = Some(adblock_ask("update", "", "", tr("Download the list again?"), tr("The loaded list stays until the new one has arrived.")));
                }
            });
            muted(ui, "Devices that use their own DNS are not covered, and ads served from the same address as the content stay.");
        });
    });
    ui.add_space(16.0);
    adblock_devices(ui, st, &v);
    ui.add_space(16.0);
    let allowed: Vec<&str> = list(&v, "allow").iter().filter_map(Value::as_str).collect();
    panel(ui, "Always allowed", &count(allowed.len()), |_| {}, |ui| {
        for domain in &allowed {
            entry(ui, 44.0, |ui| {
                ui.label(mono(*domain, 13.0, p.ink));
            }, |ui| {
                if button_as(ui, "Delete", Variant::Danger).clicked() {
                    st.net.ask = Some(adblock_ask("unallow", "", domain, tr("Stop allowing this name?"), domain.to_string()));
                }
            });
        }
        pad(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                text_input(ui, &mut st.net.allow, "shop.example", 200.0, false);
                if button(ui, "Add", true).clicked() && !st.net.allow.trim().is_empty() {
                    let domain = st.net.allow.trim().to_string();
                    st.net.ask = Some(adblock_ask("allow", "", &domain, tr("Always allow this name?"), domain.clone()));
                }
            });
            muted(ui, "For a site that breaks: the name and all names below it are not blocked.");
        });
    });
}

/// Who the ad blocker answered for, and how often.
fn adblock_devices(ui: &mut Ui, st: &mut State, v: &Value) {
    let p = pal(ui);
    let counting = v["counting"] == true;
    let devices = list(v, "devices");
    let total = v["blocked"].as_u64().unwrap_or(0);
    let note = if counting { trf("{} blocked requests", &[&total.to_string()]) } else { String::new() };
    panel(ui, "Blocked per device", "", |ui| {
        ui.label(raw(note, 12.0, p.ink3));
    }, |ui| {
        let mut wanted = counting;
        entry(ui, 48.0, |ui| line(ui, rt("Count blocked requests", 13.0, p.ink)), |ui| {
            if toggle(ui, &mut wanted, "Count blocked requests").changed() {
                let (action, title, text) = if counting {
                    ("count-off", "Stop counting?", "The router stops logging the names that devices look up, unless it did so before.")
                } else {
                    ("count-on", "Count blocked requests?", "The router will log which names every device looks up. The log stays in its memory and is gone after a restart.")
                };
                st.net.ask = Some(adblock_ask(action, "", "", tr(title), tr(text)));
            }
        });
        if !counting {
            return pad(ui, |ui| muted(ui, "Off: the router does not say which device asked for a blocked name."));
        }
        if devices.is_empty() {
            pad(ui, |ui| muted(ui, "Nothing was blocked since counting began."));
        }
        let most = devices.first().and_then(|d| d["blocked"].as_u64()).unwrap_or(1).max(1);
        for d in devices {
            let (name, address) = (text(d, "name"), text(d, "address"));
            let blocked = d["blocked"].as_u64().unwrap_or(0);
            entry(ui, 44.0, |ui| {
                ui.horizontal(|ui| {
                    let shown = if name.is_empty() { address } else { name };
                    line(ui, raw(shown, 13.0, p.ink));
                    if !name.is_empty() {
                        ui.label(mono(address, 11.5, p.ink3));
                    }
                });
            }, |ui| {
                // one width for every number, so that the bars stand in one column
                ui.allocate_ui_with_layout(vec2(64.0, 20.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.set_min_width(64.0);
                    ui.label(raw(blocked.to_string(), 13.0, p.ink).strong());
                });
                let (bar, _) = ui.allocate_exact_size(vec2(120.0, 4.0), Sense::hover());
                ui.painter().rect_filled(bar, 2.0, p.track);
                let part = egui::Rect::from_min_size(bar.min, vec2(bar.width() * blocked as f32 / most as f32, bar.height()));
                ui.painter().rect_filled(part, 2.0, p.blue);
            });
        }
        if v["since"].is_u64() {
            pad(ui, |ui| muted(ui, &trf("Counting began {}.", &[&age(v["since"].as_u64())])));
        }
    });
}

fn adblock_ask(action: &str, id: &str, domain: &str, title: String, text: String) -> Ask {
    Ask {
        title,
        text,
        path: "/api/adblock",
        body: json!({"action": action, "list": id, "domain": domain}),
        token: Some(("adblock", [action, id, domain].join("|"))),
        danger: action == "off",
    }
}

fn name_ask(action: &str, domain: &str, ip: &str, title: String) -> Ask {
    Ask {
        title,
        text: format!("{domain} → {ip}"),
        path: "/api/gateway/dns",
        body: json!({"action": action, "domain": domain, "ip": ip}),
        token: Some(("dns.rewrite", format!("{action}|{domain}|{ip}"))),
        danger: action == "delete",
    }
}

/// The request for a port forward; the token names every part of it.
fn forward_ask(body: Value, title: String, danger: bool) -> Ask {
    let s = |k: &str| body[k].as_str().unwrap_or("").to_string();
    let target = ["action", "id", "name", "proto", "srcDport", "destIp", "destPort"].map(s).join("|");
    let text = trf("Rule {}: port {}. The change is taken back unless you keep it.", &[&s("name"), &s("srcDport")]);
    Ask { title, text, path: "/api/gateway/forwards", body, token: Some(("port-forward", target)), danger }
}

fn forwards(ui: &mut Ui, st: &mut State) {
    let Some(v) = need(ui, st, "/api/gateway/forwards", Icon::Globe, "Port forwarding rules") else { return };
    let p = pal(ui);
    let rules = list(&v, "rules");
    let n = &mut st.net;
    let adding = n.adding;
    let mut flip = false;
    panel(ui, "Port forwarding rules", &count(rules.len()), |ui| {
        flip = button(ui, if adding { "Close" } else { "Add" }, false).clicked();
    }, |ui| {
        if adding {
            pad(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    text_input(ui, &mut n.name, "Name", 140.0, false);
                    select(ui, "pf-proto", &mut n.proto, &PROTOS.map(|p| p.1), 110.0);
                    text_input(ui, &mut n.outside, "Outside port", 110.0, false);
                    text_input(ui, &mut n.target, "Device address", 150.0, false);
                    text_input(ui, &mut n.inside, "Inside port", 110.0, false);
                });
                if button(ui, "Add rule", true).clicked() {
                    let body = json!({"action": "add", "name": n.name.trim(), "proto": PROTOS[n.proto.min(2)].0, "srcDport": n.outside.trim(), "destIp": n.target.trim(), "destPort": n.inside.trim()});
                    n.ask = Some(forward_ask(body, tr("Open this port to the internet?"), true));
                }
            });
        }
        if rules.is_empty() {
            pad(ui, |ui| {
                empty_state(ui, Icon::Globe, "No port is forwarded.", None);
            });
        }
        for r in rules {
            let proto = PROTOS.iter().find(|p| p.0 == text(r, "proto")).map_or(text(r, "proto"), |p| p.1);
            let old = |action: &str| json!({"action": action, "id": r["id"], "name": text(r, "name"), "srcDport": r["srcDport"]});
            entry(ui, 54.0, |ui| {
                ui.horizontal(|ui| {
                    ui.label(raw(or_dash(text(r, "name")), 13.0, p.ink).strong());
                    tag(ui, proto);
                });
                line(ui, mono(format!("WAN :{} → {}:{}", text(r, "srcDport"), or_dash(text(r, "destIp")), text(r, "destPort")), 11.5, p.ink3));
            }, |ui| {
                if button_as(ui, "Delete", Variant::Danger).clicked() {
                    n.ask = Some(forward_ask(old("delete"), tr("Delete the port forward?"), true));
                }
                let mut on = r["enabled"] == true;
                let tip = if on { "Turn off" } else { "Turn on" };
                if toggle(ui, &mut on, tip).changed() {
                    n.ask = Some(forward_ask(old("toggle"), tr("Change the port forward?"), false));
                }
            });
        }
    });
    n.adding ^= flip;
    ui.add_space(16.0);
    let upnp = &v["upnp"];
    let leases = list(upnp, "leases");
    panel(ui, "UPnP mappings", &count(leases.len()), |_| {}, |ui| {
        if upnp["known"] != true {
            pad(ui, |ui| muted(ui, "The mappings could not be read."));
        } else if leases.is_empty() {
            pad(ui, |ui| muted(ui, "No device has opened a port."));
        }
        for l in leases {
            let (proto, port) = (text(l, "proto"), l["extPort"].as_u64().unwrap_or(0));
            let detail = format!("{proto} {port} → {}:{}", text(l, "intAddr"), l["intPort"].as_u64().unwrap_or(0));
            named(ui, &or_dash(text(l, "desc")), &detail, |ui| {
                if button_as(ui, "Revoke", Variant::Danger).clicked() {
                    st.net.ask = Some(Ask {
                        title: tr("Revoke this mapping?"),
                        text: tr("The UPnP service restarts. This cannot be taken back, but the device may ask for the port again."),
                        path: "/api/gateway/upnp",
                        body: json!({"proto": proto, "port": port}),
                        token: Some(("upnp-revoke", format!("{proto}|{port}"))),
                        danger: true,
                    });
                }
            });
        }
    });
}

fn exposure(ui: &mut Ui, st: &mut State) {
    let answer = ask(st, "/api/gateway/exposure");
    let note = answer.as_ref().map_or_else(|_| String::new(), |v| count(list(v, "entries").len()));
    panel(ui, "Reachable from the internet", &note, |_| {}, |ui| {
        let v = match answer {
            Ok(v) => v,
            Err(why) => return pad(ui, |ui| muted(ui, &why)),
        };
        if ["static", "upnp", "kernel"].iter().any(|k| v["sources"][k] != true) {
            pad(ui, |ui| muted(ui, "Part of the firewall could not be read, so this list may be short."));
        }
        if list(&v, "entries").is_empty() {
            pad(ui, |ui| {
                empty_state(ui, Icon::Shield, "No rule lets anything in.", None);
            });
        }
        for e in list(&v, "entries") {
            let kind = match text(e, "kind") {
                "dnat" => "Forwarded",
                "forward" => "Let through",
                _ => "Open on the router",
            };
            let target = match text(e, "target") {
                "" => String::new(),
                t => format!(" → {t}:{}", text(e, "internalPort")),
            };
            let port = format!("{} {}", text(e, "protocol").to_uppercase(), or_dash(text(e, "externalPort")));
            let detail = format!("{}{target}   {}", or_dash(text(e, "name")), text(e, "source"));
            named(ui, &port, &detail, |ui| {
                ui.label(rt(kind, 12.0, pal(ui).ink2));
                if text(e, "consistency") == "mismatch" {
                    chip(ui, "Not in the running firewall", pal(ui).warn, pal(ui).warn_soft);
                }
            });
        }
    });
}

fn notify(ui: &mut Ui, st: &mut State, now: f64) {
    let answer = ask(st, "/api/gateway/notify");
    let enabled = answer.as_ref().ok().map(|v| v["enabled"] == true);
    let mut switched = None;
    panel(ui, "Messages from the router", "", |ui| {
        if let Some(mut on) = enabled {
            if toggle(ui, &mut on, "Send messages").changed() {
                switched = Some(on);
            }
            ui.label(rt("Send messages", 12.0, pal(ui).ink3));
        }
    }, |ui| {
        pad(ui, |ui| muted(ui, "Sent by the router itself, also when this window is closed."));
        let v = match answer {
            Ok(v) => v,
            Err(why) => return pad(ui, |ui| muted(ui, &why)),
        };
        if v["sender"] != true {
            pad(ui, |ui| muted(ui, "Sending needs the program curl on the router."));
        }
        let chosen: Vec<&str> = list(&v, "events").iter().filter_map(Value::as_str).collect();
        for (id, label) in EVENTS {
            let mut has = chosen.contains(&id);
            let mut changed = false;
            entry(ui, 44.0, |ui| line(ui, rt(label, 13.0, pal(ui).ink)), |ui| changed = toggle(ui, &mut has, label).changed());
            if changed {
                let events: Vec<&str> = EVENTS.iter().map(|e| e.0).filter(|e| if *e == id { has } else { chosen.contains(e) }).collect();
                send(st, "/api/gateway/notify", json!({"events": events}), None, now);
            }
        }
        pad(ui, |ui| {
            let set = |b: bool| if b { "Set" } else { "Not set" };
            kv(ui, "Webhook", val(ui, set(v["webhookConfigured"] == true)));
            ui.horizontal_wrapped(|ui| {
                text_input(ui, &mut st.net.webhook, "https://hooks.example.com/…", 320.0, true);
                if button(ui, "Save", false).clicked() {
                    let url = std::mem::take(&mut st.net.webhook);
                    send(st, "/api/gateway/notify", json!({"webhook": url.trim()}), None, now);
                }
            });
            kv(ui, "Telegram", val(ui, set(v["telegramConfigured"] == true)));
            ui.horizontal_wrapped(|ui| {
                text_input(ui, &mut st.net.token, "Bot token", 260.0, true);
                text_input(ui, &mut st.net.chat, "Chat id", 140.0, false);
                if button(ui, "Save", false).clicked() {
                    let (token, chat) = (std::mem::take(&mut st.net.token), std::mem::take(&mut st.net.chat));
                    send(st, "/api/gateway/notify", json!({"token": token.trim(), "chat": chat.trim()}), None, now);
                }
            });
            muted(ui, "Saving an empty field removes it. What is saved is never shown again.");
        });
        pad(ui, |ui| {
            if button(ui, "Send a test", false).clicked() {
                send(st, "/api/gateway/notify-test", json!({}), None, now);
            }
        });
    });
    if let Some(on) = switched {
        send(st, "/api/gateway/notify", json!({"enabled": on}), None, now);
    }
}

fn mbps(kbps: &Value) -> String {
    kbps.as_u64().filter(|k| *k > 0).map_or_else(|| "—".into(), |k| format!("{}", k as f64 / 1000.0))
}

fn kbps(text: &str) -> Option<u64> {
    text.trim().replace(',', ".").parse::<f64>().ok().filter(|m| (1.0..=10_000.0).contains(m)).map(|m| (m * 1000.0).round() as u64)
}

fn sqm(ui: &mut Ui, st: &mut State) {
    let Some(v) = need(ui, st, "/api/gateway/sqm", Icon::Traffic, "SQM traffic shaping") else { return };
    let p = pal(ui);
    if list(&v, "sections").is_empty() {
        missing(ui, st, Icon::Traffic, "SQM traffic shaping", "SQM has no queue set up on this router.");
        ui.add_space(16.0);
    }
    for q in list(&v, "sections") {
        let (id, up, down) = (text(q, "section"), &q["upKbps"], &q["downKbps"]);
        let n = &mut st.net;
        let editing = n.queue == id;
        let mut change = false;
        panel(ui, "SQM traffic shaping", &or_dash(text(q, "interface")), |ui| {
            change = !editing && button(ui, "Change", false).clicked();
        }, |ui| {
            let mode = match (q["enabled"] == true, down.as_u64()) {
                (false, _) => "Off",
                (true, Some(0) | None) => "Upload only",
                _ => "Upload and download",
            };
            pad(ui, |ui| {
                facts(ui, &[("Shaping", val(ui, mode)), ("Upload (Mbit/s)", raw_val(ui, mbps(up))), ("Download (Mbit/s)", raw_val(ui, mbps(down)))]);
            });
            if editing {
                pad(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        text_input(ui, &mut n.up, "Upload (Mbit/s)", 130.0, false);
                        text_input(ui, &mut n.down, "Download (Mbit/s)", 130.0, false);
                        for (mode, label) in [("both", "Shape both"), ("upload", "Upload only"), ("off", "Turn off")] {
                            if button(ui, label, mode == "both").clicked() {
                                let (u, d) = (kbps(&n.up), kbps(&n.down));
                                let ready = mode == "off" || u.is_some() && (mode == "upload" || d.is_some());
                                if !ready {
                                    n.error = Some("Enter a speed from 1 to 10000 Mbit/s.".into());
                                    continue;
                                }
                                n.ask = Some(Ask {
                                    title: tr("Change traffic shaping?"),
                                    text: tr("The change is taken back unless you keep it."),
                                    path: "/api/gateway/sqm",
                                    body: json!({"section": id, "mode": mode, "upKbps": u, "downKbps": d}),
                                    token: None,
                                    danger: false,
                                });
                            }
                        }
                    });
                });
            }
        });
        if change {
            n.queue = id.to_string();
            n.up = up.as_u64().filter(|k| *k > 0).map_or_else(String::new, |_| mbps(up));
            n.down = down.as_u64().filter(|k| *k > 0).map_or_else(String::new, |_| mbps(down));
        }
        ui.add_space(16.0);
    }
    panel(ui, "Queues as measured", "", |_| {}, |ui| {
        if list(&v, "queues").is_empty() {
            return pad(ui, |ui| muted(ui, "No measured queue."));
        }
        for q in list(&v, "queues") {
            let n = |k: &str| q[k].as_u64().map_or_else(|| "—".into(), |v| v.to_string());
            pad(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(mono(format!("{} {}", text(q, "dev"), text(q, "kind")), 12.5, p.ink).strong());
                    ui.label(raw(format!("{} Mbit/s", mbps(&q["bandwidthKbps"])), 12.0, p.ink3));
                });
                kit::stat_tiles(ui, &[("Dropped", n("drops"), String::new()), ("ECN marked", n("ecnMarks"), String::new()), ("Waiting bytes", n("backlogBytes"), String::new())]);
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::Sim;

    #[test]
    fn every_section_draws_with_and_without_data() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, false);
        for sample in [true, false] {
            for agent in [false, true] {
                let mut st = State { sample, ..State::default() };
                if agent {
                    // nobody listens there: the sections say so
                    st.agent.connect("http://127.0.0.1:9", "x");
                }
                let mut sim = Sim::new();
                for (tab, _) in SECTIONS {
                    for width in [1280.0, 700.0] {
                        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.0))), ..Default::default() };
                        let _ = crate::draw_frame(&ctx, input, |ui| {
                            egui::CentralPanel::default().show(ui, |ui| {
                                st.tab[Module::Settings.idx()] = tab;
                                crate::pages::settings::show(ui, &mut sim, &mut st);
                            });
                        });
                    }
                }
            }
        }
    }

    #[test]
    fn speeds_are_typed_in_mbit() {
        assert_eq!((kbps("20"), kbps("2,5"), kbps("0"), kbps("x")), (Some(20_000), Some(2_500), None, None));
        for (tab, _) in SECTIONS {
            assert!(tab < crate::route::PAGES[Module::Settings.idx()].1.len());
        }
    }
}
