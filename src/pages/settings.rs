use super::body;
use crate::sim::*;
use crate::theme::{self, pal};
use crate::widgets::*;
use crate::widgets_controls::checkbox;
use crate::State;
use egui::{Align, Layout, Ui};

#[derive(Debug, PartialEq)]
enum Link {
    Off,
    Connecting,
    /// Why, already translated.
    Failed(String),
    /// To what, already translated.
    Connected(String),
}

/// How the connection chosen in the selector is doing. `kind` as in `router_card`.
fn link_state(st: &State, auto: bool, kind: Option<crate::connect::Kind>) -> Link {
    if auto {
        return match st.auto_status.as_str() {
            "" => Link::Off,
            crate::LOOKING => Link::Connecting,
            e => Link::Failed(e.into()),
        };
    }
    let Some((_, live)) = st.rt.as_ref().filter(|(k, _)| *k == kind) else { return Link::Off };
    match (&live.error, &live.status) {
        (Some(e), _) => Link::Failed(crate::i18n::trf("Router problem: {}", &[&crate::i18n::tr(e)])),
        (None, None) => Link::Connecting,
        (None, Some(_)) if kind.is_none() => Link::Connected(st.ow_status.clone()),
        (None, Some(s)) => Link::Connected(match &s.model {
            Some(m) => crate::i18n::trf("Connected to {}", &[m]),
            None => crate::i18n::tr("Connected"),
        }),
    }
}

fn focus(ui: &mut Ui, st: &mut State, card: usize) {
    if st.settings_focus == Some(card) {
        ui.scroll_to_cursor(Some(Align::TOP));
        st.settings_focus = None;
    }
}

/// One panel for every kind of router; the selector picks which fields it shows.
fn router_card(ui: &mut Ui, st: &mut State) {
    use crate::connect::Kind;
    let p = pal(ui);
    title(ui, "Router connection");
    ui.add_space(8.0);
    seg(ui, &mut st.rt_kind, &["Auto", "OpenWrt", "UPnP", "TP-Link", "Huawei LTE", "Huawei fibre", "SNMP"], false);
    // 0 finds out by itself, 1 is OpenWrt (`None` below), the rest only read
    let auto = st.rt_kind == 0;
    let kind = st.rt_kind.checked_sub(2).map(|i| Kind::ALL[i.min(Kind::ALL.len() - 1)]);
    ui.add_space(4.0);
    muted(ui, match kind {
        _ if auto => "Finds out what kind of router it is, then connects. The password is sent only to the kind that was found.",
        None => "Connects through the router's standard ubus web interface (uhttpd-mod-ubus + rpcd).",
        Some(Kind::Upnp) => "For many home routers with UPnP switched on. No password needed.",
        Some(Kind::TpLink) => "For TP-Link Archer routers. Reading may sign you out of the router's web page.",
        Some(Kind::Huawei) => "For Huawei LTE and 5G routers (HiLink).",
        Some(Kind::HuaweiOnt) => "For Huawei fibre units (HG8245 and similar). Close the router's web page first: it allows one signed-in user.",
        Some(Kind::Snmp) => "For routers with SNMP v2c switched on. The community is sent unencrypted.",
    });
    if kind.is_some_and(|k| k != Kind::HuaweiOnt) {
        muted(ui, "Experimental: not yet tried on real hardware. It only reads and changes nothing on the router.");
    }
    ui.add_space(8.0);
    let hinted = |ui: &mut Ui, label: &str, value: &mut String, secret: bool, hint: &str| {
        ui.label(rt(label, 13.0, p.ink2));
        ui.add(egui::TextEdit::singleline(value).password(secret).hint_text(rt(hint, 13.0, p.ink3)).desired_width(280.0));
        ui.end_row();
    };
    let field = |ui: &mut Ui, label: &str, value: &mut String, secret: bool| hinted(ui, label, value, secret, "");
    egui::Grid::new("router-fields").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| match kind {
        _ if auto => {
            field(ui, "Address", &mut st.rt_host, false);
            hinted(ui, "User", &mut st.rt_user, false, "Automatic");
            field(ui, "Password", &mut st.rt_pass, true);
        }
        None => {
            field(ui, "Address", &mut st.ow_url, false);
            field(ui, "User", &mut st.ow_user, false);
            field(ui, "Password", &mut st.ow_pass, true);
            hinted(ui, "WAN device", &mut st.ow_dev, false, "Automatic");
        }
        Some(kind) => {
            field(ui, "Address", &mut st.rt_host, false);
            if matches!(kind, Kind::TpLink | Kind::Huawei | Kind::HuaweiOnt) {
                hinted(ui, "User", &mut st.rt_user, false, "admin");
            }
            if kind != Kind::Upnp {
                field(ui, if kind == Kind::Snmp { "Community" } else { "Password" }, &mut st.rt_pass, true);
            }
        }
    });
    // the agent has its own password; a browser is already signed in to it
    if !st.web && kind.is_none() && !auto {
        ui.add_space(4.0);
        egui::Grid::new("agent-fields").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
            hinted(ui, "Router agent", &mut st.agent_url, false, "http://192.168.1.1:4180");
            field(ui, "Agent password", &mut st.agent_pass, true);
        });
    }
    ui.add_space(4.0);
    if st.keychain && !auto && kind != Some(Kind::Upnp) {
        checkbox(ui, &mut st.remember, "Remember password");
    }
    muted(ui, if st.keychain && st.remember {
        "The password is kept in the macOS Keychain, and the router is connected again at start."
    } else {
        "Passwords are not saved; type them again after a restart."
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if button(ui, "Connect", true).clicked() {
            if auto {
                st.auto_connect = Some(true);
            } else if kind.is_some() {
                st.rt_connect = Some(true);
            } else {
                st.ow_connect = Some(true);
            }
        }
        // ends whichever connection is open
        if button(ui, "Disconnect", false).clicked() {
            st.rt_connect = Some(false);
            st.ow_connect = Some(false);
            st.auto_connect = Some(false);
            st.reconnect = false;
        }
        let (color, text) = match link_state(st, auto, kind) {
            Link::Off => (p.offline, crate::i18n::tr("Not connected.")),
            Link::Connecting => (p.warn, crate::i18n::tr(if auto { crate::LOOKING } else { "Connecting…" })),
            Link::Failed(e) => (p.bad, e),
            Link::Connected(to) => (p.ok, to),
        };
        dot(ui, color);
        ui.add(egui::Label::new(egui::RichText::new(text).size(12.5).color(p.ink2)).wrap());
    });
}

pub fn show(ui: &mut Ui, _sim: &mut Sim, st: &mut State) {
    super::settings_net::frame(ui, st, |ui, st| {
        let tab = st.tab[crate::Module::Settings.idx()];
        if !super::settings_net::show(ui, st, tab) {
            general(ui, st);
        }
    });
}

fn general(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    let now = ui.ctx().input(|i| i.time);
    body(ui, |ui| {
        ui.label(rt("Gateway settings", 18.0, p.ink).strong());
        ui.add_space(12.0);
        focus(ui, st, 0);
        card(ui, |ui| {
            title(ui, "Appearance");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(rt("Theme", 13.0, p.ink2));
                let mut s = st.theme_pref;
                if seg(ui, &mut s, &["System", "Light", "Dark"], false) {
                    st.theme_pref = s;
                    theme::apply_choice(ui.ctx(), s);
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(rt("Language", 13.0, p.ink2));
                let names: Vec<&str> = crate::i18n::LANGS.iter().map(|l| l.name).collect();
                let mut l = st.lang;
                if seg(ui, &mut l, &names, false) {
                    st.lang = l;
                    crate::i18n::set(l);
                }
            });
        });
        ui.add_space(12.0);
        focus(ui, st, 1);
        card(ui, |ui| {
            title(ui, "General");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(rt("Gateway name", 13.0, p.ink2));
                // left empty, the router's own name is shown
                let own = st.own_name().to_string();
                ui.add(egui::TextEdit::singleline(&mut st.gw_name).hint_text(egui::RichText::new(own).color(p.ink3)).desired_width(220.0));
            });
            ui.add_space(4.0);
            checkbox(ui, &mut st.live, "Live refresh");
            if !st.web {
                checkbox(ui, &mut st.sample, "Show sample data");
                muted(ui, "A made-up home for looking around. When off, only your router's data is shown.");
            }
        });
        // a browser belongs to the router it came from: there is nothing to connect
        if !st.web {
            ui.add_space(12.0);
            focus(ui, st, 2);
            focus(ui, st, 6);
            card(ui, |ui| {
                if st.sample {
                    muted(ui, "Sample data is on, so your router is not used. Switch it off to see real data.");
                }
                ui.add_enabled_ui(!st.sample, |ui| router_card(ui, st));
            });
        }
        ui.add_space(12.0);
        focus(ui, st, 3);
        card(ui, |ui| {
            title(ui, "Notifications");
            ui.add_space(6.0);
            for (i, n) in ["New device joins the network", "Internet drops or comes back", "Container stops unexpectedly"].iter().enumerate() {
                checkbox(ui, &mut st.notify[i], n);
            }
        });
        // the tokens are only made-up ones
        if st.sample {
            ui.add_space(12.0);
            focus(ui, st, 4);
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    title(ui, "AI access tokens");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, "Create token", true).clicked() {
                            let n = st.tokens.len() + 1;
                            st.tokens.push((format!("New token {n}"), "read-only · 7 days".into()));
                            st.notify_toast(now, crate::i18n::tr("Token created (sample only — no real key is generated)"));
                        }
                    });
                });
                ui.add_space(6.0);
                muted(ui, "Short-lived tokens let assistants read the dashboard. Shown here as sample data.");
                ui.add_space(6.0);
                let mut remove = None;
                for (i, (n, d)) in st.tokens.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(rt(n, 13.0, p.ink).strong());
                        ui.label(rt(d, 12.5, p.ink3));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| { if link(ui, "Revoke").clicked() { remove = Some(i); } });
                    });
                }
                if let Some(i) = remove { st.tokens.remove(i); }
            });
        }
        ui.add_space(12.0);
        focus(ui, st, 5);
        card(ui, |ui| {
            title(ui, "About");
            ui.add_space(4.0);
            kv(ui, "Version", val(ui, env!("CARGO_PKG_VERSION")));
            let data = if st.sample { "Sample network (simulated)" } else if st.rt.is_some() { "Your router" } else { "No router connected" };
            kv(ui, "Data", val(ui, data));
            // the plain page works without this drawn console, also with a screen reader
            if st.web && link(ui, "Open the light page").clicked() {
                ui.ctx().open_url(egui::OpenUrl::same_tab("/light"));
            }
        });
    });
    st.settings_focus = None; // also when that card is not on the page
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::{worker::Live, Kind, Status};

    #[test]
    fn the_connection_has_three_states_and_tells_why_it_failed() {
        let now = std::time::Instant::now();
        for kind in [None, Some(Kind::Upnp)] {
            let mut st = State::default();
            assert_eq!(link_state(&st, false, kind), Link::Off);
            st.rt = Some((kind, Live::default()));
            assert_eq!(link_state(&st, false, kind), Link::Connecting);
            assert_eq!(link_state(&st, false, Some(Kind::Snmp)), Link::Off, "another kind is connected");
            let mut update = |r| st.rt.as_mut().unwrap().1.update(r, now);
            update(Ok(Status { model: Some("Box".into()), ..Default::default() }));
            assert!(matches!(link_state(&st, false, kind), Link::Connected(_)));
            st.rt.as_mut().unwrap().1.update(Err("no answer".into()), now);
            assert!(matches!(link_state(&st, false, kind), Link::Failed(e) if e.contains("no answer")));
        }
        let auto = |text: &str| link_state(&State { auto_status: text.into(), ..State::default() }, true, None);
        assert_eq!((auto(""), auto(crate::LOOKING), auto("x")), (Link::Off, Link::Connecting, Link::Failed("x".into())));
    }
}
