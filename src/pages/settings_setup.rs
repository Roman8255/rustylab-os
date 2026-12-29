//! Easy setup: router, access point or bridge, the home address, DHCP and Wi-Fi in one form
//! (`server::api::setup`). Only what was changed is sent, all of it in one request that has to be
//! kept, or the router goes back. No password field in a browser.

use super::{ask, look, pad, panel, text, list};
use crate::clock::Instant;
use crate::i18n::{tr, trf};
use crate::theme::{self, pal};
use crate::widgets::*;
use crate::widgets_controls::{confirm, modal, select, text_input, toggle};
use crate::State;
use egui::{vec2, Sense, Ui};
use serde_json::{json, Map, Value};
use std::time::Duration;

const PATH: &str = "/api/setup";
/// As long as the agent waits for "Keep", and a little more.
const GIVE_UP: Duration = Duration::from_secs(200);
/// The old address and the new one are asked in turn, this long each.
const TURN: u64 = 6;
const MODES: [(&str, &str, &str); 3] = [
    ("router", "Router", "The internet cable goes into this device. It gives out addresses and protects the home network."),
    ("ap", "Access point", "Wi-Fi and more sockets behind another router, which stays in charge."),
    ("bridge", "Bridge", "Cables only, behind another router. The Wi-Fi is switched off."),
];
const PROTOS: [&str; 4] = ["Leave as it is", "Automatic (DHCP)", "PPPoE (name and password)", "Fixed address"];
const PROTO_IDS: [&str; 4] = ["keep", "dhcp", "pppoe", "static"];

/// What the form holds; all of it text, as typed.
#[derive(Default, Clone, PartialEq, Debug)]
pub struct Form {
    mode: usize,
    proto: usize,
    user: String,
    password: String,
    wan_ip: String,
    wan_mask: String,
    wan_gateway: String,
    wan_dns: String,
    ip: String,
    mask: String,
    gateway: String,
    dns: String,
    dhcp: bool,
    start: String,
    limit: String,
    lease: String,
    wifi: bool,
    ssid: String,
    key: String,
    country: String,
}

/// A change that was sent and not yet settled.
pub struct Moving {
    began: Instant,
    /// Where the agent was and where it is going; empty when its address stays.
    old: String,
    new: String,
    ssid: String,
    answered: bool,
    /// The router has said that the change waits to be kept.
    seen: bool,
}

#[derive(Default)]
pub struct View {
    /// The form, and what it was filled from.
    form: Option<(Form, Form)>,
    asking: bool,
    moving: Option<Moving>,
}

fn mode_of(v: &Value) -> usize {
    MODES.iter().position(|m| m.0 == text(v, "mode")).unwrap_or(0)
}

fn wifi_of<'a>(v: &'a Value, key: &str) -> &'a str {
    list(&v["wifi"], "radios").iter().map(|r| text(r, key)).find(|s| !s.is_empty()).unwrap_or("")
}

/// Every radio has a password already.
fn has_key(v: &Value) -> bool {
    let radios = list(&v["wifi"], "radios");
    !radios.is_empty() && radios.iter().all(|r| r["hasKey"] == true)
}

/// The form as the router is now.
fn fill(v: &Value) -> Form {
    let s = |part: &str, key: &str| text(&v[part], key).to_string();
    let or = |a: String, b: &str| if a.is_empty() { b.into() } else { a };
    Form {
        mode: mode_of(v),
        proto: 0,
        user: s("wan", "user"),
        password: String::new(),
        wan_ip: s("wan", "ipaddr"),
        wan_mask: or(s("wan", "netmask"), "255.255.255.0"),
        wan_gateway: s("wan", "gateway"),
        wan_dns: s("wan", "dns"),
        ip: s("lan", "ip"),
        mask: s("lan", "netmask"),
        gateway: s("lan", "gateway"),
        dns: s("lan", "dns"),
        dhcp: mode_of(v) != 0 || v["dhcp"]["on"] != false,
        start: or(s("dhcp", "start"), "100"),
        limit: or(s("dhcp", "limit"), "150"),
        lease: or(s("dhcp", "leasetime"), "12h"),
        wifi: list(&v["wifi"], "radios").iter().any(|r| r["on"] == true),
        ssid: wifi_of(v, "ssid").into(),
        key: String::new(),
        country: wifi_of(v, "country").into(),
    }
}

/// Another mode was picked: the addresses that go with it.
fn pick(form: &mut Form, was: &Form, v: &Value, mode: usize) {
    form.mode = mode;
    (form.ip, form.mask, form.gateway, form.dns) = (was.ip.clone(), was.mask.clone(), was.gateway.clone(), was.dns.clone());
    form.dhcp = was.dhcp;
    form.wifi = was.wifi;
    if mode == was.mode {
        return;
    }
    if mode == 0 {
        // a home of its own again, apart from the network it was part of
        let ip = if was.ip.starts_with("192.168.1.") { "192.168.2.1" } else { "192.168.1.1" };
        (form.ip, form.mask, form.gateway, form.dns) = (ip.into(), "255.255.255.0".into(), String::new(), String::new());
        form.dhcp = true;
    } else if was.mode == 0 && v["upstream"].is_object() {
        // the address it has from the other router is known to work there
        let s = |k: &str| text(&v["upstream"], k).to_string();
        (form.ip, form.mask, form.gateway, form.dns) = (s("ip"), s("netmask"), s("gateway"), s("dns"));
    }
    if mode == 1 && v["wifi"]["available"] == true {
        form.wifi = true;
    }
}

/// A radio that has no network of the home yet: switching it on needs a name.
fn unnamed(v: &Value) -> bool {
    list(&v["wifi"], "radios").iter().any(|r| text(r, "ssid").is_empty())
}

/// What to send: only what differs.
fn body(form: &Form, was: &Form, v: &Value) -> Value {
    let mode = MODES[form.mode.min(2)].0;
    let mut out = json!({"mode": mode});
    let changed = |a: &str, b: &str| a.trim() != b.trim();
    let put = |map: &mut Map<String, Value>, key: &str, a: &str, b: &str| {
        if changed(a, b) {
            map.insert(key.into(), a.trim().into());
        }
    };
    let mut lan = Map::new();
    put(&mut lan, "ip", &form.ip, &was.ip);
    put(&mut lan, "netmask", &form.mask, &was.mask);
    if form.mode != 0 {
        // also when empty: that takes one away
        put(&mut lan, "gateway", &form.gateway, &was.gateway);
        put(&mut lan, "dns", &form.dns, &was.dns);
    }
    if !lan.is_empty() {
        out["lan"] = lan.into();
    }
    if form.mode == 0 {
        let proto = PROTO_IDS[form.proto.min(3)];
        if form.proto == 2 {
            out["wan"] = json!({"proto": proto, "user": form.user.trim()});
            if !form.password.is_empty() {
                out["wan"]["password"] = form.password.clone().into();
            }
        } else if form.proto == 3 {
            out["wan"] = json!({"proto": proto, "ipaddr": form.wan_ip.trim(), "netmask": form.wan_mask.trim(), "gateway": form.wan_gateway.trim(), "dns": form.wan_dns.trim()});
        } else if form.proto == 1 {
            out["wan"] = json!({"proto": proto});
        }
        let mut dhcp = Map::new();
        if form.dhcp != was.dhcp || was.mode != 0 {
            dhcp.insert("on".into(), form.dhcp.into());
        }
        if form.dhcp {
            put(&mut dhcp, "start", &form.start, &was.start);
            put(&mut dhcp, "limit", &form.limit, &was.limit);
            put(&mut dhcp, "leasetime", &form.lease, &was.lease);
        }
        if !dhcp.is_empty() {
            out["dhcp"] = dhcp.into();
        }
    }
    // an access point switches its Wi-Fi on, a router only when the switch was touched
    let on = form.wifi != was.wifi || (form.mode == 1 && was.mode != 1 && form.wifi);
    if form.mode != 2 && v["wifi"]["available"] == true {
        let mut wifi = Map::new();
        if on {
            wifi.insert("on".into(), form.wifi.into());
        }
        if form.wifi {
            // one name for all only when it was typed: two bands may have two names
            if !form.ssid.is_empty() && (form.ssid != was.ssid || (on && unnamed(v))) {
                wifi.insert("ssid".into(), form.ssid.clone().into());
            }
            if !form.key.is_empty() {
                wifi.insert("key".into(), form.key.clone().into());
            }
            if changed(&form.country, &was.country) && !form.country.trim().is_empty() {
                wifi.insert("country".into(), form.country.trim().to_uppercase().into());
            }
        }
        if !wifi.is_empty() {
            out["wifi"] = wifi.into();
        }
    }
    out
}

fn nothing(body: &Value, was: &Form) -> bool {
    body.as_object().is_some_and(|m| m.len() == 1) && body["mode"] == MODES[was.mode.min(2)].0
}

/// Why it cannot be sent yet; the agent checks the rest.
fn lacking(form: &Form, v: &Value, body: &Value, web: bool) -> Option<&'static str> {
    if form.mode != mode_of(v) {
        if let Some(why) = v["cannotSwitch"].as_str() {
            return Some(match why {
                w if w.contains("VLAN") => "The home network uses VLAN filtering. Change the mode in LuCI.",
                w if w.contains("bridge") => "The home network of this router is no bridge. Change the mode in LuCI.",
                _ => "The internet port of this router cannot be told. Change the mode in LuCI.",
            });
        }
    }
    if mode_of(v) == 0 && form.mode != 0 && form.gateway.trim().is_empty() {
        return Some("type the gateway of the other router");
    }
    if form.mode == 1 && mode_of(v) != 1 && v["wifi"]["available"] != true {
        return Some("This router has no Wi-Fi. Use Bridge instead.");
    }
    if body["wifi"]["on"] == true {
        if form.ssid.is_empty() {
            return Some("type a network name");
        }
        if form.key.is_empty() && !has_key(v) {
            return Some(if web { "Set the first Wi-Fi password in the window app." } else { "type a Wi-Fi password" });
        }
    }
    None
}

/// The same scheme and port at another address.
fn moved(url: &str, ip: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    let (scheme, rest) = url.split_once("://").unwrap_or(("http", url));
    let port = rest.rsplit_once(':').map_or("4180", |(_, p)| p);
    format!("{scheme}://{ip}:{port}")
}

fn here(st: &State) -> String {
    #[cfg(target_arch = "wasm32")]
    if st.web {
        return crate::webapp::address::origin().unwrap_or_default();
    }
    st.agent_url.clone()
}

fn summary(form: &Form, was: &Form) -> Vec<String> {
    let mut out = Vec::new();
    if form.mode != was.mode {
        out.push(match form.mode {
            0 => tr("The device becomes a router with a home network of its own."),
            1 => tr("The internet port becomes an ordinary home port; the other router gives out the addresses."),
            _ => tr("The internet port becomes an ordinary home port and the Wi-Fi is switched off."),
        });
    }
    if form.ip.trim() != was.ip.trim() {
        out.push(trf("The router will answer at {}.", &[form.ip.trim()]));
    }
    if form.mode == 0 && form.proto != 0 {
        out.push(trf("Internet connection: {}", &[&tr(PROTOS[form.proto.min(3)])]));
    }
    if form.mode == 0 && (form.dhcp != was.dhcp || (form.dhcp && (form.start != was.start || form.limit != was.limit || form.lease != was.lease))) {
        out.push(if form.dhcp { tr("Addresses for devices (DHCP) are set up anew.") } else { tr("Devices get no address from this router any more.") });
    }
    if form.mode != 2 && (form.wifi != was.wifi || form.ssid != was.ssid || !form.key.is_empty() || form.country != was.country) {
        out.push(if form.wifi { trf("Wi-Fi network: {}", &[&form.ssid]) } else { tr("The Wi-Fi is switched off.") });
    }
    out
}

/// One choice of what the device shall be.
fn mode_card(ui: &mut Ui, width: f32, name: &str, what: &str, on: bool) -> bool {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 112.0), Sense::click());
    let label = tr(name);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, &label));
    let radius = f32::from(theme::r::PANEL);
    let fill = if on { p.selected } else if resp.hovered() { p.hover } else { p.surface };
    ui.painter().rect(rect, radius, fill, egui::Stroke::new(if on { 1.5 } else { 1.0 }, if on { p.blue } else { p.hairline }), egui::StrokeKind::Inside);
    let inner = rect.shrink(14.0);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
    child.label(rt(name, 15.0, if on { p.blue } else { p.ink }).strong());
    child.add(egui::Label::new(rt(what, 12.0, p.ink2)).wrap().selectable(false));
    focus_ring(ui, rect, radius, &resp);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn field(ui: &mut Ui, label: &str, value: &mut String, hint: &str, secret: bool) {
    let p = pal(ui);
    ui.label(rt(label, 13.0, p.ink2));
    let name = tr(label);
    let resp = text_input(ui, value, hint, 260.0, secret);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, &name));
    ui.end_row();
}

fn rows(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    pad(ui, |ui| {
        egui::Grid::new(id).num_columns(2).spacing([16.0, 8.0]).min_col_width(150.0).show(ui, add);
    });
}

fn internet_panel(ui: &mut Ui, f: &mut Form, v: &Value, web: bool) {
    let p = pal(ui);
    let mut proto = f.proto;
    panel(ui, "Internet connection", "", |ui| {
        select(ui, "setup-proto", &mut proto, &PROTOS, 230.0);
    }, |ui| match f.proto {
        2 => rows(ui, "setup-pppoe", |ui| {
            field(ui, "User name", &mut f.user, "", false);
            if !web {
                field(ui, "Password", &mut f.password, if v["wan"]["hasPassword"] == true { "unchanged" } else { "" }, true);
            } else if v["wan"]["hasPassword"] != true {
                ui.label(rt("Password", 13.0, p.ink2));
                ui.label(rt("Set it in the window app.", 12.0, p.ink3));
                ui.end_row();
            }
        }),
        3 => rows(ui, "setup-static", |ui| {
            field(ui, "IP address", &mut f.wan_ip, "203.0.113.5", false);
            field(ui, "Netmask", &mut f.wan_mask, "255.255.255.0", false);
            field(ui, "Gateway", &mut f.wan_gateway, "203.0.113.1", false);
            field(ui, "DNS servers", &mut f.wan_dns, "", false);
        }),
        _ => {}
    });
    f.proto = proto;
}

fn address_panel(ui: &mut Ui, f: &mut Form) {
    let title = if f.mode == 0 { "Home network" } else { "Address in the other router's network" };
    panel(ui, title, "", |_| {}, |ui| {
        rows(ui, "setup-lan", |ui| {
            field(ui, "Router address", &mut f.ip, "192.168.1.1", false);
            field(ui, "Netmask", &mut f.mask, "255.255.255.0", false);
            if f.mode != 0 {
                field(ui, "Gateway", &mut f.gateway, "192.168.1.1", false);
                field(ui, "DNS servers", &mut f.dns, "", false);
            }
        });
        if f.mode != 0 {
            pad(ui, |ui| muted(ui, "Pick an address the other router does not give out, and reserve it there if you can."));
        }
    });
}

fn dhcp_panel(ui: &mut Ui, f: &mut Form) {
    let mut on = f.dhcp;
    panel(ui, "Addresses for devices (DHCP)", "", |ui| {
        toggle(ui, &mut on, "Addresses for devices (DHCP)");
    }, |ui| {
        if f.dhcp {
            rows(ui, "setup-dhcp", |ui| {
                field(ui, "First address number", &mut f.start, "100", false);
                field(ui, "How many addresses", &mut f.limit, "150", false);
                field(ui, "Lease time", &mut f.lease, "12h", false);
            });
        }
    });
    f.dhcp = on;
}

fn wifi_panel(ui: &mut Ui, f: &mut Form, v: &Value, web: bool) {
    if v["wifi"]["available"] != true {
        panel(ui, "Wi-Fi", "", |_| {}, |ui| pad(ui, |ui| muted(ui, "This router has no Wi-Fi.")));
        return;
    }
    let bands: Vec<&str> = list(&v["wifi"], "radios").iter().filter_map(|r| r["band"].as_str()).collect();
    let mut on = f.wifi;
    panel(ui, "Wi-Fi", &bands.join(" · "), |ui| {
        toggle(ui, &mut on, "Wi-Fi");
    }, |ui| {
        if f.wifi {
            rows(ui, "setup-wifi", |ui| {
                field(ui, "Network name (SSID)", &mut f.ssid, "", false);
                if !web {
                    field(ui, "Wi-Fi password", &mut f.key, if has_key(v) { "unchanged" } else { "at least 8 characters" }, true);
                }
                field(ui, "Country code", &mut f.country, "SK", false);
            });
            if web {
                pad(ui, |ui| muted(ui, "Passwords are set in the window app."));
            }
        }
    });
    f.wifi = on;
}

pub fn show(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    let v = match ask(st, PATH) {
        Ok(v) => v,
        Err(why) => return super::missing(ui, st, crate::icons::Icon::Gear, "Easy setup", &why),
    };
    let web = st.web;
    let view = &mut st.net.setup;
    let fresh = fill(&v);
    // another reading takes over only while nothing was typed
    match &view.form {
        Some((form, was)) if form != was || *was == fresh => {}
        _ => view.form = Some((fresh.clone(), fresh)),
    }
    let Some((mut f, was)) = view.form.clone() else { return };

    super::kit::section_head(ui, "Easy setup", "", |_| {});
    muted(ui, "Pick what this device shall be, fill in what differs, and apply. Nothing changes until then.");
    ui.add_space(8.0);
    let gap = 12.0;
    let columns = if ui.available_width() > 640.0 { 3 } else { 1 };
    let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        for (i, (_, name, what)) in MODES.iter().enumerate() {
            if mode_card(ui, width, name, what, f.mode == i) {
                picked = Some(i);
            }
        }
    });
    if let Some(mode) = picked.filter(|m| *m != f.mode) {
        pick(&mut f, &was, &v, mode);
    }
    ui.add_space(16.0);
    if f.mode == 0 && !v["wan"].is_null() {
        internet_panel(ui, &mut f, &v, web);
        ui.add_space(12.0);
    }
    address_panel(ui, &mut f);
    ui.add_space(12.0);
    if f.mode == 0 {
        dhcp_panel(ui, &mut f);
        ui.add_space(12.0);
    }
    if f.mode != 2 {
        wifi_panel(ui, &mut f, &v, web);
        ui.add_space(12.0);
    }

    let request = body(&f, &was, &v);
    let empty = nothing(&request, &was);
    let why = if empty { None } else { lacking(&f, &v, &request, web) };
    let mut apply = false;
    let mut undo = false;
    let busy = st.net.setup.moving.is_some();
    look::panel(ui, "Summary", "", |_| {}, |ui| {
        pad(ui, |ui| {
            if empty {
                muted(ui, "Nothing to change yet.");
            }
            for line in summary(&f, &was) {
                ui.label(raw(line, 13.0, p.ink));
            }
            if let Some(why) = why {
                ui.label(rt(why, 13.0, p.bad));
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!empty && why.is_none() && !busy, |ui| apply = button(ui, "Apply", true).clicked());
                if f != was {
                    undo = button(ui, "Start over", false).clicked();
                }
            });
        });
    });
    if undo {
        f = was.clone();
    }
    st.net.setup.form = Some((f.clone(), was.clone()));
    st.net.setup.asking |= apply;

    let text = if was.mode == 0 && f.mode != 0 {
        tr("Do this only behind another router: the internet port gets no firewall any more. You have 3 minutes to press Keep, otherwise the router goes back.")
    } else {
        tr("The connection may drop for a moment. You have 3 minutes to press Keep, otherwise the router goes back.")
    };
    let Some(yes) = confirm(ui.ctx(), egui::Id::unique("setup_ask"), st.net.setup.asking, &tr("Apply this setup?"), &text, "Apply", true) else { return };
    st.net.setup.asking = false;
    if !yes {
        return;
    }
    st.net.error = None;
    if st.sample {
        let now = ui.ctx().input(|i| i.time);
        st.notify_toast(now, tr("Done in the sample home"));
        st.net.setup.form = None;
        return;
    }
    let old = here(st);
    let new = if f.ip.trim() == was.ip.trim() || f.ip.trim().parse::<std::net::Ipv4Addr>().is_err() { String::new() } else { moved(&old, f.ip.trim()) };
    if st.agent.post_confirmed(PATH, request, "config.apply", "setup") {
        st.net.setup.moving = Some(Moving { began: Instant::now(), old, new, ssid: if f.wifi && f.mode != 2 { f.ssid } else { String::new() }, answered: false, seen: false });
    }
}

/// Looks after a change that was sent, on every page: the router may answer at another address
/// now, and "Keep" has to reach it there.
pub fn follow(ctx: &egui::Context, st: &mut State) {
    while let Some(result) = st.agent.take_result(PATH) {
        match result {
            Ok(_) => {
                st.net.setup.form = None;
                if let Some(m) = &mut st.net.setup.moving {
                    m.answered = true;
                }
            }
            // the connection breaks when the router moves; anything else is a refusal
            Err(e) if e == "cannot reach the agent" && st.net.setup.moving.as_ref().is_some_and(|m| !m.new.is_empty()) => {}
            Err(e) => {
                st.net.setup.moving = None;
                st.net.error = Some(e);
            }
        }
    }
    let Some(m) = &st.net.setup.moving else { return };
    let (spent, old, new, ssid, answered, seen) = (m.began.elapsed(), m.old.clone(), m.new.clone(), m.ssid.clone(), m.answered, m.seen);
    // the safety dialog takes over when the router stays where it is
    if new.is_empty() {
        if answered {
            st.net.setup.moving = None;
        }
        return;
    }
    ctx.request_repaint_after(Duration::from_millis(500));
    let web = st.web;
    if !web {
        let pending = match st.agent.get("/api/safety", Duration::from_secs(2)) {
            crate::agent::Reply::Ready(v) => Some(v["pending"] == true),
            _ => None,
        };
        if pending == Some(true) {
            if let Some(m) = &mut st.net.setup.moving {
                m.seen = true;
            }
        }
        // settled: kept, or taken back; the address that answers is the right one
        if pending == Some(false) && (seen || spent > Duration::from_secs(20)) {
            if st.agent_url == new {
                router_moved(st, &old, &new);
            }
            st.net.setup.moving = None;
            st.net.setup.form = None;
            return;
        }
        // stay with an address that answers, else try the other one
        if pending.is_none() && spent.as_secs() >= TURN {
            let turn = (spent.as_secs() / TURN) % 2;
            st.agent_url = if turn == 1 { new.clone() } else { old.clone() };
        }
        if spent > GIVE_UP {
            st.agent_url = old;
            st.net.setup.moving = None;
            st.net.error = Some("The router did not answer at the new address. It has gone back to the old settings.".into());
            return;
        }
    } else if spent > GIVE_UP {
        st.net.setup.moving = None;
        return;
    }
    // once the router was heard from, its own dialog asks
    if st.safety.heard() {
        return;
    }
    let p = theme::pal_for(ctx.global_style().visuals.dark_mode);
    let (_, close) = modal(ctx, egui::Id::unique("setup_moving"), 440.0, "The router is changing", |ui| {
        ui.label(rt("Your computer may need to reconnect: join the Wi-Fi again or plug the cable in again.", 13.0, p.ink2));
        if !ssid.is_empty() {
            ui.label(raw(trf("Wi-Fi network: {}", &[&ssid]), 13.0, p.ink).strong());
        }
        ui.add_space(6.0);
        if web {
            ui.label(rt("Then open this address and press Keep there:", 13.0, p.ink2));
            ui.hyperlink(&new);
        } else {
            ui.label(raw(trf("Looking for the router at {}…", &[&new]), 13.0, p.ink2));
        }
    });
    // without "Keep" the router goes back, so there is nothing more to look for
    if close {
        if !web {
            st.agent_url = old;
        }
        st.net.setup.moving = None;
    }
}

/// The change was kept: the other ways to the router go to the new address too.
fn router_moved(st: &mut State, old: &str, new: &str) {
    // the name or address alone, whatever scheme and port stand around it
    fn host(a: &str) -> &str {
        let a = a.trim();
        let a = a.split_once("://").map_or(a, |(_, rest)| rest);
        a.split(['/', ':']).next().unwrap_or("")
    }
    let (from, to) = (host(old).to_string(), host(new).to_string());
    if from.is_empty() || to.is_empty() {
        return;
    }
    if host(&st.rt_host) == from {
        st.rt_host = st.rt_host.replacen(&from, &to, 1);
    }
    if host(&st.ow_url) == from {
        st.ow_url = st.ow_url.replacen(&from, &to, 1);
        if matches!(st.rt, Some((None, _))) && !st.ow_pass.is_empty() {
            st.ow_connect = Some(true);
        }
    }
}

/// Where the router went, for the dialog that asks to keep the change.
pub fn hint(view: &View) -> Option<String> {
    let new = view.moving.as_ref().map(|m| &m.new).filter(|n| !n.is_empty())?;
    Some(trf("If this page stops answering, open {} and keep the change there.", &[new]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn router() -> Value {
        json!({"available": true, "mode": "router", "cannotSwitch": null,
            "wan": {"proto": "dhcp", "user": "", "hasPassword": false},
            "lan": {"ip": "192.168.1.1", "netmask": "255.255.255.0", "gateway": "", "dns": ""},
            "dhcp": {"on": true, "start": "100", "limit": "150", "leasetime": "12h"},
            "upstream": {"ip": "192.168.0.57", "netmask": "255.255.255.0", "gateway": "192.168.0.1", "dns": "192.168.0.1"},
            "wifi": {"available": true, "radios": [{"id": "radio0", "band": "2.4 GHz", "ssid": "Home", "country": "", "on": true, "hasKey": true}]}})
    }

    #[test]
    fn only_what_was_changed_is_sent() {
        let v = router();
        let was = fill(&v);
        let mut f = was.clone();
        assert!(nothing(&body(&f, &was, &v), &was));
        f.limit = "80".into();
        assert_eq!(body(&f, &was, &v), json!({"mode": "router", "dhcp": {"limit": "80"}}));
        f = was.clone();
        f.key = "a long passphrase".into();
        assert_eq!(body(&f, &was, &v), json!({"mode": "router", "wifi": {"key": "a long passphrase"}}));
    }

    #[test]
    fn an_access_point_takes_the_address_from_the_other_router() {
        let v = router();
        let was = fill(&v);
        let mut f = was.clone();
        pick(&mut f, &was, &v, 1);
        assert_eq!(body(&f, &was, &v), json!({"mode": "ap", "lan": {"ip": "192.168.0.57", "gateway": "192.168.0.1", "dns": "192.168.0.1"}, "wifi": {"on": true}}));
        // back again: as if nothing had been picked
        pick(&mut f, &was, &v, 0);
        assert!(nothing(&body(&f, &was, &v), &was));
        pick(&mut f, &was, &v, 2);
        assert!(body(&f, &was, &v)["wifi"].is_null());
        assert_eq!(moved("http://192.168.1.1:4180/", &f.ip), "http://192.168.0.57:4180");
    }

    #[test]
    fn what_is_missing_is_said_before_sending() {
        let mut v = router();
        v["wifi"]["radios"][0]["hasKey"] = false.into();
        let was = fill(&v);
        let mut f = was.clone();
        pick(&mut f, &was, &v, 1);
        assert_eq!(lacking(&f, &v, &body(&f, &was, &v), false), Some("type a Wi-Fi password"));
        assert!(lacking(&f, &v, &body(&f, &was, &v), true).unwrap().contains("window app"));
        v["cannotSwitch"] = "The home network uses VLAN filtering. Change the mode in LuCI.".into();
        f.key = "a long passphrase".into();
        assert!(lacking(&f, &v, &body(&f, &was, &v), false).unwrap().contains("VLAN"));
    }

    #[test]
    fn a_kept_change_moves_the_router_address_too() {
        let mut st = State { ow_url: "http://192.168.1.1".into(), rt_host: "192.168.1.10".into(), ..State::default() };
        router_moved(&mut st, "http://192.168.1.1:4180", "http://192.168.0.57:4180");
        assert_eq!((st.ow_url.as_str(), st.rt_host.as_str()), ("http://192.168.0.57", "192.168.1.10"));
    }

    #[test]
    fn a_refused_change_is_told_and_forgotten() {
        let mut st = State::default();
        st.agent.connect("http://127.0.0.1:1", "pw");
        st.agent_url = "http://127.0.0.1:1".into();
        st.net.setup.moving = Some(Moving { began: Instant::now(), old: st.agent_url.clone(), new: String::new(), ssid: String::new(), answered: false, seen: false });
        assert!(st.agent.post(PATH, json!({})));
        let ctx = egui::Context::default();
        theme::apply(&ctx, false);
        for _ in 0..500 {
            follow(&ctx, &mut st);
            if st.net.setup.moving.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(st.net.setup.moving.is_none() && st.net.error.is_some());
    }
}
