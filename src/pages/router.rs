//! What the connected router reports, and the screen shown when there is none. Only real data:
//! nothing here is sample data, and a value the router does not send is shown as missing,
//! never as zero. `None` as the kind means OpenWrt, which can also be given commands.
use super::body;
use crate::i18n::trf;
use crate::icons;
use crate::connect::worker::Live;
use crate::connect::{Client, Kind, Status};
use crate::openwrt::{Cmd, Radio, Snapshot, Station};
use crate::sim::Sim;
use crate::theme::pal;
use crate::widgets::*;
use crate::{Module, State};
use super::router_chart::chart;
use egui::{pos2, vec2, Sense, Ui};

fn speed(v: Option<f32>) -> String {
    v.map(|v| format!("{v:.1} Mbps")).unwrap_or_else(|| "—".into())
}

pub(super) fn size(v: Option<u64>) -> String {
    match v {
        None => "—".into(),
        Some(b) if b >= 1_000_000_000 => format!("{:.1} GB", b as f64 / 1.0e9),
        Some(b) => format!("{:.1} MB", b as f64 / 1.0e6),
    }
}

/// What is known about the connection. A reading stays after a later error, which is then
/// shown next to it.
pub enum Link<'a> {
    Connecting,
    Failed(&'a str),
    Connected(&'a Status),
}

pub fn link_state(live: &Live) -> Link<'_> {
    match (&live.status, &live.error) {
        (Some(s), _) => Link::Connected(s),
        (None, Some(e)) => Link::Failed(e),
        (None, None) => Link::Connecting,
    }
}

/// One line about a connection that is not (or no longer) working.
pub fn problem(ui: &mut Ui, live: &Live) {
    let p = pal(ui);
    if let Some(e) = &live.error {
        ui.label(raw(trf("Router problem: {}", &[&super::messages::error(e)]), 13.0, p.bad));
    } else if live.status.is_none() {
        muted(ui, "Connecting…");
    }
}

/// Fills the place of the data while there is none. True: open the settings.
fn no_reading(ui: &mut Ui, live: &Live, web: bool) -> bool {
    let p = pal(ui);
    let Link::Failed(why) = link_state(live) else {
        muted(ui, "Waiting for the first reading…");
        return false;
    };
    ui.label(rt("Could not connect to the router", 16.0, p.ink).strong());
    ui.add_space(4.0);
    ui.label(raw(super::messages::error(why), 13.0, p.bad));
    // the page came from the router itself: there is nothing to set up
    if web {
        return false;
    }
    ui.add_space(4.0);
    muted(ui, "Check the address, user and password in Settings.");
    ui.add_space(10.0);
    button(ui, "Settings", true).clicked()
}

fn uptime(seconds: u64) -> String {
    trf("{}d {}h {}m", &[&(seconds / 86400).to_string(), &(seconds / 3600 % 24).to_string(), &(seconds / 60 % 60).to_string()])
}

fn missing() -> String {
    crate::i18n::tr("not reported")
}

/// The name in the middle of the top bar.
pub fn centre_title(st: &State) -> String {
    if st.sample { crate::i18n::tr("Sample data") } else { st.title().into() }
}

/// Tabs of a page that have something to show: Bluetooth devices exist only in the sample home.
pub fn tabs(st: &State, m: Module) -> &'static [&'static str] {
    let all = m.tabs();
    // without a router the floor plan needs rooms, which no router knows; the agent keeps a plan
    let plan = m == Module::Topology && st.agent.is_on();
    if m == Module::Settings || matches!(m, Module::Clients | Module::Topology) && !st.sample && !plan { &all[..1] } else { all }
}

/// An OpenWrt reading in the same shape as the other routers'. An answer that has to be there
/// but was not understood arrives as zero in the snapshot and is treated as missing.
pub fn from_openwrt(s: &Snapshot) -> Status {
    let info = s.mem_total > 0;
    Status {
        model: Some(s.model.clone()).filter(|m| !m.is_empty()),
        uptime_s: Some(s.uptime_s).filter(|u| *u > 0),
        load1: info.then_some(s.load1),
        mem_total: info.then_some(s.mem_total),
        mem_free: info.then_some(s.mem_free),
        wan_ip: s.wan_ip.clone(),
        wan_rx_bytes: s.rx_bytes,
        wan_tx_bytes: s.tx_bytes,
        extra: Vec::new(),
        clients: s.leases.as_ref().map(|all| all.iter().map(|l| {
            // counted by the access point: what it sends is what the device downloads
            let wifi = super::router_devices::station(Some(s), &l.mac).map(|(_, w)| w);
            Client { name: l.hostname.clone(), ip: l.ip.clone(), mac: l.mac.clone(), rx_bytes: wifi.and_then(|w| w.tx_bytes), tx_bytes: wifi.and_then(|w| w.rx_bytes), link: wifi_link(s, &l.mac) }
        }).collect()),
    }
}

/// `Wi-Fi <network>` for a device one of the router's access points lists, else nothing:
/// the router does not say which socket a wired device is on.
fn wifi_link(s: &Snapshot, mac: &str) -> String {
    let radios = s.hw.iter().filter_map(|h| h.radios.as_ref().ok()).flatten();
    radios.flat_map(|r| &r.networks).filter(|n| n.mode != "sta")
        .find(|n| n.stations.as_ref().is_ok_and(|all| all.iter().any(|x| x.mac.eq_ignore_ascii_case(mac))))
        .map_or_else(String::new, |n| format!("Wi-Fi {}", n.ssid))
}

/// Whether a page has something to show. The menu greys out the ones that do not.
/// Before the first reading, pages the router may still fill stay open.
pub fn available(sim: &Sim, st: &State, m: Module) -> bool {
    // the speed test measures from this computer when no router can; the traffic inspector
    // opens capture files and connects to the agent by itself
    if st.sample || matches!(m, Module::Overview | Module::Traffic | Module::Speed | Module::Settings) {
        return true;
    }
    if matches!(m, Module::Docker | Module::Proxy | Module::Clients | Module::Policy | Module::Drive | Module::Topology | Module::Hardware) && st.agent.is_on() {
        return true;
    }
    let Some((kind, live)) = &st.rt else { return false };
    match m {
        // one failed read of an OpenWrt router must not close the open page
        Module::Clients => kind.is_none() || live.status.as_ref().is_none_or(|s| s.clients.is_some()),
        Module::Docker => kind.is_none() && sim.real.as_ref().is_none_or(|r| r.had_containers || r.snap.containers.is_some()),
        Module::Hardware => kind.is_none() && sim.real.as_ref().is_none_or(|r| r.had_hw || r.snap.hw.is_some()),
        Module::Console | Module::Topology => kind.is_none(),
        // the agent keeps the event log and the history; without it only a history already read is left
        Module::Timeline => kind.is_none() && (st.agent.is_on() || sim.real.as_ref().is_none_or(|r| r.snap.history.as_ref().is_some_and(super::timeline::measured))),
        _ => false,
    }
}

/// Go back to the overview when the open page has nothing (more) to show.
pub fn leave_empty_page(sim: &Sim, st: &mut State) {
    // before the first answer nobody knows yet what has data: a page opened by its address stays
    let waiting = !st.sample && st.rt.as_ref().is_some_and(|(_, live)| live.status.is_none() && live.error.is_none());
    if !waiting && !available(sim, st, st.module) {
        st.go(Module::Overview, 0);
    }
    // the settings show one tab in the bar; their sections, in the side list, are tabs too
    let open = if st.module == Module::Settings { st.module.tabs() } else { tabs(st, st.module) };
    if st.tab[st.module.idx()] >= open.len() {
        st.tab[st.module.idx()] = 0;
    }
}

/// Every page but Settings while sample data is switched off.
pub fn real(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let kind = st.rt.as_ref().map(|(k, _)| *k);
    match (kind, st.module) {
        (_, Module::Speed) => super::speed::show(ui, sim, st, st.tab[st.module.idx()]),
        (_, Module::Traffic) => super::traffic::show(ui, sim, st, st.tab[Module::Traffic.idx()]),
        (None, _) => welcome(ui, st),
        (Some(_), Module::Overview | Module::Clients | Module::Docker) => show(ui, sim, st),
        (Some(None), Module::Hardware) => super::router_hw::show(ui, sim, st, st.tab[Module::Hardware.idx()]),
        (Some(None), Module::Console) => super::console::show(ui, sim, st),
        (Some(None), Module::Topology) => super::topology::real(ui, sim, st),
        (Some(None), Module::Timeline) => super::timeline::real(ui, sim, st),
        (Some(_), _) => body(ui, |ui| {
            title(ui, "Nothing to show here yet");
            muted(ui, "Your router does not provide data for this page.");
            ui.add_space(10.0);
            // a browser shows only the router it came from
            if !st.web && button(ui, "Show sample data", false).clicked() {
                st.sample = true;
            }
        }),
    }
}

/// Jump to the settings card of the router to connect.
fn open_settings(st: &mut State, card: usize) {
    st.go(Module::Settings, 0);
    st.settings_focus = Some(card);
}

fn welcome(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    body(ui, |ui| {
        ui.add_space(60.0);
        ui.vertical_centered(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
            crate::icons::logo(ui.painter(), r);
            ui.add_space(16.0);
            ui.label(rt("No router connected", 22.0, p.ink).strong());
            ui.add_space(4.0);
            muted(ui, "Connect your router to see its data.");
            ui.add_space(18.0);
            // side by side and centred: a row does not centre itself, so measure it first
            let labels = ["Connect OpenWrt router", "Connect another router"];
            let width: f32 = labels
                .iter()
                .map(|l| ui.painter().layout_no_wrap(crate::i18n::tr(l), egui::FontId::proportional(13.0), p.ink).size().x + 2.0 * ui.spacing().button_padding.x)
                .sum::<f32>()
                + ui.spacing().item_spacing.x;
            ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
                if button(ui, labels[0], true).clicked() {
                    st.rt_kind = 1;
                    open_settings(st, 2);
                }
                if button(ui, labels[1], false).clicked() {
                    st.rt_kind = 0;
                    open_settings(st, 6);
                }
            });
            ui.add_space(22.0);
            muted(ui, "Just looking around? The app can show a made-up home instead.");
            ui.add_space(6.0);
            if button(ui, "Show sample data", false).clicked() {
                st.sample = true;
            }
        });
    });
}

fn matches(c: &Client, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    q.is_empty() || [&c.name, &c.ip, &c.mac].iter().any(|t| t.to_lowercase().contains(&q))
}

/// The device list. When it does not fit, columns are left out (the empty ones first, then the
/// least needed); pointing at the name tells what they said. The pause link always stays.
/// `paused` is given for OpenWrt, which can block a device.
/// `wifi` is the router's snapshot and whether it is current: its access points tell more
/// about their devices.
fn client_table(ui: &mut Ui, list: &[&Client], paused: Option<&[String]>, traffic: bool, wifi: (Option<&Snapshot>, bool), cmds: &mut Vec<Cmd>) {
    const GAP: f32 = 20.0;
    const ICON: f32 = 34.0;
    let p = pal(ui);
    let or_dash = |t: &str| if t.is_empty() { "—".to_string() } else { t.to_string() };
    struct Col {
        head: &'static str,
        cells: Vec<String>,
        color: egui::Color32,
        /// The lowest goes first.
        worth: u8,
        width: f32,
    }
    let col = |head, worth, color, cell: &dyn Fn(&Client) -> String| {
        let cells: Vec<String> = list.iter().map(|c| cell(c)).collect();
        let width = cells.iter().map(|c| text_width(ui, c, 13.0)).fold(text_width(ui, &crate::i18n::tr(head), 12.0), f32::max);
        let worth = if cells.iter().all(|c| c == "—") { 0 } else { worth };
        Col { head, cells, color, worth, width }
    };
    let (snap, fresh) = wifi;
    let on_air = traffic && super::router_devices::stations(snap).next().is_some();
    let station = |c: &Client| super::router_devices::station(snap, &c.mac).map(|(_, s)| s);
    // not every driver counts: a column nobody can fill is left out
    let (rates, bytes) = super::router_devices::counted(super::router_devices::stations(snap).map(|(_, s)| s));
    let mut cols = vec![
        col("Connection", 2, p.ink2, &|c| or_dash(&c.link)),
        col("Address", 8, p.ink2, &|c| or_dash(&c.ip)),
        col("MAC", 1, p.ink2, &|c| or_dash(&c.mac)),
    ];
    if on_air {
        use super::router_devices::{now, rate};
        cols.push(col("Signal", 5, p.ink2, &|c| station(c).and_then(|s| s.signal).map_or_else(|| "—".into(), |d| format!("{d} dBm"))));
        if rates {
            cols.push(col("Download now", 7, p.down, &|c| rate(station(c).and_then(|s| now(s, fresh).1))));
            cols.push(col("Upload now", 6, p.up, &|c| rate(station(c).and_then(|s| now(s, fresh).0))));
        }
    }
    if traffic && (!on_air || bytes) {
        let (down, up) = if on_air { ("Down since joining", "Up since joining") } else { ("Download", "Upload") };
        cols.push(col(down, 4, p.down, &|c| size(c.rx_bytes)));
        cols.push(col(up, 3, p.up, &|c| size(c.tx_bytes)));
    }
    let names = col("Name", 9, p.ink, &|c| or_dash(&c.name));
    let action = match paused {
        Some(_) => GAP + ["Pause internet", "Resume internet"].iter().map(|t| text_width(ui, &crate::i18n::tr(t), 13.0)).fold(0.0, f32::max),
        None => 0.0,
    };
    let room = |cols: &[Col]| ui.available_width() - ICON - action - cols.iter().map(|c| c.width + GAP).sum::<f32>() - 2.0;
    let mut hidden: Vec<Col> = Vec::new();
    while room(&cols) < names.width.min(120.0) {
        let Some(i) = (0..cols.len()).min_by_key(|i| cols[*i].worth) else { break };
        hidden.push(cols.remove(i));
    }
    let name_width = names.width.min(room(&cols)).max(30.0);
    // egui remembers column widths by id, so each set of columns has its own
    let id = ui.scope_id().with(("clients", cols.iter().map(|c| c.head).collect::<Vec<_>>()));
    egui::Grid::new(id).min_row_height(28.0).min_col_width(0.0).spacing([GAP, 8.0]).show(ui, |ui| {
        th(ui, names.head);
        for c in &cols {
            th(ui, c.head);
        }
        ui.end_row();
        for (row, c) in list.iter().enumerate() {
            let name = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (r, _) = ui.allocate_exact_size(vec2(ICON - 8.0, 26.0), Sense::hover());
                icons::device_glyph(ui.painter(), r, glyph_of(&c.name), ui.visuals().dark_mode);
                ui.label(raw(fit(ui, &names.cells[row], 13.0, name_width), 13.0, p.ink).strong());
            });
            if !hidden.is_empty() || name_width < names.width {
                name.response.on_hover_ui(|ui| {
                    ui.label(raw(names.cells[row].as_str(), 13.0, p.ink).strong());
                    for h in &hidden {
                        ui.label(raw(format!("{}: {}", crate::i18n::tr(h.head), h.cells[row]), 12.0, p.ink2));
                    }
                });
            }
            for col in &cols {
                ui.label(raw(col.cells[row].as_str(), 13.0, col.color));
            }
            if let Some(paused) = paused {
                let blocked = paused.iter().any(|m| m.eq_ignore_ascii_case(&c.mac));
                if link(ui, if blocked { "Resume internet" } else { "Pause internet" }).clicked() {
                    cmds.push(Cmd::Pause { mac: c.mac.clone(), pause: !blocked });
                }
            }
            ui.end_row();
        }
    });
}

/// The page with only the device list.
fn clients(ui: &mut Ui, s: &Status, wifi: (Option<&Snapshot>, bool), query: &str, filter: &mut usize, cmds: &mut Vec<Cmd>) {
    let snap = wifi.0;
    let paused = snap.and_then(|s| s.paused.as_deref());
    // by band, when every access point tells who is on it; a wired device is never certain
    let radios = snap.and_then(|s| s.hw.as_ref()).and_then(|h| h.radios.as_ref().ok());
    let told = radios.is_some_and(|all| all.iter().flat_map(|r| &r.networks).filter(|n| n.mode != "sta").all(|n| n.stations.is_ok()));
    let mut bands: Vec<&str> = radios.into_iter().flatten().filter(|r| r.networks.iter().any(|n| n.mode != "sta")).filter_map(|r| r.band).collect();
    bands.sort_unstable();
    bands.dedup();
    if told && !bands.is_empty() {
        let labels: Vec<&str> = ["All"].into_iter().chain(bands.iter().copied()).chain(["Wired or unknown"]).collect();
        *filter = (*filter).min(labels.len() - 1);
        crate::widgets::tabs(ui, filter, &labels);
        ui.add_space(10.0);
    } else {
        *filter = 0;
    }
    let chosen = *filter;
    let in_band = |c: &Client| {
        let on = super::router_devices::station(snap, &c.mac);
        match chosen {
            0 => true,
            i if i <= bands.len() => on.and_then(|(r, _)| r.band) == Some(bands[i - 1]),
            _ => on.is_none(),
        }
    };
    card(ui, |ui| {
        title(ui, "Network clients");
        let Some(list) = &s.clients else {
            muted(ui, "This router does not report its clients.");
            return;
        };
        let list: Vec<&Client> = list.iter().filter(|c| matches(c, query) && in_band(c)).collect();
        if list.is_empty() && (!query.trim().is_empty() || chosen != 0) {
            muted(ui, "No matches");
            return;
        }
        client_table(ui, &list, paused, true, wifi, cmds);
        if super::router_devices::counted(super::router_devices::stations(snap).map(|(_, s)| s)) != (false, false) {
            ui.add_space(6.0);
            muted(ui, "Speed and traffic are known for Wi-Fi devices only.");
        }
    });
}

fn containers(ui: &mut Ui, snap: Option<&Snapshot>, lost: bool, query: &str, cmds: &mut Vec<Cmd>) {
    let p = pal(ui);
    card(ui, |ui| {
        title(ui, "Containers");
        let Some(list) = snap.and_then(|s| s.containers.as_ref()) else {
            muted(ui, if lost { "Containers are not being reported right now." } else { "This router does not report containers." });
            return;
        };
        let running = list.iter().filter(|c| c.running).count().to_string();
        muted(ui, &trf("{} / {} running", &[&running, &list.len().to_string()]));
        let q = query.trim().to_lowercase();
        let list: Vec<_> = list.iter().filter(|c| c.name.to_lowercase().contains(&q)).collect();
        if list.is_empty() && !q.is_empty() {
            muted(ui, "No matches");
        }
        for c in list {
            // the buttons take their place first, the texts share the rest
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let actions: &[(&str, &str)] = if c.running { &[("Stop", "stop"), ("Restart", "restart")] } else { &[("Start", "start")] };
                for (label, action) in actions {
                    if button(ui, label, false).clicked() {
                        cmds.push(Cmd::Docker { name: c.name.clone(), action: (*action).into() });
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    dot(ui, if c.running { p.ok } else { p.offline });
                    ui.add(egui::Label::new(raw(c.name.as_str(), 13.0, p.ink).strong()).truncate());
                    let about: Vec<&str> = [&c.status, &c.image, &c.port].into_iter().filter(|t| !t.is_empty()).map(String::as_str).collect();
                    ui.add(egui::Label::new(raw(about.join(" · "), 12.0, p.ink3)).truncate());
                });
            });
        }
    });
}

/// A picture for a device, guessed from its name.
pub(super) fn glyph_of(name: &str) -> icons::Kind {
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    // whole words, so that "nas" is not found inside a name
    let word = |words: &[&str]| name.split(|c: char| !c.is_alphanumeric()).any(|w| words.contains(&w));
    use icons::Kind::*;
    if has(&["ipad", "tablet"]) {
        Tablet
    } else if has(&["iphone", "phone", "android", "galaxy", "pixel", "redmi"]) {
        Phone
    } else if has(&["playstation", "xbox", "nintendo", "steamdeck"]) || word(&["ps4", "ps5"]) {
        Console
    } else if word(&["tv"]) || has(&["appletv", "bravia", "chromecast", "roku"]) {
        Tv
    } else if has(&["synology", "qnap", "truenas"]) || word(&["nas"]) {
        Nas
    } else if has(&["camera", "doorbell"]) || word(&["cam"]) {
        Camera
    } else if has(&["homepod", "speaker", "sonos"]) {
        Speaker
    } else if has(&["watch"]) {
        Watch
    } else if has(&["washer", "vacuum", "fridge", "dishwasher"]) {
        Appliance
    } else if has(&["desktop", "imac", "-pc", "macmini", "mac-mini", "mac mini", "mac studio", "mac-studio"]) {
        Desktop
    } else {
        Laptop
    }
}

type Ports = [crate::openwrt::Port];

/// The LAN ports the router reports, if it does.
fn sockets_of(snap: Option<&crate::openwrt::Snapshot>) -> Option<&Ports> {
    snap.and_then(|s| s.hw.as_ref()).and_then(|h| h.ports.as_ref().ok()).filter(|p| !p.is_empty()).map(Vec::as_slice)
}

/// One entry per port to draw, `true` with something plugged in.
fn lit_ports(sockets: Option<&Ports>, clients: &[Client]) -> Vec<bool> {
    // without any word on how devices are connected, the ports are unknown: draw none
    match sockets {
        Some(all) => all.iter().map(|p| p.link == Some(true)).collect(),
        None => {
            let known = if clients.iter().any(|c| c.link.starts_with("LAN")) { 4 } else { 0 };
            (1..=known).map(|n| clients.iter().any(|c| c.link == format!("LAN{n}"))).collect()
        }
    }
}

/// The Wi-Fi networks the router sends out: one antenna each.
fn access_points(snap: Option<&crate::openwrt::Snapshot>) -> usize {
    let radios = snap.and_then(|s| s.hw.as_ref()).and_then(|h| h.radios.as_ref().ok());
    radios.map_or(0, |all| all.iter().flat_map(|r| &r.networks).filter(|n| n.mode == "ap").count())
}

/// What the picture of the router shows, the same on every page: its ports and antennas.
pub(super) fn drawn(sim: &Sim, st: &State) -> (Vec<bool>, usize) {
    if st.sample {
        return (vec![true; 6], 2);
    }
    let Some((kind, live)) = &st.rt else { return (Vec::new(), 0) };
    let snap = if kind.is_none() { sim.real.as_ref().map(|r| &r.snap) } else { None };
    let clients = live.status.as_ref().and_then(|s| s.clients.as_deref()).unwrap_or_default();
    (lit_ports(sockets_of(snap), clients), access_points(snap))
}

/// The overview of a connected router, laid out like the sample one but holding only what
/// the router reported.
fn dashboard(ui: &mut Ui, sim: &Sim, st: &mut State) {
    let p = pal(ui);
    let t = ui.ctx().input(|i| i.time);
    let more = super::overview_cards::read(sim, st);
    let more = &more;
    let agent = st.agent.is_on();
    let history = available(sim, st, Module::Timeline);
    let Some((kind, live)) = &st.rt else { return };
    let (kind, web) = (*kind, st.web);
    let snap = if kind.is_none() { sim.real.as_ref().map(|r| &r.snap) } else { None };
    let empty = Status::default();
    let s = live.status.as_ref().unwrap_or(&empty);
    let list: &[Client] = s.clients.as_deref().unwrap_or_default();
    let extra = |label: &str| s.extra.iter().find(|(l, _)| *l == label).map(|(_, v)| v.clone());
    let (u, d) = live.rate();
    let mut cmds = Vec::new();
    let mut settings = false;

    let mut speed_test = false;
    let (wan_tab, band) = (&mut st.ov_wan, &mut st.ov_band);
    let (mut proxy_page, mut all_clients) = (false, false);
    let (mut drive_page, mut log_page) = (false, false);
    let mut left = |ui: &mut Ui, settings: &mut bool, speed_test: &mut bool, proxy_page: &mut bool| {
        compact(ui);
        ui.add_space(14.0);
        let sockets = sockets_of(snap);
        let ports = lit_ports(sockets, list);
        let points = access_points(snap);
        super::overview::chassis(ui, t, &ports, points);
        ui.vertical_centered(|ui| {
            ui.label(raw(s.model.clone().unwrap_or_else(|| crate::i18n::tr("Router")), 12.0, p.ink3));
        });
        ui.add_space(10.0);
        if s.clients.is_some() {
            let mut stats = Vec::new();
            if let Some(all) = sockets {
                stats.push((format!("{}/{}", ports.iter().filter(|on| **on).count(), all.len()), "ports"));
            }
            if points > 0 {
                stats.push((points.to_string(), "AP"));
            }
            stats.push((list.len().to_string(), "clients"));
            if list.iter().any(|c| !c.link.is_empty()) {
                let wifi = list.iter().filter(|c| c.link.starts_with("Wi-Fi")).count();
                stats.push((wifi.to_string(), "Wi-Fi"));
            }
            let lan = list.iter().filter(|c| c.link.starts_with("LAN")).count();
            if lan > 0 {
                stats.push((lan.to_string(), "LAN"));
            }
            if let Some(c) = snap.and_then(|s| s.containers.as_ref()) {
                stats.push((c.iter().filter(|c| c.running).count().to_string(), "Docker"));
            }
            super::overview::mini_stats(ui, &stats);
            ui.add_space(10.0);
        }
        ui.horizontal(|ui| {
            if kind.is_some() {
                badge(ui, "read only", p.ink2, p.subtle);
            }
            if !web && link(ui, "Settings").clicked() {
                *settings = true;
            }
        });
        if live.status.is_none() {
            // nothing was read yet, so nothing can be "not reported"
            muted(ui, if live.error.is_some() { "Not connected." } else { "Connecting…" });
            return;
        }
        problem(ui, live);
        ui.add_space(6.0);
        if let Some(ts) = super::overview_cards::tailscale(more) {
            seg(ui, wan_tab, &["WAN1", "Tailscale"], true);
            ui.add_space(6.0);
            if *wan_tab == 1 {
                super::overview_cards::tailscale_rows(ui, ts);
                ui.add_space(8.0);
            }
        }
        kv(ui, "WAN IPv4", raw_val(ui, s.wan_ip.clone().unwrap_or_else(missing)));
        if let Some(prefix) = snap.and_then(|s| s.lan6.first()) {
            kv(ui, "IPv6 prefix", raw_val(ui, format!("{prefix}/64")));
        }
        let up = match kind {
            Some(Kind::Upnp) => "Internet connection up",
            Some(Kind::Snmp) => "Up (router or its SNMP service)",
            _ => "Uptime",
        };
        kv(ui, up, raw_val(ui, s.uptime_s.map(uptime).unwrap_or_else(missing)));
        let cpu = extra("Processor").zip(extra("Memory used")).map(|(c, m)| format!("{c}  {m}"));
        let load = s.load1.zip(s.mem_total.zip(s.mem_free)).filter(|(_, (t, _))| *t > 0).map(|(l, (t, f))| format!("{l:.2}  {:.0}% / {}", (1.0 - f as f64 / t as f64) * 100.0, size(Some(t))));
        kv(ui, if cpu.is_some() { "CPU / memory" } else { "Load / memory" }, raw_val(ui, cpu.or(load).unwrap_or_else(missing)));
        // after a failed poll the last measurements are not current any more
        super::router_stats::rows(ui, snap.filter(|_| live.error.is_none()));
        if let Some(temp) = extra("Optics temperature").or_else(|| snap.and_then(|s| s.temp_c).map(|t| format!("{t:.0}°C"))) {
            kv(ui, "Temperature", raw_val(ui, temp));
        }
        *proxy_page |= super::overview_cards::proxy(ui, more);
        ui.add_space(8.0);
        hline(ui);
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            title(ui, "Internet");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| *speed_test |= link(ui, "Speed test").clicked());
        });
        kv(ui, "Received", val(ui, size(s.wan_rx_bytes)));
        kv(ui, "Sent", val(ui, size(s.wan_tx_bytes)));
        ui.horizontal(|ui| {
            ui.label(rt("Live rate", 13.0, p.ink2));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                rl(ui, format!("↓ {}", speed(d)), 13.0, p.down);
                rl(ui, format!("↑ {}", speed(u)), 13.0, p.up);
            });
        });
        // the highest rate the chart still holds; a gap is not a zero
        let peak = |of: fn(&(Option<f32>, Option<f32>)) -> Option<f32>| live.hist.iter().filter_map(of).reduce(f32::max);
        let (top_up, top_down) = (peak(|r| r.0), peak(|r| r.1));
        if top_up.is_some() || top_down.is_some() {
            ui.horizontal(|ui| {
                ui.label(rt("Peak bandwidth", 13.0, p.ink2));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    rl(ui, format!("↓ {}", speed(top_down)), 13.0, p.down);
                    rl(ui, format!("↑ {}", speed(top_up)), 13.0, p.up);
                });
            });
        }
        super::router_stats::internet(ui, snap);
        if !super::overview_cards::probes(ui, more) {
            super::router_stats::latency(ui, snap.filter(|_| live.error.is_none()));
        }
        use super::overview_cards as cards;
        let divide = |ui: &mut Ui| {
            ui.add_space(8.0);
            hline(ui);
            ui.add_space(12.0);
        };
        if more.asked {
            divide(ui);
            let (mode, lanes) = cards::lanes(more);
            *proxy_page |= super::overview_view::autopilot(ui, mode, &lanes);
            if lanes.is_empty() {
                ui.label(raw("—", 12.0, p.ink3));
            }
        }
        let containers = snap.and_then(|s| s.containers.as_ref());
        if containers.is_some() || more.asked {
            divide(ui);
            title(ui, "Services & storage");
            if more.asked {
                let ts = cards::tailscale(more).map(|t| crate::i18n::tr(if t["online"] == true { "Online" } else { "Offline" }));
                kv(ui, "Tailscale", raw_val(ui, ts.unwrap_or_else(|| "—".into())));
            }
            let running = containers.map(|all| trf("{} / {} running", &[&all.iter().filter(|c| c.running).count().to_string(), &all.len().to_string()]));
            kv(ui, "Containers", raw_val(ui, running.unwrap_or_else(|| "—".into())));
            if more.asked {
                ui.horizontal(|ui| {
                    ui.label(rt("Local storage", 13.0, p.ink2));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let disks = cards::disks(more).unwrap_or_else(|| "—".into());
                        let disks = fit(ui, &disks, 13.0, ui.available_width());
                        drive_page |= ui.add(egui::Label::new(raw(disks, 13.0, p.ink)).sense(Sense::click())).clicked();
                    });
                });
            }
        }
        if more.asked {
            divide(ui);
            log_page |= super::overview_view::activity(ui, cards::alerts(more).as_deref(), history);
        }
        let rest: Vec<_> = s.extra.iter().filter(|(l, _)| !["Processor", "Memory used", "Optics temperature"].contains(l)).collect();
        if !rest.is_empty() {
            ui.add_space(8.0);
            hline(ui);
            ui.add_space(12.0);
            title(ui, "Device");
            for (label, value) in rest {
                kv(ui, label, raw_val(ui, value.clone()));
            }
        }
        ui.add_space(16.0);
    };

    let mut goto_page = None;
    let goto = &mut goto_page;
    let mut right = |ui: &mut Ui, cmds: &mut Vec<Cmd>, settings: &mut bool| {
        ui.add_space(18.0);
        if live.status.is_none() {
            *settings |= no_reading(ui, live, web);
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(rt("Live internet throughput", 16.0, p.ink).strong());
            ui.add_space(8.0);
            super::router_stats::total(ui, snap);
            rl(ui, format!("↑ {}", speed(u)), 13.5, p.up);
            rl(ui, format!("↓ {}", speed(d)), 13.5, p.down);
        });
        ui.add_space(8.0);
        if s.wan_rx_bytes.is_none() && s.wan_tx_bytes.is_none() {
            muted(ui, "This router does not report traffic counters.");
        } else {
            chart(ui, live, 230.0);
            ui.horizontal(|ui| {
                if live.hist.len() < 2 {
                    muted(ui, "Measuring the speed…");
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| muted(ui, "Now"));
            });
        }
        ui.add_space(14.0);
        if s.clients.is_none() {
            wireless_area(ui, more, snap, list, band, agent, kind.is_none(), goto);
            muted(ui, "This router does not report its clients.");
        } else {
            ui.label(rt("Connected devices", 11.5, p.ink3));
            ui.add_space(6.0);
            let busy = busiest(snap, list, live.error.is_none());
            let days = super::overview_cards::day_bytes(more);
            let tiles: Vec<_> = busy.iter().take(8).map(|b| super::overview_view::Tile {
                name: b.name(),
                kind: glyph_of(&b.client.name),
                // the day's volume when the proxy core saw the device, else the speed now
                under: match (days.get(b.client.ip.as_str()), b.now) {
                    (Some(bytes), _) => size(Some(*bytes)),
                    (None, (None, None)) => "—".into(),
                    (None, (u, d)) => crate::sim::fmt_rate(u.unwrap_or(0.0) + d.unwrap_or(0.0)),
                },
            }).collect();
            all_clients |= super::overview_view::tiles(ui, &tiles).is_some();
            ui.add_space(8.0);
            hline(ui);
            ui.add_space(14.0);
            wireless_area(ui, more, snap, list, band, agent, kind.is_none(), goto);
            all_clients |= top_traffic(ui, snap, &busy, &days);
            ui.add_space(8.0);
            hline(ui);
            ui.add_space(14.0);
            title(ui, "Devices");
            ui.add_space(8.0);
            client_table(ui, &list.iter().collect::<Vec<_>>(), snap.and_then(|s| s.paused.as_deref()), false, (snap, false), cmds);
        }
        if kind.is_none() {
            ui.add_space(16.0);
            containers(ui, snap, sim.real.as_ref().is_some_and(|r| r.had_containers), "", cmds);
        }
        ui.add_space(20.0);
    };

    // the drawn router needs 250 points, the device list gets what is left
    let left_width = (ui.available_width() * 0.27).clamp(300.0, 340.0);
    egui::Panel::left("rt_left").exact_size(left_width).resizable(false).frame(egui::Frame::new().fill(p.canvas)).show(ui, |ui| {
        let r = ui.max_rect();
        ui.painter().line_segment([pos2(r.right(), r.top()), pos2(r.right(), r.bottom())], egui::Stroke::new(1.0_f32, p.hairline));
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 24, right: 26, top: 0, bottom: 0 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                left(ui, &mut settings, &mut speed_test, &mut proxy_page);
            });
        });
    });
    egui::CentralPanel::default().frame(egui::Frame::new().fill(p.canvas)).show(ui, |ui| {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 32, right: 30, top: 0, bottom: 0 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                right(ui, &mut cmds, &mut settings);
            });
        });
    });
    st.cmds.append(&mut cmds);
    if settings {
        st.go(Module::Settings, 0);
    } else if speed_test {
        st.go(Module::Speed, 0);
    } else if let Some((module, tab)) = goto_page {
        st.go(module, tab);
    } else if drive_page {
        st.go(Module::Drive, 0);
    } else if log_page {
        st.go(Module::Timeline, 0);
    } else if proxy_page {
        st.go(Module::Proxy, 0);
    } else if all_clients {
        st.go(Module::Clients, 0);
    }
}

/// A device of the connected router with what is known about its traffic.
struct Busy<'a> {
    client: &'a Client,
    on: Option<(&'a Radio, &'a Station)>,
    /// (upload, download) now.
    now: (Option<f32>, Option<f32>),
}

impl Busy<'_> {
    fn name(&self) -> String {
        let c = self.client;
        [&c.name, &c.ip, &c.mac].into_iter().find(|t| !t.is_empty()).cloned().unwrap_or_default()
    }
}

/// The busiest first; an unknown speed goes after a measured zero, then the bytes decide.
fn busiest<'a>(snap: Option<&'a Snapshot>, list: &'a [Client], fresh: bool) -> Vec<Busy<'a>> {
    let mut all: Vec<Busy> = list.iter().map(|client| {
        let on = super::router_devices::station(snap, &client.mac);
        let now = on.map_or((None, None), |(_, s)| super::router_devices::now(s, fresh));
        Busy { client, on, now }
    }).collect();
    let speed = |b: &Busy| b.now.0.or(b.now.1).map_or(-1.0, |_| b.now.0.unwrap_or(0.0) + b.now.1.unwrap_or(0.0));
    let bytes = |b: &Busy| b.on.map_or(0, |(_, s)| s.rx_bytes.unwrap_or(0).saturating_add(s.tx_bytes.unwrap_or(0)));
    all.sort_by(|a, b| speed(b).total_cmp(&speed(a)).then(bytes(b).cmp(&bytes(a))));
    all
}

/// True: open the list of all devices.
fn top_traffic(ui: &mut Ui, snap: Option<&Snapshot>, busy: &[Busy], days: &std::collections::HashMap<&str, u64>) -> bool {
    use super::overview_view::{Row, Volume};
    // a day per device is only known for what the proxy core carried; else the access points
    // count the bytes since a device joined
    let by_day = busy.iter().any(|b| days.contains_key(b.client.ip.as_str()));
    let counted = super::router_devices::counted(super::router_devices::stations(snap).map(|(_, s)| s)).1;
    let rows: Vec<Row> = busy.iter().take(8).map(|b| Row {
        name: b.name(),
        kind: glyph_of(&b.client.name),
        ip: if b.client.ip.is_empty() { "—".into() } else { b.client.ip.clone() },
        access: match b.on {
            Some((r, _)) => r.band.map_or_else(|| "Wi-Fi".into(), str::to_string),
            None if b.client.link.is_empty() => "—".into(),
            None => b.client.link.clone(),
        },
        dbm: b.on.and_then(|(_, s)| s.signal),
        up: b.now.0,
        down: b.now.1,
        volume: match b.on {
            _ if by_day => Volume::One(days.get(b.client.ip.as_str()).map_or_else(|| "—".into(), |n| size(Some(*n)))),
            Some((_, s)) if counted => Volume::Both(size(s.rx_bytes), size(s.tx_bytes)),
            _ => Volume::One("—".into()),
        },
    }).collect();
    let (row, all) = super::overview_view::traffic(ui, &rows, busy.len(), if by_day { "24h via proxy core" } else if counted { "Since it joined" } else { "24h traffic" });
    row.is_some() || all
}

/// Zones, access points and signals, as far as the router and its agent tell them.
#[allow(clippy::too_many_arguments)]
fn wireless_area(ui: &mut Ui, more: &super::overview_cards::Extra, snap: Option<&Snapshot>, clients: &[Client], band: &mut usize, agent: bool, openwrt: bool, goto: &mut Option<(Module, usize)>) {
    use super::overview_view as view;
    if !openwrt {
        return;
    }
    let count = |n: Option<usize>| n.map_or_else(|| "—".to_string(), |n| n.to_string());
    let (zone_count, rules) = super::overview_cards::zone_counts(more);
    let conntrack = snap.and_then(|s| s.metrics.connections).map(|c| c.0 as usize);
    let stack = more.proxy.as_ref().and_then(|v| v["tun_stack"].as_str()).filter(|s| !s.is_empty());
    let zones = view::Zones {
        metrics: vec![("Firewall zones", count(zone_count), false), ("Zone rules", count(rules), true), ("Conntrack", count(conntrack), false)],
        line: stack.map_or_else(|| "DNS: —".to_string(), |s| trf("Transparent proxy: {}", &[s])),
    };
    let radios = snap.and_then(|s| s.hw.as_ref()).and_then(|h| h.radios.as_ref().ok());
    let all = || radios.into_iter().flatten().flat_map(|r| r.networks.iter().map(move |n| (r, n)));
    let access: Vec<_> = all().filter(|(_, n)| n.mode == "ap").collect();
    let mut policy = false;
    if access.is_empty() {
        policy = view::zones(ui, &zones, agent);
    } else {
        let mut bands: Vec<&str> = access.iter().filter_map(|(r, _)| r.band).collect();
        bands.sort_unstable();
        bands.dedup();
        let labels: Vec<&str> = if bands.len() > 1 { std::iter::once("All").chain(bands.iter().copied()).collect() } else { bands.clone() };
        *band = (*band).min(labels.len().saturating_sub(1));
        let chosen = if bands.len() > 1 { band.checked_sub(1).and_then(|i| bands.get(i).copied()) } else { None };
        let stations = |of: Option<&str>| access.iter().filter(|(r, _)| of.is_none() || r.band == of).filter_map(|(_, n)| n.stations.as_ref().ok()).flatten().collect::<Vec<_>>();
        let on_band = stations(chosen);
        let missing = access.iter().filter(|(r, _)| chosen.is_none() || r.band == chosen).find_map(|(_, n)| n.stations.as_ref().err().copied());
        let signals: Vec<(String, i32)> = on_band.iter().filter_map(|s| {
            let known = clients.iter().find(|c| c.mac.eq_ignore_ascii_case(&s.mac) && !c.name.is_empty());
            Some((known.map_or_else(|| s.mac.clone(), |c| c.name.clone()), s.signal?))
        }).collect();
        let shown_band = chosen.or_else(|| (bands.len() == 1).then(|| bands[0])).unwrap_or("Wi-Fi");
        let wifi = view::Wifi { on_band: on_band.len(), wireless: stations(None).len(), signals, band: shown_band.to_string(), missing };
        let mut open_radios = false;
        view::halves(ui, |ui| {
            open_radios = view::experience(ui, &wifi, band, &labels);
            super::overview_cards::weak_clients(ui, wifi.signals.clone());
        }, |ui| policy = view::zones(ui, &zones, agent));
        ui.add_space(12.0);
        let mut points: Vec<view::Ap> = access.iter().map(|(r, n)| {
            let channel = r.channel.as_ref().filter(|c| *c != "auto").map(|c| format!("CH {c}"));
            let width = r.width_mhz.map(|w| format!("{w} MHz"));
            view::Ap {
                name: if n.ssid.is_empty() { n.device.clone() } else { n.ssid.clone() },
                under: [r.band.map(String::from), channel, width].into_iter().flatten().collect::<Vec<_>>().join(" / "),
                state: r.up.map(|up| (crate::i18n::tr(if up { "Online" } else { "Offline" }), up)),
                count: n.stations.as_ref().map_or_else(|_| "—".to_string(), |s| trf("{} clients", &[&s.len().to_string()])),
                mesh: false,
            }
        }).collect();
        let own = points.len();
        // a radio that joins another router is the way to it
        for (_, n) in all().filter(|(_, n)| n.mode == "sta" || n.mode == "mesh") {
            let rate = n.stations.as_ref().ok().and_then(|s| s.first()).and_then(|s| s.tx_link);
            points.push(view::Ap {
                name: crate::i18n::tr("Mesh backhaul"),
                under: n.ssid.clone(),
                state: rate.map(|r| (format!("{r:.0} Mbps"), true)),
                count: crate::i18n::tr("View topology"),
                mesh: true,
            });
        }
        match view::aps(ui, &points) {
            Some(i) if i >= own => *goto = Some((Module::Topology, 0)),
            Some(_) => open_radios = true,
            None => {}
        }
        ui.add_space(8.0);
        view::coverage(ui, &wifi, false);
        if open_radios {
            *goto = Some((Module::Hardware, 1));
        }
    }
    if policy {
        *goto = Some((Module::Policy, 0));
    }
    ui.add_space(8.0);
    hline(ui);
    ui.add_space(14.0);
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    let module = st.module;
    if module == Module::Overview {
        return dashboard(ui, sim, st);
    }
    let Some((kind, live)) = &st.rt else { return };
    let (kind, web) = (*kind, st.web);
    let snap = if kind.is_none() { sim.real.as_ref().map(|r| &r.snap) } else { None };
    let mut cmds = Vec::new();
    let mut settings = false;
    let lost = sim.real.as_ref().is_some_and(|r| r.had_containers);
    let query = if module == Module::Docker { &mut st.docker_filter } else { &mut st.cl_query };
    body(ui, |ui| {
        let model = live.status.as_ref().and_then(|s| s.model.clone());
        ui.horizontal(|ui| {
            let name = model.unwrap_or_else(|| crate::i18n::tr("Router"));
            ui.label(raw(fit(ui, &name, 18.0, ui.available_width() * 0.4), 18.0, p.ink).strong());
            if kind.is_some() {
                badge(ui, "read only", p.ink2, p.subtle);
            }
            if !web && link(ui, "Settings").clicked() {
                settings = true;
            }
            if live.status.is_some() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let hint = if module == Module::Docker { "Filter containers" } else { "Filter by name, IP or MAC" };
                    crate::widgets_controls::search_field(ui, query, hint, 220.0);
                });
            }
        });
        let Link::Connected(s) = link_state(live) else {
            ui.add_space(10.0);
            settings |= no_reading(ui, live, web);
            return;
        };
        problem(ui, live);
        ui.add_space(10.0);
        match module {
            Module::Docker => containers(ui, snap, lost, query, &mut cmds),
            _ => clients(ui, s, (snap, live.error.is_none()), query, &mut st.cl_filter, &mut cmds),
        }
    });
    st.cmds.append(&mut cmds);
    if settings {
        st.go(Module::Settings, 0);
    }
}
