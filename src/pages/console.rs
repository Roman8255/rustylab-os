use super::body;
use super::router::{link_state, Link};
use crate::icons::{self, Icon};
use crate::sim::*;
use crate::theme::pal;
use crate::widgets::*;
use crate::{Module, State};
use egui::{pos2, vec2, FontId, Id, Rect, Sense, Stroke, StrokeKind, Ui};

pub const SNAPSHOT: &str = "Create snapshot";
pub const SNAPSHOT_FILE: &str = "/tmp/rustylab-snapshot.tar.gz";

/// (name, what it does, icon, ask first). The place in this list is the action's number.
pub const ACTIONS: [(&str, &str, Icon, bool); 6] = [
    ("Restart gateway", "Reboot the router. The network drops for about a minute.", Icon::Refresh, true),
    ("Flush DNS cache", "Clear cached DNS answers.", Icon::Globe, false),
    ("Refresh proxy nodes", "Re-fetch the node pool.", Icon::Cloud, false),
    // the path is SNAPSHOT_FILE
    (SNAPSHOT, "Saves the settings to /tmp/rustylab-snapshot.tar.gz on the router. Lost when it restarts.", Icon::Disk, false),
    ("Restart DHCP service", "Restarts odhcpd, which gives out addresses. Devices renew theirs on their own.", Icon::Wifi, true),
    ("Reconnect WAN", "Drop and redial the uplink.", Icon::Bolt, true),
];

/// Actions that can be offered now. Only the sample home has a proxy to refresh.
pub fn offered(sim: &Sim, st: &State) -> Vec<usize> {
    if !super::router::available(sim, st, Module::Console) {
        return Vec::new();
    }
    (0..ACTIONS.len()).filter(|i| st.sample || *i != 2).collect()
}

/// Why an action cannot be sent right now.
fn blocked(sim: &Sim, st: &State) -> Option<&'static str> {
    if st.sample || sim.real.is_some() {
        return None;
    }
    Some(match st.rt.as_ref().map(|(_, live)| link_state(live)) {
        Some(Link::Connecting) => "{}: not sent, still connecting to the router",
        _ => "{}: not sent, the router is not connected",
    })
}

/// Runs an action, or asks first when it disturbs the network.
pub fn start(sim: &mut Sim, st: &mut State, idx: usize, now: f64) {
    if ACTIONS[idx].3 && blocked(sim, st).is_none() {
        st.confirm = Some(idx);
    } else {
        run_action(sim, st, idx, now);
    }
}

pub fn run_action(sim: &mut Sim, st: &mut State, idx: usize, now: f64) {
    use crate::openwrt::Cmd;
    let label = ACTIONS[idx].0;
    let name = crate::i18n::tr(label);
    if st.sample {
        return st.notify_toast(now, crate::i18n::trf("{}: sample data only, nothing was sent", &[&name]));
    }
    if let Some(why) = blocked(sim, st) {
        return st.notify_toast(now, crate::i18n::trf(why, &[&name]));
    }
    let exec = |command: &str, params: &[&str]| Cmd::Exec { label: label.into(), command: command.into(), params: params.iter().map(|s| s.to_string()).collect() };
    let cmd = match idx {
        0 => Cmd::Reboot,
        1 => exec("/etc/init.d/dnsmasq", &["restart"]),
        3 => exec("/sbin/sysupgrade", &["-b", SNAPSHOT_FILE]),
        4 => exec("/etc/init.d/odhcpd", &["restart"]),
        5 => Cmd::ReconnectWan,
        _ => return,
    };
    st.cmds.push(cmd);
    st.notify_toast(now, crate::i18n::trf("{}: sent to the router…", &[&name]));
}

/// Asks before a disruptive action. The page behind cannot be used meanwhile; Esc cancels, and
/// Enter presses the button that has the focus, which is "Cancel" at first.
pub fn confirm_dialog(ctx: &egui::Context, sim: &mut Sim, st: &mut State) {
    let id = Id::unique("confirm");
    let Some(action) = st.confirm else {
        // The dialog is gone: the control that opened it gets the focus back. Not sooner, egui
        // still blocks the page in the frame after the dialog.
        if let Some(Some(old)) = ctx.data_mut(|d| d.remove_temp::<Option<Id>>(id)) {
            ctx.memory_mut(|m| m.request_focus(old));
        }
        return;
    };
    let p = crate::theme::pal_for(ctx.global_style().visuals.dark_mode);
    let (name, text, _, _) = ACTIONS[action];
    // what had the focus before, kept while the dialog is open
    let before: Option<Option<Id>> = ctx.data(|d| d.get_temp(id));
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(egui::Margin::same(18));
    let modal = egui::Modal::new(id).frame(frame).show(ctx, |ui| {
        ui.set_width(360.0);
        ui.label(rt(name, 15.0, p.ink).strong());
        ui.add_space(4.0);
        ui.label(rt(text, 13.0, p.ink2));
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let yes = button(ui, "Confirm", true).clicked();
            let cancel = button(ui, "Cancel", false);
            if before.is_none() {
                let focused = ctx.memory(|m| m.focused());
                ctx.data_mut(|d| d.insert_temp(id, focused));
                cancel.request_focus();
            }
            (yes, cancel.clicked())
        })
        .inner
    });
    let (yes, no) = modal.inner;
    if yes {
        run_action(sim, st, action, ctx.input(|i| i.time));
    }
    if yes || no || modal.should_close() {
        st.confirm = None;
    }
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    let now = ui.ctx().input(|i| i.time);
    body(ui, |ui| {
        ui.label(rt("Console", 18.0, p.ink).strong());
        muted(ui, "Quick actions and shortcuts. Disruptive actions ask for confirmation first.");
        if !st.sample {
            if let Some((_, live)) = &st.rt {
                super::router::problem(ui, live);
            }
        }
        ui.add_space(14.0);
        ui.horizontal_wrapped(|ui| {
            for i in offered(sim, st) {
                let (n, d, ic, _) = ACTIONS[i];
                let (r, resp) = ui.allocate_exact_size(vec2(300.0, 96.0), Sense::click());
                ui.painter().rect_filled(r, 14.0, if resp.hovered() { p.hover } else { p.surface });
                ui.painter().rect_stroke(r, 14.0, Stroke::new(1.0, p.border), StrokeKind::Inside);
                focus_ring(ui, r.shrink(1.0), 14.0, &resp);
                icons::draw(ui.painter(), ic, Rect::from_min_size(r.min + vec2(16.0, 16.0), vec2(22.0, 22.0)), p.blue);
                let left = r.left() + 50.0;
                ui.painter().text(pos2(left, r.top() + 24.0), egui::Align2::LEFT_CENTER, crate::i18n::tr(n), FontId::proportional(14.0), p.ink);
                let text = ui.painter().layout(crate::i18n::tr(d), FontId::proportional(11.5), p.ink3, r.right() - 12.0 - left);
                ui.painter().galley(pos2(left, r.top() + 38.0), text, p.ink3);
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    start(sim, st, i, now);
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
