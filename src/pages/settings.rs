use super::body;
use crate::sim::*;
use crate::theme::{self, pal};
use crate::widgets::*;
use crate::State;
use egui::{Align, Layout, Ui};

fn focus(ui: &mut Ui, st: &mut State, card: usize) {
    if st.settings_focus == Some(card) {
        ui.scroll_to_cursor(Some(Align::TOP));
        st.settings_focus = None;
    }
}

pub fn show(ui: &mut Ui, _sim: &mut Sim, st: &mut State) {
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
                    st.dark = s == 2;
                    theme::apply(ui.ctx(), st.dark);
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
                ui.add(egui::TextEdit::singleline(&mut st.gw_name).desired_width(220.0));
            });
            ui.add_space(4.0);
            ui.checkbox(&mut st.live, crate::i18n::tr("Live refresh"));
            ui.checkbox(&mut st.sample, crate::i18n::tr("Show sample data"));
            muted(ui, "A made-up home for looking around. When off, only your router's data is shown.");
        });
        ui.add_space(12.0);
        focus(ui, st, 2);
        card(ui, |ui| {
            title(ui, "OpenWrt router");
            ui.add_space(4.0);
            muted(ui, "Connects through the router's standard ubus web interface (uhttpd-mod-ubus + rpcd).");
            ui.add_space(8.0);
            egui::Grid::new("ow").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                ui.label(rt("Address", 13.0, p.ink2));
                ui.add(egui::TextEdit::singleline(&mut st.ow_url).desired_width(280.0));
                ui.end_row();
                ui.label(rt("User", 13.0, p.ink2));
                ui.add(egui::TextEdit::singleline(&mut st.ow_user).desired_width(280.0));
                ui.end_row();
                ui.label(rt("Password", 13.0, p.ink2));
                ui.add(egui::TextEdit::singleline(&mut st.ow_pass).password(true).desired_width(280.0));
                ui.end_row();
                ui.label(rt("WAN device", 13.0, p.ink2));
                ui.add(egui::TextEdit::singleline(&mut st.ow_dev).desired_width(280.0));
                ui.end_row();
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if button(ui, "Connect", true).clicked() { st.ow_connect = Some(true); }
                if button(ui, "Disconnect", false).clicked() { st.ow_connect = Some(false); }
                dot(ui, match st.ow_ok { Some(true) => p.ok, Some(false) => p.bad, None => p.offline });
                ui.label(rt(&st.ow_status, 12.5, p.ink2));
            });
            ui.add_space(4.0);
            if st.sample {
                muted(ui, "When connected: uptime, memory, load, DHCP clients and WAN speed are real. Other numbers stay sample data.");
            }
        });
        ui.add_space(12.0);
        focus(ui, st, 6);
        card(ui, |ui| {
            use crate::connect::Kind;
            title(ui, "Other router (read only)");
            ui.add_space(4.0);
            muted(ui, "Experimental: not yet tried on real hardware. It only reads and changes nothing on the router.");
            ui.add_space(8.0);
            seg(ui, &mut st.rt_kind, &["UPnP", "TP-Link", "Huawei", "SNMP"], false);
            let kind = Kind::ALL[st.rt_kind.min(Kind::ALL.len() - 1)];
            muted(ui, match kind {
                Kind::Upnp => "For many home routers with UPnP switched on. No password needed.",
                Kind::TpLink => "For TP-Link Archer routers. Reading may sign you out of the router's web page.",
                Kind::Huawei => "For Huawei LTE and 5G routers (HiLink).",
                Kind::Snmp => "For routers with SNMP v2c switched on. The community is sent unencrypted.",
            });
            ui.add_space(6.0);
            egui::Grid::new("other-router").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                ui.label(rt("Address", 13.0, p.ink2));
                ui.add(egui::TextEdit::singleline(&mut st.rt_host).desired_width(280.0));
                ui.end_row();
                if matches!(kind, Kind::TpLink | Kind::Huawei) {
                    ui.label(rt("User", 13.0, p.ink2));
                    ui.add(egui::TextEdit::singleline(&mut st.rt_user).desired_width(280.0));
                    ui.end_row();
                }
                if kind != Kind::Upnp {
                    ui.label(rt(if kind == Kind::Snmp { "Community" } else { "Password" }, 13.0, p.ink2));
                    ui.add(egui::TextEdit::singleline(&mut st.rt_pass).password(true).desired_width(280.0));
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if button(ui, "Connect", true).clicked() { st.rt_connect = Some(true); }
                if button(ui, "Disconnect", false).clicked() { st.rt_connect = Some(false); }
                let ok = st.rt.as_ref().filter(|(k, _)| k.is_some()).map(|(_, live)| live.status.is_some() && live.error.is_none());
                dot(ui, match ok { Some(true) => p.ok, Some(false) => p.bad, None => p.offline });
            });
        });
        ui.add_space(12.0);
        focus(ui, st, 3);
        card(ui, |ui| {
            title(ui, "Notifications");
            ui.add_space(6.0);
            for (i, n) in ["New device joins the network", "WAN reconnects", "Container stops unexpectedly", "Disk above 90% full"].iter().enumerate() {
                ui.checkbox(&mut st.notify[i], crate::i18n::tr(n));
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
        });
    });
}
