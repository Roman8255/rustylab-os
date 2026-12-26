use super::body;
use crate::icons::{self, Icon};
use crate::sim::*;
use crate::theme::pal;
use crate::widgets::*;
use crate::{Module, State};
use egui::{vec2, Sense, Ui};

pub const ACTIONS: [(&str, &str, Icon, bool); 6] = [
    ("Restart gateway", "Reboot the router. The network drops for about a minute.", Icon::Refresh, true),
    ("Flush DNS cache", "Clear cached DNS answers.", Icon::Globe, false),
    ("Refresh proxy nodes", "Re-fetch the node pool.", Icon::Cloud, false),
    ("Create snapshot", "Save the current settings.", Icon::Disk, false),
    ("Renew DHCP leases", "Ask clients to renew addresses.", Icon::Wifi, true),
    ("Reconnect WAN", "Drop and redial the uplink.", Icon::Bolt, true),
];

pub fn run_action(sim: &mut Sim, st: &mut State, idx: usize, now: f64) {
    use crate::openwrt::Cmd;
    let exec = |label: &str, command: &str, params: &[&str]| Cmd::Exec { label: label.into(), command: command.into(), params: params.iter().map(|s| s.to_string()).collect() };
    let cmd = match idx {
        0 => Some(Cmd::Reboot),
        1 => Some(exec("Flush DNS cache", "/etc/init.d/dnsmasq", &["restart"])),
        3 => Some(exec("Create snapshot", "/sbin/sysupgrade", &["-b", "/tmp/rustylab-snapshot.tar.gz"])),
        4 => Some(exec("Renew DHCP leases", "/etc/init.d/odhcpd", &["restart"])),
        5 => Some(Cmd::ReconnectWan),
        _ => None,
    };
    let name = ACTIONS[idx].0;
    match (cmd, sim.real.is_some()) {
        (Some(c), true) => { st.cmds.push(c); st.notify_toast(now, crate::i18n::trf("{}: sent to the router…", &[&crate::i18n::tr(name)])); }
        (None, true) => st.notify_toast(now, crate::i18n::trf("{}: not available yet (sample only)", &[&crate::i18n::tr(name)])),
        (_, false) => st.notify_toast(now, crate::i18n::trf("{}: sample only — connect a router in Settings", &[&crate::i18n::tr(name)])),
    }
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    let now = ui.ctx().input(|i| i.time);
    let _ = sim;
    body(ui, |ui| {
        ui.label(rt("Console", 18.0, p.ink).strong());
        muted(ui, "Quick actions and shortcuts. Disruptive actions ask for confirmation first.");
        ui.add_space(14.0);
        ui.horizontal_wrapped(|ui| {
            for (i, (n, d, ic, confirm)) in ACTIONS.iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(vec2(300.0, 84.0), Sense::click());
                ui.painter().rect_filled(r, 14.0, if resp.hovered() { p.hover } else { p.surface });
                ui.painter().rect_stroke(r, 14.0, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                icons::draw(ui.painter(), *ic, egui::Rect::from_min_size(r.min + vec2(16.0, 18.0), vec2(22.0, 22.0)), p.blue);
                ui.painter().text(r.min + vec2(50.0, 26.0), egui::Align2::LEFT_CENTER, n, egui::FontId::proportional(14.0), p.ink);
                ui.painter().text(r.min + vec2(50.0, 52.0), egui::Align2::LEFT_CENTER, d.chars().take(40).collect::<String>(), egui::FontId::proportional(11.5), p.ink3);
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    if *confirm { st.confirm = Some((format!("{n}: {d}"), i)); } else { run_action(sim, st, i, now); }
                }
            }
        });
        ui.add_space(18.0);
        title(ui, "Go to");
        ui.horizontal_wrapped(|ui| {
            for m in [Module::Topology, Module::Clients, Module::Proxy, Module::Docker, Module::Drive] {
                if !super::router::available(sim, st, m) { continue; }
                if button(ui, m.name(), false).clicked() { st.go(m, 0); }
            }
        });
    });
}
