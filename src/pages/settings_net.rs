//! The network sections of the settings: WAN, LAN & DHCP, DNS, port forwarding, exposure and
//! `settings_net_sample.rs`, so there is one way of drawing.

#[path = "settings_net_sample.rs"]
mod sample;

use crate::agent::Reply;
use crate::i18n::{tr, trf};
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::{checkbox, confirm, search_field, select, text_input};
use crate::{Module, State};
use egui::{Ui, UiBuilder};
use serde_json::{json, Value};
use std::time::Duration;

/// (place in the addresses of the settings page, name in the side list). Further sections of the
/// settings join here.
pub const SECTIONS: [(usize, &str); 10] = [(0, "General"), (2, "Broadband WAN"), (3, "LAN & DHCP"), (4, "Custom DNS"), (5, "Port forwarding"), (6, "Exposure & notifications"), (8, "SQM traffic shaping"), (super::ops::CRON, "Scheduled tasks"), (super::ops::AI, "AI & API"), (super::ops::SYSTEM, "System & firmware")];
const POSTS: [&str; 7] = ["/api/gateway/forwards", "/api/gateway/upnp", "/api/gateway/sqm", "/api/gateway/dns", "/api/gateway/notify", "/api/gateway/notify-test", "/api/action"];
const EVERY: Duration = Duration::from_secs(10);
const KINDS: [&str; 5] = ["All categories", "Static reservation", "Dynamic lease", "Seen only", "Conflict"];
const KIND_IDS: [&str; 4] = ["static", "dynamic", "observed", "conflict"];
const PROTOS: [(&str, &str); 3] = [("tcp", "TCP"), ("udp", "UDP"), ("tcp udp", "TCP+UDP")];
const EVENTS: [(&str, &str); 3] = [("wan", "Internet drops or comes back"), ("address", "Public address changed"), ("device", "New device joins the network")];
const PREVIEW: usize = 12;

/// What the sections remember between two frames.
#[derive(Default)]
pub struct View {
    kind: usize,
    find: String,
    all: bool,
    // new port forward
    name: String,
    proto: usize,
    outside: String,
    target: String,
    inside: String,
    // new local name
    domain: String,
    address: String,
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

/// The side list beside the section; a narrow window gets it above.
pub fn frame(ui: &mut Ui, st: &mut State, add: impl FnOnce(&mut Ui, &mut State)) {
    let p = pal(ui);
    let full = ui.available_rect_before_wrap();
    let tab = st.tab[Module::Settings.idx()];
    // a section without a page of its own shows the general one
    let on = if SECTIONS.iter().any(|s| s.0 == tab) { tab } else { 0 };
    let list = |ui: &mut Ui, st: &mut State| {
        for (i, name) in SECTIONS {
            if ui.selectable_label(on == i, rt(name, 13.0, if on == i { p.blue } else { p.ink2 })).clicked() {
                st.tab[Module::Settings.idx()] = i;
            }
        }
    };
    if full.width() < 760.0 {
        ui.horizontal_wrapped(|ui| list(ui, st));
        return add(ui, st);
    }
    let (side, rest) = full.split_left_right_at_x(full.left() + 220.0);
    ui.scope_builder(UiBuilder::new().max_rect(side.shrink2(egui::vec2(16.0, 24.0))), |ui| ui.vertical(|ui| list(ui, st)));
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
        let p = pal(ui);
        if let Some(name) = SECTIONS.iter().find(|s| s.0 == tab) {
            ui.label(rt(name.1, 18.0, p.ink).strong());
            ui.add_space(12.0);
        }
        if let Some(e) = &st.net.error {
            ui.label(raw(tr(e), 12.5, p.bad));
            ui.add_space(8.0);
        }
        match tab {
            2 => wan(ui, st),
            3 => lan(ui, st),
            4 => dns(ui, st),
            5 => forwards(ui, st),
            6 => {
                exposure(ui, st);
                ui.add_space(12.0);
                notify(ui, st, now);
            }
            _ => sqm(ui, st),
        }
    });
    dialog(ui.ctx(), st, now);
    true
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

/// The answer for `path`, or `None` after saying why there is none.
fn read(ui: &mut Ui, st: &mut State, path: &str) -> Option<Value> {
    if st.sample {
        return Some(sample::answer(path));
    }
    match st.agent.get(path, EVERY) {
        Reply::Ready(v) if v["available"] == false => {
            let why = v["reason"].as_str().unwrap_or("Not available on this router.").to_string();
            muted(ui, &why);
        }
        Reply::Ready(v) => return Some(v.clone()),
        Reply::Loading => muted(ui, "Loading…"),
        Reply::Failed(e) => muted(ui, e),
        Reply::Off => muted(ui, "These settings need the router agent. Enter its address under Router connection in General."),
    }
    None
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

/// One line of outside text with something to do at its end.
fn row(ui: &mut Ui, main: &str, detail: &str, end: impl FnOnce(&mut Ui)) {
    let p = pal(ui);
    ui.horizontal_wrapped(|ui| {
        ui.label(raw(main, 13.0, p.ink).strong());
        ui.label(raw(detail, 12.5, p.ink3));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), end);
    });
}

pub(super) fn unix_seconds() -> u64 {
    crate::clock::SystemTime::now().duration_since(crate::clock::SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn age(t: Option<u64>) -> String {
    let now = unix_seconds();
    t.filter(|t| *t <= now).map_or_else(|| "—".into(), |t| ago(now - t))
}

fn wan(ui: &mut Ui, st: &mut State) {
    card(ui, |ui| {
        title(ui, "Internet line");
        ui.add_space(6.0);
        let Some(v) = read(ui, st, "/api/network") else { return };
        let part = &v["interfaces"];
        let Some(wan) = list(part, "interfaces").iter().find(|i| text(i, "name") == "wan") else {
            return muted(ui, "The router has no interface called wan.");
        };
        let all = |k: &str| or_dash(&list(wan, k).iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "));
        kv(ui, "Protocol", raw_val(ui, or_dash(text(wan, "proto"))));
        kv(ui, "Status", val(ui, if wan["up"] == true { "Up" } else { "Down" }));
        kv(ui, "Uptime", raw_val(ui, wan["uptime_s"].as_u64().map_or_else(|| "—".into(), |s| hms(s.min(u64::from(u32::MAX)) as u32))));
        kv(ui, "IPv4 address", raw_val(ui, all("ipv4")));
        kv(ui, "IPv6 addresses", raw_val(ui, all("ipv6")));
        kv(ui, "Gateway", raw_val(ui, or_dash(text(wan, "gateway"))));
        kv(ui, "DNS servers", raw_val(ui, all("dns")));
        ui.add_space(8.0);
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
    ui.add_space(12.0);
    card(ui, |ui| {
        title(ui, "Line events");
        ui.add_space(6.0);
        let Some(v) = read(ui, st, "/api/gateway/wan-events") else { return };
        if list(&v, "events").is_empty() {
            muted(ui, "No changes noted since the agent watches.");
        }
        for e in list(&v, "events").iter().take(30) {
            let what = match text(e, "kind") {
                "up" => "Internet is back",
                "down" => "Internet is down",
                "redial" => "Internet connection was made anew",
                "ipv4" => "Public address changed",
                _ => "IPv6 prefix changed",
            };
            row(ui, &tr(what), text(e, "detail"), |ui| muted(ui, &age(e["t"].as_u64())));
        }
    });
}

fn lan(ui: &mut Ui, st: &mut State) {
    card(ui, |ui| {
        title(ui, "DHCP ledger");
        ui.add_space(6.0);
        let Some(v) = read(ui, st, "/api/gateway/ledger") else { return };
        if ["config", "leases", "neighbors"].iter().any(|k| v["sources"][k] == false) {
            muted(ui, "Part of the addresses could not be read.");
        }
        let p = pal(ui);
        for pool in list(&v, "pools") {
            let range = match (pool["start"].as_str(), pool["end"].as_str()) {
                (Some(a), Some(b)) => format!("{a} – {b}"),
                _ => "—".into(),
            };
            ui.label(raw(trf("{} pool {} / lease time {}", &[&text(pool, "interface").to_uppercase(), &range, &or_dash(text(pool, "lease"))]), 12.5, p.ink3));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            select(ui, "ledger-kind", &mut st.net.kind, &KINDS, 180.0);
            search_field(ui, &mut st.net.find, "Search", 200.0);
        });
        ui.add_space(6.0);
        let (kind, find) = (st.net.kind.checked_sub(1).map(|i| KIND_IDS[i.min(3)]), st.net.find.to_lowercase());
        let rows: Vec<&Value> = list(&v, "entries")
            .iter()
            .filter(|e| kind.is_none_or(|k| text(e, "kind") == k))
            .filter(|e| ["ip", "mac", "name"].iter().any(|k| text(e, k).to_lowercase().contains(&find)))
            .collect();
        if rows.is_empty() {
            muted(ui, "No matching address");
        }
        for e in rows.iter().take(if st.net.all { usize::MAX } else { PREVIEW }) {
            let kind = KIND_IDS.iter().position(|k| *k == text(e, "kind")).map_or("Seen only", |i| KINDS[i + 1]);
            let until = match e["expires"].as_u64() {
                None => "—".into(),
                Some(0) => tr("does not expire"),
                Some(t) => {
                    let left = t.saturating_sub(unix_seconds());
                    trf("expires in {}", &[&hms(left.min(u64::from(u32::MAX)) as u32)])
                }
            };
            let detail = format!("{}   {}   {until}", text(e, "ip"), or_dash(text(e, "mac")));
            row(ui, &or_dash(text(e, "name")), &detail, |ui| {
                ui.label(rt(kind, 12.0, if text(e, "kind") == "conflict" { pal(ui).bad } else { pal(ui).ink2 }));
                if e["online"] == true {
                    dot(ui, pal(ui).ok);
                }
            });
        }
        if rows.len() > PREVIEW && link(ui, if st.net.all { "Show fewer" } else { "Show all" }).clicked() {
            st.net.all = !st.net.all;
        }
        ui.add_space(6.0);
        muted(ui, "A fixed address for a device is set on its page under Network clients.");
    });
}

fn dns(ui: &mut Ui, st: &mut State) {
    let Some(v) = read(ui, st, "/api/gateway/dns") else { return };
    card(ui, |ui| {
        title(ui, "Resolver");
        ui.add_space(6.0);
        let upstreams: Vec<&str> = list(&v, "upstreams").iter().filter_map(Value::as_str).collect();
        kv(ui, "Upstream servers", raw_val(ui, or_dash(&upstreams.join(", "))));
        kv(ui, "Cache hit rate", raw_val(ui, v["cacheHit"].as_u64().map_or_else(|| "—".into(), |h| format!("{h} %"))));
    });
    ui.add_space(12.0);
    card(ui, |ui| {
        title(ui, "Local names");
        ui.add_space(6.0);
        if list(&v, "rewrites").is_empty() {
            muted(ui, "No local names yet.");
        }
        for r in list(&v, "rewrites") {
            let (domain, ip) = (text(r, "domain"), text(r, "ip"));
            row(ui, domain, ip, |ui| {
                if link(ui, "Delete").clicked() {
                    st.net.ask = Some(name_ask("delete", domain, ip, tr("Delete the local name?")));
                }
            });
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            text_input(ui, &mut st.net.domain, "nas.example", 200.0, false);
            text_input(ui, &mut st.net.address, "192.168.1.10", 150.0, false);
            if button(ui, "Add", true).clicked() && !st.net.domain.trim().is_empty() {
                st.net.ask = Some(name_ask("add", st.net.domain.trim(), st.net.address.trim(), tr("Add the local name?")));
            }
        });
        muted(ui, "Devices that ask the router get this address. *.name covers all names below it.");
    });
    ui.add_space(12.0);
    card(ui, |ui| {
        title(ui, "Recent queries");
        ui.add_space(6.0);
        if v["logging"] != true {
            return muted(ui, "The router does not log DNS queries, so there is nothing to show.");
        }
        for q in list(&v, "queries").iter().take(40) {
            row(ui, text(q, "domain"), &format!("{}   {}", text(q, "type"), text(q, "client")), |ui| {
                ui.label(raw(text(q, "time"), 12.0, pal(ui).ink3));
            });
        }
    });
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
    let Some(v) = read(ui, st, "/api/gateway/forwards") else { return };
    card(ui, |ui| {
        title(ui, "Port forwarding rules");
        ui.add_space(6.0);
        if list(&v, "rules").is_empty() {
            muted(ui, "No port is forwarded.");
        }
        for r in list(&v, "rules") {
            let proto = PROTOS.iter().find(|p| p.0 == text(r, "proto")).map_or(text(r, "proto"), |p| p.1);
            let detail = format!("{proto}  {} → {}:{}", text(r, "srcDport"), or_dash(text(r, "destIp")), text(r, "destPort"));
            let old = |action: &str| json!({"action": action, "id": r["id"], "name": text(r, "name"), "srcDport": r["srcDport"]});
            row(ui, &or_dash(text(r, "name")), &detail, |ui| {
                if link(ui, "Delete").clicked() {
                    st.net.ask = Some(forward_ask(old("delete"), tr("Delete the port forward?"), true));
                }
                if link(ui, if r["enabled"] == true { "Turn off" } else { "Turn on" }).clicked() {
                    st.net.ask = Some(forward_ask(old("toggle"), tr("Change the port forward?"), false));
                }
                dot(ui, if r["enabled"] == true { pal(ui).ok } else { pal(ui).offline });
            });
        }
        ui.add_space(10.0);
        let n = &mut st.net;
        ui.horizontal_wrapped(|ui| {
            text_input(ui, &mut n.name, "Name", 140.0, false);
            select(ui, "pf-proto", &mut n.proto, &PROTOS.map(|p| p.1), 110.0);
            text_input(ui, &mut n.outside, "Outside port", 110.0, false);
            text_input(ui, &mut n.target, "Device address", 150.0, false);
            text_input(ui, &mut n.inside, "Inside port", 110.0, false);
        });
        ui.add_space(6.0);
        if button(ui, "Add rule", true).clicked() {
            let body = json!({"action": "add", "name": n.name.trim(), "proto": PROTOS[n.proto.min(2)].0, "srcDport": n.outside.trim(), "destIp": n.target.trim(), "destPort": n.inside.trim()});
            n.ask = Some(forward_ask(body, tr("Open this port to the internet?"), true));
        }
    });
    ui.add_space(12.0);
    card(ui, |ui| {
        title(ui, "UPnP mappings");
        ui.add_space(6.0);
        let upnp = &v["upnp"];
        if upnp["known"] != true {
            muted(ui, "The mappings could not be read.");
        } else if list(upnp, "leases").is_empty() {
            muted(ui, "No device has opened a port.");
        }
        for l in list(upnp, "leases") {
            let (proto, port) = (text(l, "proto"), l["extPort"].as_u64().unwrap_or(0));
            let detail = format!("{proto} {port} → {}:{}", text(l, "intAddr"), l["intPort"].as_u64().unwrap_or(0));
            row(ui, &or_dash(text(l, "desc")), &detail, |ui| {
                if link(ui, "Revoke").clicked() {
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
    card(ui, |ui| {
        title(ui, "Reachable from the internet");
        ui.add_space(6.0);
        let Some(v) = read(ui, st, "/api/gateway/exposure") else { return };
        if ["static", "upnp", "kernel"].iter().any(|k| v["sources"][k] != true) {
            muted(ui, "Part of the firewall could not be read, so this list may be short.");
        }
        if list(&v, "entries").is_empty() {
            muted(ui, "No rule lets anything in.");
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
            let detail = format!("{} {}{target}   {}", text(e, "protocol"), or_dash(text(e, "externalPort")), text(e, "source"));
            row(ui, &or_dash(text(e, "name")), &detail, |ui| {
                if text(e, "consistency") == "mismatch" {
                    badge(ui, "Not in the running firewall", pal(ui).warn, pal(ui).warn_soft);
                }
                ui.label(rt(kind, 12.0, pal(ui).ink2));
            });
        }
    });
}

fn notify(ui: &mut Ui, st: &mut State, now: f64) {
    card(ui, |ui| {
        title(ui, "Messages from the router");
        ui.add_space(6.0);
        muted(ui, "Sent by the router itself, also when this window is closed.");
        let Some(v) = read(ui, st, "/api/gateway/notify") else { return };
        if v["sender"] != true {
            muted(ui, "Sending needs the program curl on the router.");
        }
        let mut on = v["enabled"] == true;
        if checkbox(ui, &mut on, "Send messages").changed() {
            send(st, "/api/gateway/notify", json!({"enabled": on}), None, now);
        }
        let chosen: Vec<&str> = list(&v, "events").iter().filter_map(Value::as_str).collect();
        for (id, label) in EVENTS {
            let mut has = chosen.contains(&id);
            if checkbox(ui, &mut has, label).changed() {
                let events: Vec<&str> = EVENTS.iter().map(|e| e.0).filter(|e| if *e == id { has } else { chosen.contains(e) }).collect();
                send(st, "/api/gateway/notify", json!({"events": events}), None, now);
            }
        }
        ui.add_space(8.0);
        let set = |b: bool| if b { "Set" } else { "Not set" };
        kv(ui, "Webhook", val(ui, set(v["webhookConfigured"] == true)));
        ui.horizontal(|ui| {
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
        ui.add_space(6.0);
        if button(ui, "Send a test", false).clicked() {
            send(st, "/api/gateway/notify-test", json!({}), None, now);
        }
    });
}

fn mbps(kbps: &Value) -> String {
    kbps.as_u64().filter(|k| *k > 0).map_or_else(|| "—".into(), |k| format!("{}", k as f64 / 1000.0))
}

fn kbps(text: &str) -> Option<u64> {
    text.trim().replace(',', ".").parse::<f64>().ok().filter(|m| (1.0..=10_000.0).contains(m)).map(|m| (m * 1000.0).round() as u64)
}

fn sqm(ui: &mut Ui, st: &mut State) {
    let Some(v) = read(ui, st, "/api/gateway/sqm") else { return };
    if list(&v, "sections").is_empty() {
        muted(ui, "SQM has no queue set up on this router.");
    }
    for q in list(&v, "sections") {
        card(ui, |ui| {
            let p = pal(ui);
            let (id, up, down) = (text(q, "section"), &q["upKbps"], &q["downKbps"]);
            ui.label(raw(or_dash(text(q, "interface")), 14.0, p.ink).strong());
            let mode = match (q["enabled"] == true, down.as_u64()) {
                (false, _) => "Off",
                (true, Some(0) | None) => "Upload only",
                _ => "Upload and download",
            };
            kv(ui, "Shaping", val(ui, mode));
            kv(ui, "Upload (Mbit/s)", raw_val(ui, mbps(up)));
            kv(ui, "Download (Mbit/s)", raw_val(ui, mbps(down)));
            ui.add_space(8.0);
            let n = &mut st.net;
            ui.horizontal_wrapped(|ui| {
                if n.queue == id {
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
                } else if button(ui, "Change", false).clicked() {
                    n.queue = id.to_string();
                    n.up = up.as_u64().filter(|k| *k > 0).map_or_else(String::new, |_| mbps(up));
                    n.down = down.as_u64().filter(|k| *k > 0).map_or_else(String::new, |_| mbps(down));
                }
            });
        });
        ui.add_space(12.0);
    }
    card(ui, |ui| {
        title(ui, "Queues as measured");
        ui.add_space(6.0);
        if list(&v, "queues").is_empty() {
            return muted(ui, "No measured queue.");
        }
        for q in list(&v, "queues") {
            let n = |k: &str| q[k].as_u64().map_or_else(|| "—".into(), |v| v.to_string());
            let detail = trf("limit {} Mbit/s, dropped {}, ECN marked {}, waiting {} B", &[&mbps(&q["bandwidthKbps"]), &n("drops"), &n("ecnMarks"), &n("backlogBytes")]);
            row(ui, &format!("{} {}", text(q, "dev"), text(q, "kind")), &detail, |_| {});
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
