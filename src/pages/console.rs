use super::body;
use super::router::{self, link_state, Link};
use crate::icons::{self, Icon};
use crate::sim::*;
use crate::theme::{fs, pal, r};
use crate::widgets::*;
use crate::{Module, State};
use egui::{pos2, vec2, Align2, CornerRadius, CursorIcon, FontId, Id, Rect, Response, Sense, Stroke, StrokeKind, Ui};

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
    let (name, text) = st.confirm.map_or(("", ""), |a| (ACTIONS[a].0, ACTIONS[a].1));
    let answer = crate::widgets_controls::confirm(ctx, Id::unique("confirm"), st.confirm.is_some(), name, text, "Confirm", false);
    let (Some(action), Some(yes)) = (st.confirm, answer) else { return };
    if yes {
        run_action(sim, st, action, ctx.input(|i| i.time));
    }
    st.confirm = None;
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    let now = ui.ctx().input(|i| i.time);
    body(ui, |ui| {
        ui.label(rt("Console", 18.0, p.ink).strong());
        muted(ui, "Quick actions and shortcuts. Disruptive actions ask for confirmation first.");
        if !st.sample {
            if let Some((_, live)) = &st.rt {
                router::problem(ui, live);
            }
        }
        ui.add_space(14.0);
        let mut go = None;

        let actions = offered(sim, st);
        if !actions.is_empty() {
            group_label(ui, "Actions");
            list(ui, actions.len(), |ui, n, corners| {
                let i = actions[n];
                let (name, what, icon, _) = ACTIONS[i];
                if action_row(ui, name, what, icon, corners).clicked() {
                    start(sim, st, i, now);
                }
            });
        }

        let tiles: Vec<Jump> = quick_links(sim, st).into_iter().filter(|l| reachable(sim, st, l)).collect();
        if !tiles.is_empty() {
            group_label(ui, "Go to");
            tile_grid(ui, &tiles, &mut go);
        }

        for (label, links) in [("Security & controls", security_links()), ("Services & system", service_links(sim, st))] {
            let links: Vec<Jump> = links.into_iter().filter(|l| reachable(sim, st, l)).collect();
            if links.is_empty() {
                continue;
            }
            group_label(ui, label);
            list(ui, links.len(), |ui, n, corners| {
                if link_row(ui, &links[n], corners).clicked() {
                    go = Some((links[n].module, links[n].tab));
                }
            });
        }

        if let Some((m, tab)) = go {
            st.go(m, tab);
        }
    });
}

/// A way to another page. `value` is what is known about it now; empty when nothing is.
struct Jump {
    title: &'static str,
    icon: Icon,
    module: Module,
    tab: usize,
    value: String,
}

fn to(title: &'static str, icon: Icon, module: Module, tab: usize, value: String) -> Jump {
    Jump { title, icon, module, tab, value }
}

fn reachable(sim: &Sim, st: &State, l: &Jump) -> bool {
    router::available(sim, st, l.module) && (l.module != Module::Topology || l.tab < router::tabs(st, l.module).len())
}

/// The pages opened most, with a figure where the sample home or the router has one.
fn quick_links(sim: &Sim, st: &State) -> Vec<Jump> {
    let (mut aps, mut clients, mut ports, mut radios) = (String::new(), String::new(), String::new(), String::new());
    let count = |key: &str, n: usize| crate::i18n::trf(key, &[&n.to_string()]);
    if st.sample {
        aps = format!("{} AP", sim.aps.len());
        clients = count("{} clients", sim.clients_online());
        // the sample home's six sockets, as on its overview
        ports = format!("{:.0}°C · {}", sim.temp(sim.time), count("Ports: {}", 6));
        radios = count("{} clients", sim.devices.iter().filter(|d| d.band != Band::Wired).count());
    } else {
        if let Some(all) = st.rt.as_ref().and_then(|(_, live)| live.status.as_ref()).and_then(|s| s.clients.as_ref()) {
            clients = count("{} clients", all.len());
        }
        if let Some(snap) = sim.real.as_ref().map(|r| &r.snap) {
            let hw = snap.hw.as_ref();
            let sockets = hw.and_then(|h| h.ports.as_ref().ok()).filter(|all| !all.is_empty()).map(|all| count("Ports: {}", all.len()));
            ports = snap.temp_c.map(|t| format!("{t:.0}°C")).into_iter().chain(sockets).collect::<Vec<_>>().join(" · ");
            // Wi-Fi networks that are on. They are not access points: one radio can carry several.
            let on: Vec<_> = hw.and_then(|h| h.radios.as_ref().ok()).into_iter().flatten().flat_map(|r| &r.networks).filter(|n| n.mode == "ap" && !n.device.is_empty()).collect();
            if !on.is_empty() {
                // a network that does not list its devices leaves the sum unknown
                let listed: Option<usize> = on.iter().map(|n| n.stations.as_ref().ok().map(Vec::len)).sum();
                radios = listed.map_or_else(String::new, |n| count("{} clients", n));
            }
        }
    }
    vec![
        to(Module::Topology.tabs()[0], Icon::Topology, Module::Topology, 0, String::new()),
        to(Module::Clients.name(), Icon::Laptop, Module::Clients, 0, clients),
        to(Module::Speed.name(), Icon::Gauge, Module::Speed, 0, String::new()),
        to(Module::Topology.tabs()[1], Icon::Home, Module::Topology, 1, aps),
        to(Module::Hardware.tabs()[0], Icon::Cpu, Module::Hardware, 0, ports),
        to(Module::Hardware.tabs()[1], Icon::Wifi, Module::Hardware, 1, radios),
    ]
}

fn security_links() -> Vec<Jump> {
    vec![
        to(Module::Policy.tabs()[2], Icon::Clock, Module::Policy, 2, String::new()),
        to(Module::Policy.tabs()[0], Icon::Shield, Module::Policy, 0, String::new()),
    ]
}

fn service_links(sim: &Sim, st: &State) -> Vec<Jump> {
    let running = |up: usize, all: usize| if all == 0 { String::new() } else { format!("{up}/{all}") };
    let containers = if st.sample {
        running(sim.containers.iter().filter(|c| c.running).count(), sim.containers.len())
    } else {
        sim.real.as_ref().and_then(|r| r.snap.containers.as_ref()).map_or_else(String::new, |all| running(all.iter().filter(|c| c.running).count(), all.len()))
    };
    [(Module::Timeline, String::new()), (Module::Proxy, String::new()), (Module::Docker, containers), (Module::Drive, String::new()), (Module::Settings, String::new())]
        .into_iter()
        .map(|(m, value)| to(m.name(), m.icon(), m, 0, value))
        .collect()
}

fn group_label(ui: &mut Ui, label: &str) {
    ui.add_space(12.0);
    ui.label(rt(label, fs::SM, pal(ui).ink3));
    ui.add_space(2.0);
}

/// An icon in a quiet square.
fn icon_box(ui: &Ui, icon: Icon, min: egui::Pos2, side: f32) {
    let p = pal(ui);
    let rect = Rect::from_min_size(min, vec2(side, side));
    ui.painter().rect_filled(rect, r::CTRL, p.subtle);
    icons::draw(ui.painter(), icon, rect.shrink((side - 18.0) / 2.0), p.ink2);
}

/// Makes a painted area a button: its name for screen readers, the ring and the pointer.
fn pressable(ui: &Ui, resp: Response, name: &str, rect: Rect, radius: f32) -> Response {
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, crate::i18n::tr(name)));
    focus_ring(ui, rect.shrink(1.0), radius, &resp);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Two cards in a row, one when the page is narrow.
fn tile_grid(ui: &mut Ui, links: &[Jump], go: &mut Option<(Module, usize)>) {
    let p = pal(ui);
    let gap = 12.0;
    let columns = if ui.available_width() < 440.0 { 1 } else { 2 };
    let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
    for row in links.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for l in row {
                let (rect, resp) = ui.allocate_exact_size(vec2(width, 100.0), Sense::click());
                let fill = if resp.hovered() { p.hover } else { p.surface };
                ui.painter().rect(rect, r::PANEL, fill, Stroke::new(1.0, p.hairline), StrokeKind::Inside);
                icon_box(ui, l.icon, rect.min + vec2(16.0, 16.0), 36.0);
                ui.painter().text(pos2(rect.right() - 16.0, rect.top() + 34.0), Align2::RIGHT_CENTER, &l.value, FontId::proportional(fs::SM), p.ink3);
                ui.painter().text(pos2(rect.left() + 16.0, rect.bottom() - 24.0), Align2::LEFT_CENTER, crate::i18n::tr(l.title), FontId::proportional(fs::MD), p.ink);
                if pressable(ui, resp, l.title, rect, r::PANEL as f32).clicked() {
                    *go = Some((l.module, l.tab));
                }
            }
        });
        ui.add_space(gap - ui.spacing().item_spacing.y);
    }
}

/// One card of rows with hairlines between; `row` gets the corners its highlight has to keep.
fn list(ui: &mut Ui, rows: usize, mut row: impl FnMut(&mut Ui, usize, CornerRadius)) {
    let p = pal(ui);
    egui::Frame::new().fill(p.surface).stroke(Stroke::new(1.0, p.hairline)).corner_radius(r::PANEL).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        for i in 0..rows {
            if i > 0 {
                hline(ui);
            }
            let (top, bottom) = (if i == 0 { r::PANEL } else { 0 }, if i + 1 == rows { r::PANEL } else { 0 });
            row(ui, i, CornerRadius { nw: top, ne: top, sw: bottom, se: bottom });
        }
    });
    ui.add_space(8.0);
}

fn row_area(ui: &mut Ui, height: f32, corners: CornerRadius) -> (Rect, Response) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, corners, pal(ui).hover);
    }
    (rect, resp)
}

/// An action with what it does; the text wraps and the row grows with it.
fn action_row(ui: &mut Ui, name: &str, what: &str, icon: Icon, corners: CornerRadius) -> Response {
    let p = pal(ui);
    let wrap = (ui.available_width() - 60.0 - 48.0).max(80.0);
    let title = ui.painter().layout(crate::i18n::tr(name), FontId::proportional(fs::MD), p.ink, wrap);
    let text = ui.painter().layout(crate::i18n::tr(what), FontId::proportional(fs::SM), p.ink3, wrap);
    let tall = title.size().y + 2.0 + text.size().y;
    let (rect, resp) = row_area(ui, (tall + 24.0).max(56.0), corners);
    icon_box(ui, icon, pos2(rect.left() + 16.0, rect.center().y - 16.0), 32.0);
    let at = pos2(rect.left() + 60.0, rect.center().y - tall / 2.0);
    let below = at + vec2(0.0, title.size().y + 2.0);
    ui.painter().galley(at, title, p.ink);
    ui.painter().galley(below, text, p.ink3);
    icons::draw(ui.painter(), Icon::Play, Rect::from_center_size(pos2(rect.right() - 24.0, rect.center().y), vec2(14.0, 14.0)), p.ink3);
    pressable(ui, resp, name, rect, r::CTRL as f32)
}

/// A row that opens a page: icon, name, figure and a chevron.
fn link_row(ui: &mut Ui, l: &Jump, corners: CornerRadius) -> Response {
    let p = pal(ui);
    let (rect, resp) = row_area(ui, 56.0, corners);
    icon_box(ui, l.icon, pos2(rect.left() + 16.0, rect.center().y - 16.0), 32.0);
    ui.painter().text(pos2(rect.left() + 60.0, rect.center().y), Align2::LEFT_CENTER, crate::i18n::tr(l.title), FontId::proportional(fs::MD), p.ink);
    let tip = pos2(rect.right() - 20.0, rect.center().y);
    ui.painter().line(vec![tip + vec2(-4.0, -4.0), tip, tip + vec2(-4.0, 4.0)], Stroke::new(1.5, p.ink3));
    ui.painter().text(tip - vec2(14.0, 0.0), Align2::RIGHT_CENTER, &l.value, FontId::proportional(fs::SM), p.ink3);
    pressable(ui, resp, l.title, rect, r::CTRL as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A narrow window has one card in a row: everything to the last row is there and fits.
    #[test]
    fn a_narrow_page_keeps_its_text_inside() {
        const WIDTH: f32 = 420.0;
        for lang in 0..crate::i18n::LANGS.len() {
            crate::i18n::set(lang);
            let ctx = egui::Context::default();
            crate::theme::apply(&ctx, true);
            let (mut sim, mut st) = (Sim::new(), State { sample: true, ..State::default() });
            let mut shapes = Vec::new();
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(WIDTH, 3000.0))), ..Default::default() };
                shapes = crate::draw_frame(&ctx, input, |ui| show(ui, &mut sim, &mut st)).shapes;
            }
            let mut all = Vec::new();
            for s in &shapes {
                if let egui::Shape::Text(t) = &s.shape {
                    // an unknown figure is painted as nothing, which has no place
                    if t.galley.text().is_empty() {
                        continue;
                    }
                    let right = t.visual_bounding_rect().right();
                    assert!(right <= WIDTH, "{} ends at {right}: {}", crate::i18n::LANGS[lang].code, t.galley.text());
                    all.push(t.galley.text().to_string());
                }
            }
            let up = sim.containers.iter().filter(|c| c.running).count();
            for expected in [crate::i18n::tr(Module::Settings.name()), format!("{up}/{}", sim.containers.len())] {
                assert!(all.contains(&expected), "{expected} is missing in {all:?}");
            }
        }
        crate::i18n::set(0);
    }
}
