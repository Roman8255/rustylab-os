//! collapsible groups and devices on a canvas that pans and zooms, with a filter rail beside it.
//! The sample home and a connected router are turned into the same `Input`. Names from outside are
//! drawn with the painter, which never translates them.

use crate::i18n::{tr, trf};
use super::topology_tube::{self as tube, Flow, Path};
use crate::icons::{self, Kind};
use crate::sim::Sim;
use crate::theme::pal;
use crate::widgets::*;
use crate::{Module, State};
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, Ui};
use std::collections::{BTreeSet, HashMap};

/// What the user chose on this tab.
#[derive(Default)]
pub struct View {
    pub query: String,
    /// 0 by device type, 1 by link; until chosen, what the data is good for: a router tells the
    /// link of a device, its type is only a guess from the name.
    pub group: Option<usize>,
    /// Which devices: empty is all, else a key of `Device::link_key` or of an access point.
    pub scope: String,
    pub active_only: bool,
    pub vertical: bool,
    /// Keys clicked away from how they start: access points and the gateway start open,
    /// groups as `Input::starts_open` says.
    pub flipped: BTreeSet<String>,
    /// The device whose path is lit up, by MAC address.
    pub spot: Option<String>,
    /// The part of the canvas in view.
    scene: Option<Rect>,
    /// What the view was last fitted to.
    fitted: (bool, Option<usize>, Vec<String>, String),
    /// The measured links by the node they end at, and when they were last moved.
    flows: HashMap<String, Flow>,
    moved_at: f64,
}

/// (upload, download) in Mbps; `None` was not measured.
type Rates = (Option<f32>, Option<f32>);

struct Device {
    name: String,
    ip: String,
    mac: String,
    kind: Option<Kind>,
    /// Place of its access point in `Input::aps`; `None`: on the gateway itself.
    ap: Option<usize>,
    /// Key and label of the link it is on.
    link_key: String,
    link: String,
    rates: Rates,
}

struct Input {
    gateway: String,
    gateway_sub: String,
    /// LAN ports of the drawn gateway and its antennas, as on the overview.
    ports: Vec<bool>,
    antennas: usize,
    wan: Rates,
    group: usize,
    aps: Vec<String>,
    devices: Vec<Device>,
}

impl Input {
    /// A router with few devices shows them all at once; a larger home starts with closed groups.
    fn starts_open(&self) -> bool {
        self.group == 1 && self.devices.len() <= 30
    }
}

/// Kind of a device the router only knows the name of.
fn guess(name: &str) -> Option<Kind> {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["iphone", "pixel", "phone", "redmi", "galaxy"]) {
        Some(Kind::Phone)
    } else if has(&["ipad", "tablet"]) {
        Some(Kind::Tablet)
    } else if has(&["macbook", "laptop", "notebook", "thinkpad"]) {
        Some(Kind::Laptop)
    } else if has(&["desktop", "imac", "mac-mini", "macmini", "workstation"]) {
        Some(Kind::Desktop)
    } else if has(&["appletv", "apple-tv", "tv", "chromecast"]) {
        Some(Kind::Tv)
    } else if has(&["homepod", "speaker", "sonos"]) {
        Some(Kind::Speaker)
    } else if has(&["xbox", "playstation", "ps5", "switch"]) {
        Some(Kind::Console)
    } else if has(&["camera", "cam-", "plug", "bulb", "light", "sensor", "thermostat"]) {
        Some(Kind::Appliance)
    } else {
        None
    }
}

/// (order, key, label) of the group by device type.
fn category(kind: Option<Kind>) -> (u8, &'static str, &'static str) {
    match kind {
        Some(Kind::Desktop | Kind::Laptop | Kind::Phone | Kind::Tablet | Kind::Watch) => (0, "personal", "Personal"),
        Some(Kind::Tv | Kind::Console | Kind::Speaker) => (1, "media", "Media & audio"),
        Some(Kind::Ap | Kind::Nas | Kind::Camera | Kind::Appliance | Kind::Light) => (2, "iot", "Smart home"),
        None => (3, "other", "Other"),
    }
}

/// Sum of the measured parts; `None` when none was. A lower bound: for the dots, never shown.
fn part<'a>(all: impl Iterator<Item = &'a Device>) -> Rates {
    let add = |sum: Option<f32>, x: Option<f32>| x.map(|x| sum.unwrap_or(0.0) + x).or(sum);
    all.fold((None, None), |(u, d), x| (add(u, x.rates.0), add(d, x.rates.1)))
}

/// Sum of the parts, only when every part was measured.
fn sum<'a>(all: impl Iterator<Item = &'a Device>) -> Rates {
    all.fold((Some(0.0), Some(0.0)), |(u, d), x| (u.zip(x.rates.0).map(|(a, b)| a + b), d.zip(x.rates.1).map(|(a, b)| a + b)))
}

fn sample(sim: &Sim, st: &State) -> Input {
    use crate::sim::Band;
    let t = sim.time;
    let (up, down) = sim.wan(t);
    let devices = sim.devices.iter().map(|d| {
        let (u, dn) = sim.device_rate(d, t);
        let (link_key, link) = match d.band {
            Band::Wired => ("wired", tr("Wired ETH")),
            Band::G5 => ("5g", "5 GHz".into()),
            Band::G24 => ("24g", "2.4 GHz".into()),
            Band::Iot => ("iot", "IoT".into()),
        };
        Device { name: d.name.into(), ip: d.ip.into(), mac: d.mac.clone(), kind: Some(d.kind), ap: d.ap.checked_sub(1).filter(|i| *i < sim.aps.len()), link_key: link_key.into(), link, rates: (Some(u), Some(dn)) }
    });
    let (ports, antennas) = super::router::drawn(sim, st);
    Input { gateway: st.title().into(), gateway_sub: "10.0.0.1".into(), ports, antennas, wan: (Some(up), Some(down)), group: 0, aps: sim.aps.iter().map(|a| a.name.into()).collect(), devices: devices.collect() }
}

pub fn show_sample(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let input = sample(sim, st);
    draw(ui, &input, st);
}

/// The connected router with the devices it gave an address. Dots move only on lines with a
/// measured speed; a group's figures are shown only when every device in it was measured.
pub fn real(ui: &mut Ui, sim: &Sim, st: &mut State) {
    let Some((_, live)) = &st.rt else { return };
    let empty = crate::connect::Status::default();
    let s = live.status.as_ref().unwrap_or(&empty);
    let lan_ip = sim.real.as_ref().and_then(|r| r.snap.leases.as_ref()).is_some();
    let Some(clients) = s.clients.as_ref().filter(|_| lan_ip) else {
        super::body(ui, |ui| muted(ui, "This router does not report its clients."));
        return;
    };
    let snap = sim.real.as_ref().map(|r| &r.snap);
    let fresh = live.error.is_none();
    let devices = clients.iter().map(|c| {
        let found = super::router_devices::station(snap, &c.mac);
        let rates = found.map_or((None, None), |(_, w)| super::router_devices::now(w, fresh));
        let band = found.and_then(|(r, _)| r.band);
        let (link_key, link) = match (c.link.is_empty(), band) {
            (true, _) => ("wired".into(), tr("Wired or unknown")),
            (false, Some(b)) => (format!("{} {b}", c.link), format!("{} ({b})", c.link)),
            (false, None) => (c.link.clone(), c.link.clone()),
        };
        let name = if c.name.is_empty() { c.ip.clone() } else { c.name.clone() };
        Device { kind: guess(&c.name), name, ip: c.ip.clone(), mac: c.mac.clone(), ap: None, link_key, link, rates }
    });
    let (ports, antennas) = super::router::drawn(sim, st);
    let input = Input {
        ports,
        antennas,
        gateway: s.model.clone().unwrap_or_else(|| "Router".into()),
        gateway_sub: s.wan_ip.clone().unwrap_or_else(|| "—".into()),
        wan: live.rate(),
        group: 1,
        aps: Vec::new(),
        devices: devices.collect(),
    };
    draw(ui, &input, st);
}

enum Look {
    Internet,
    Gateway { ports: Vec<bool>, antennas: usize },
    Ap,
    /// Icon of the group and whether it is the smart-home (orange) one.
    Group(icons::Icon, bool),
    Device(Kind),
}

struct Node {
    /// The same from frame to frame.
    id: String,
    title: String,
    sub: String,
    look: Look,
    count: usize,
    rates: Rates,
    /// What moves the dots on the link to it: for a group, what its measured devices add up to.
    flow: Rates,
    /// Set on a node with children: its key and whether they are shown.
    toggle: Option<(String, bool)>,
    mac: Option<String>,
    parent: Option<usize>,
    /// Everything the node draws.
    rect: Rect,
    /// Middle of its icon or card: links meet here.
    anchor: egui::Pos2,
}

/// The tree, parents before their children.
fn tree(input: &Input, view: &View) -> Vec<Node> {
    let q = view.query.trim().to_lowercase();
    let shown: Vec<&Device> = input.devices.iter()
        .filter(|d| view.scope.is_empty() || d.link_key == view.scope || d.ap.is_some_and(|i| input.aps[i] == view.scope))
        .filter(|d| !view.active_only || d.rates.0.unwrap_or(0.0) + d.rates.1.unwrap_or(0.0) >= 0.02)
        .filter(|d| q.is_empty() || d.name.to_lowercase().contains(&q) || d.ip.contains(&q))
        .collect();
    // a search shows what it found, not the closed group around it
    let searching = !q.is_empty();
    let count = |n: usize| trf("{} clients", &[&n.to_string()]);
    let mut nodes = Vec::new();
    let add = |nodes: &mut Vec<Node>, id: String, parent: Option<usize>, title: String, sub: String, look: Look, rates: Rates| {
        nodes.push(Node { id, title, sub, look, count: 0, rates, flow: rates, toggle: None, mac: None, parent, rect: Rect::NOTHING, anchor: egui::Pos2::ZERO });
        nodes.len() - 1
    };
    let internet = add(&mut nodes, "internet".into(), None, tr("Internet"), String::new(), Look::Internet, input.wan);
    let gateway = add(&mut nodes, "gateway".into(), Some(internet), input.gateway.clone(), input.gateway_sub.clone(), Look::Gateway { ports: input.ports.clone(), antennas: input.antennas }, input.wan);
    let gateway_open = !view.flipped.contains("gateway");
    nodes[gateway].toggle = Some(("gateway".into(), gateway_open));
    if !gateway_open {
        return nodes;
    }
    for ap in std::iter::once(None).chain((0..input.aps.len()).map(Some)) {
        let mine: Vec<&Device> = shown.iter().copied().filter(|d| d.ap == ap).collect();
        if mine.is_empty() {
            continue;
        }
        let parent = match ap {
            None => gateway,
            Some(i) => {
                let name = input.aps[i].clone();
                let key = format!("ap:{name}");
                let open = searching || !view.flipped.contains(&key);
                let n = add(&mut nodes, key.clone(), Some(gateway), name, count(mine.len()), Look::Ap, sum(mine.iter().copied()));
                nodes[n].toggle = Some((key, open));
                nodes[n].flow = part(mine.iter().copied());
                if !open {
                    continue;
                }
                n
            }
        };
        let group_of = |d: &Device| if view.group.unwrap_or(input.group) == 0 {
            let (order, key, label) = category(d.kind);
            (order, key.to_string(), tr(label))
        } else {
            (u8::from(d.link_key == "wired"), d.link_key.clone(), d.link.clone())
        };
        let mut groups: Vec<((u8, String, String), Vec<&Device>)> = Vec::new();
        for d in mine {
            let g = group_of(d);
            match groups.iter_mut().find(|(k, _)| *k == g) {
                Some((_, all)) => all.push(d),
                None => groups.push((g, vec![d])),
            }
        }
        groups.sort_by(|a, b| a.0.cmp(&b.0));
        for ((_, key, label), mut all) in groups {
            let key = format!("{}/{key}", ap.map_or("", |i| input.aps[i].as_str()));
            let open = searching || view.flipped.contains(&key) != input.starts_open();
            let (icon, warm) = match all[0] {
                d if view.group.unwrap_or(input.group) == 0 => match category(d.kind).1 {
                    "personal" => (icons::Icon::Laptop, false),
                    "media" => (icons::Icon::Play, false),
                    "iot" => (icons::Icon::Home, true),
                    _ => (icons::Icon::Grid, false),
                },
                d if d.link_key == "wired" => (icons::Icon::Topology, false),
                d => (icons::Icon::Wifi, d.link_key == "iot"),
            };
            let g = add(&mut nodes, key.clone(), Some(parent), label, String::new(), Look::Group(icon, warm), sum(all.iter().copied()));
            nodes[g].count = all.len();
            nodes[g].flow = part(all.iter().copied());
            nodes[g].toggle = Some((key, open));
            if !open {
                continue;
            }
            all.sort_by_key(|d| d.ip.parse::<std::net::Ipv4Addr>().ok());
            for d in all {
                let n = add(&mut nodes, format!("mac:{}", d.mac), Some(g), d.name.clone(), d.ip.clone(), Look::Device(d.kind.unwrap_or(Kind::Laptop)), d.rates);
                nodes[n].mac = Some(d.mac.clone());
            }
        }
    }
    nodes
}

/// Side of a node's icon, and the height of a group's card.
const ICON: f32 = 40.0;
const TITLE_MAX: f32 = 144.0;
/// Width of the gateway's chassis.
const CHASSIS: f32 = 100.0;
/// How far the antennas of the gateway reach above the room of an icon.
const ANTENNAS: f32 = 16.0;

fn rate(v: Option<f32>) -> String {
    super::router_devices::rate(v)
}

/// The internet node says nothing of speed: the line to the gateway and the gateway do.
fn shows_rates(n: &Node) -> bool {
    n.rates != (None, None) && !matches!(n.look, Look::Internet)
}

fn rates_width(ui: &Ui, n: &Node) -> f32 {
    text_width(ui, &rate(n.rates.0), 11.0) + text_width(ui, &rate(n.rates.1), 11.0) + 34.0
}

/// Width of a group's card: its icon, the whole label and the count.
fn card_width(ui: &Ui, n: &Node) -> f32 {
    (text_width(ui, &n.title, 12.0) + text_width(ui, &n.count.to_string(), 11.0) + 72.0).max(168.0).ceil()
}

/// Room a node takes, with its texts.
fn size(ui: &Ui, n: &Node) -> egui::Vec2 {
    let rates = if shows_rates(n) { rates_width(ui, n) } else { 0.0 };
    let line = if shows_rates(n) { 15.0 } else { 0.0 };
    if matches!(n.look, Look::Group(..)) {
        return vec2(card_width(ui, n).max(rates), ICON + 4.0 + line);
    }
    let text = text_width(ui, &n.title, 12.0).min(TITLE_MAX).max(text_width(ui, &n.sub, 11.0));
    let sub = if n.sub.is_empty() { 0.0 } else { 14.0 };
    let art = if matches!(n.look, Look::Gateway { .. }) { CHASSIS } else { ICON };
    vec2(text.max(rates).max(art).ceil() + 4.0, ICON + 4.0 + 15.0 + sub + line)
}

/// each other across, every parent in the middle of its children.
fn layout(ui: &Ui, nodes: &mut [Node], vertical: bool) -> Rect {
    let sizes: Vec<egui::Vec2> = nodes.iter().map(|n| size(ui, n)).collect();
    let has_ap = nodes.iter().any(|n| matches!(n.look, Look::Ap));
    let depth = |look: &Look| {
        let at = match look {
            Look::Internet => [92.0, 58.0],
            Look::Gateway { .. } => [310.0, 204.0],
            Look::Ap => [555.0, 374.0],
            Look::Group(..) => if has_ap { [795.0, 540.0] } else { [590.0, 374.0] },
            Look::Device(_) => if has_ap { [1075.0, 716.0] } else { [880.0, 560.0] },
        };
        at[usize::from(vertical)]
    };
    let own = |i: usize| if vertical {
        sizes[i].x.max(128.0) + 20.0
    } else {
        sizes[i].y + if matches!(nodes[i].look, Look::Group(..)) { 40.0 } else { 16.0 }
    };
    // room across for every subtree, children first
    let (mut under, mut span) = (vec![0.0f32; nodes.len()], vec![0.0f32; nodes.len()]);
    for i in (0..nodes.len()).rev() {
        span[i] = own(i).max(under[i]);
        if let Some(p) = nodes[i].parent {
            under[p] += span[i];
        }
    }
    // then places, parents first; `next` is where the next child of a node begins
    let mut next = vec![0.0f32; nodes.len()];
    let mut start = vec![0.0f32; nodes.len()];
    for i in 0..nodes.len() {
        if let Some(p) = nodes[i].parent {
            start[i] = next[p];
            next[p] += span[i];
        }
        next[i] = start[i] + (span[i] - under[i]) / 2.0;
    }
    let mut across: Vec<f32> = (0..nodes.len()).map(|i| start[i] + span[i] / 2.0).collect();
    for i in (0..nodes.len()).rev() {
        let mine: Vec<f32> = (i + 1..nodes.len()).filter(|c| nodes[*c].parent == Some(i)).map(|c| across[c]).collect();
        if let (Some(first), Some(last)) = (mine.first(), mine.last()) {
            across[i] = (first + last) / 2.0;
        }
    }
    let mut bounds = Rect::NOTHING;
    for (i, n) in nodes.iter_mut().enumerate() {
        n.anchor = if vertical { pos2(across[i], depth(&n.look)) } else { pos2(depth(&n.look), across[i]) };
        n.rect = Rect::from_min_size(n.anchor - vec2(sizes[i].x / 2.0, ICON / 2.0), sizes[i]);
        if matches!(n.look, Look::Gateway { antennas: 1.., .. }) {
            n.rect.min.y -= ANTENNAS;
        }
        bounds = bounds.union(n.rect);
    }
    bounds
}

/// Where the links to the children start, and the +/- button sits.
fn fork(ui: &Ui, n: &Node, vertical: bool) -> egui::Pos2 {
    if vertical {
        return pos2(n.anchor.x, n.rect.bottom() + 10.0);
    }
    let out = match n.look {
        Look::Internet => 28.0,
        Look::Gateway { .. } => 56.0,
        Look::Group(..) => card_width(ui, n) / 2.0,
        _ => 36.0,
    };
    n.anchor + vec2(out, 0.0)
}

/// Where the link from the parent arrives.
fn entry(ui: &Ui, n: &Node, vertical: bool) -> egui::Pos2 {
    if vertical {
        return n.anchor - vec2(0.0, ICON / 2.0 - 4.0);
    }
    let into = match n.look {
        Look::Gateway { .. } => 46.0,
        Look::Group(..) => card_width(ui, n) / 2.0,
        _ => 34.0,
    };
    n.anchor - vec2(into, 0.0)
}

/// Tubes and dots of every link, under the nodes. A link that feeds others runs on behind its node
/// to where they fork; a last one runs up to its device. True while dots move.
fn links(ui: &Ui, nodes: &[Node], vertical: bool, lit: &[usize], flows: &mut HashMap<String, Flow>, dt: f32, zoom: f32) -> bool {
    let p = pal(ui);
    let dark = ui.visuals().dark_mode;
    let mut ends: Vec<usize> = Vec::new();
    let mut paths: Vec<Path> = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        let Some(parent) = n.parent else { continue };
        let (a, b) = (fork(ui, &nodes[parent], vertical), entry(ui, n, vertical));
        let feeds = nodes.iter().any(|c| c.parent == Some(i));
        let tail = if feeds { Some(fork(ui, n, vertical)) } else { (!vertical && !matches!(n.look, Look::Group(..))).then(|| b + vec2(14.0, 0.0)) };
        paths.push(Path::new(a, b, vertical, tail));
        ends.push(i);
    }
    let counts = tube::counts(&paths);
    let mut mesh = egui::Mesh::default();
    let mut live = HashMap::new();
    for ((path, &i), count) in paths.iter().zip(&ends).zip(counts) {
        let n = &nodes[i];
        let dimmed = !lit.is_empty() && !lit.contains(&i);
        // nothing measured: no dots and nothing left to fade out
        let flow = (n.flow != (None, None)).then(|| Flow::of(flows.get(&n.id).copied(), n.flow, dt));
        tube::tube(ui.painter(), path, flow.map_or(0.0, |f| f.rate), p.blue, dark, if dimmed { 0.25 } else { 1.0 });
        let Some(flow) = flow else { continue };
        if !dimmed {
            let seed = n.id.bytes().fold(0u64, |s, b| s.wrapping_mul(131).wrapping_add(u64::from(b)));
            let alpha = tube::dot_alpha(dark);
            tube::dots(&mut mesh, path, flow, count, seed, p.up.gamma_multiply(alpha), p.down.gamma_multiply(alpha), 1.0 / (zoom * ui.ctx().pixels_per_point()).max(0.01));
        }
        live.insert(n.id.clone(), flow);
    }
    *flows = live;
    let moving = !mesh.is_empty();
    ui.painter().add(egui::Shape::mesh(mesh));
    moving
}

/// The two speeds, centred under a node.
pub(super) fn speeds(ui: &mut Ui, middle: f32, top: f32, up: Option<f32>, down: Option<f32>, fade: f32) {
    let p = pal(ui);
    let w = text_width(ui, &rate(up), 11.0) + text_width(ui, &rate(down), 11.0) + 34.0;
    let line = Rect::from_min_size(pos2(middle - w / 2.0, top), vec2(w, 15.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(line).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.spacing_mut().item_spacing.x = 6.0;
    child.set_opacity(fade);
    let idle = up.unwrap_or(0.0) + down.unwrap_or(0.0) <= 0.00005;
    rl(&mut child, format!("↑ {}", rate(up)), 11.0, if idle { p.ink3 } else { p.up });
    rl(&mut child, format!("↓ {}", rate(down)), 11.0, if idle { p.ink3 } else { p.down });
}

fn node_of(ui: &mut Ui, n: &Node, vertical: bool, lit: bool, fade: f32) {
    let p = pal(ui);
    let f = |c: Color32| c.gamma_multiply(fade);
    let icon = Rect::from_center_size(n.anchor, egui::Vec2::splat(ICON));
    if let Look::Group(glyph, warm) = n.look {
        let color = if warm { p.warn } else { p.blue };
        let card = Rect::from_center_size(n.anchor, vec2(card_width(ui, n), ICON));
        ui.painter().rect_filled(card, 12.0, f(p.surface));
        ui.painter().rect_stroke(card, 12.0, Stroke::new(1.0, f(color.gamma_multiply(0.35))), StrokeKind::Inside);
        let round = pos2(card.left() + 22.0, card.center().y);
        ui.painter().circle_filled(round, 12.0, f(color));
        icons::draw(ui.painter(), glyph, Rect::from_center_size(round, vec2(14.0, 14.0)), f(Color32::WHITE));
        ui.painter().text(pos2(card.left() + 40.0, card.center().y), Align2::LEFT_CENTER, &n.title, FontId::proportional(12.0), f(p.ink));
        let count = n.count.to_string();
        let chip = Rect::from_center_size(pos2(card.right() - 20.0, card.center().y), vec2(text_width(ui, &count, 11.0) + 12.0, 17.0));
        ui.painter().rect_filled(chip, 9.0, f(p.subtle));
        ui.painter().text(chip.center(), Align2::CENTER_CENTER, count, FontId::proportional(11.0), f(p.ink2));
        if shows_rates(n) {
            speeds(ui, n.anchor.x, card.bottom() + 4.0, n.rates.0, n.rates.1, fade);
        }
        return;
    }
    if lit {
        ui.painter().rect_stroke(icon.expand(2.0), 12.0, Stroke::new(2.0, p.blue), StrokeKind::Outside);
    }
    match n.look {
        Look::Internet => {
            ui.painter().rect_filled(icon, 10.0, f(p.subtle));
            icons::draw(ui.painter(), icons::Icon::Globe, icon.shrink(7.0), f(p.ink2));
        }
        Look::Gateway { ref ports, antennas } => gateway_art(ui, n.anchor, ports, antennas, fade),
        Look::Ap => ap_art(ui, n.anchor, fade),
        Look::Device(kind) => icons::device_glyph(ui.painter(), icon.shrink(2.0), kind, ui.visuals().dark_mode),
        Look::Group(..) => {}
    }
    let mut y = icon.bottom() + 4.0;
    // the vertical tree runs its links through the texts: they get a quiet ground
    if vertical {
        let under = Rect::from_min_max(pos2(n.rect.left(), y - 1.0), n.rect.max);
        ui.painter().rect_filled(under, 6.0, p.bg.gamma_multiply(0.82));
    }
    let title = fit(ui, &n.title, 12.0, TITLE_MAX);
    ui.painter().text(pos2(n.anchor.x, y), Align2::CENTER_TOP, title, FontId::proportional(12.0), f(p.ink));
    y += 15.0;
    if !n.sub.is_empty() {
        ui.painter().text(pos2(n.anchor.x, y), Align2::CENTER_TOP, &n.sub, FontId::proportional(11.0), f(p.ink3));
        y += 14.0;
    }
    if shows_rates(n) {
        speeds(ui, n.anchor.x, y, n.rates.0, n.rates.1, fade);
    }
}

/// Body of the hardware pictures: dark in both themes, as the things themselves are.
const BODY: Color32 = Color32::from_rgb(38, 41, 48);
const LID: Color32 = Color32::from_rgb(58, 62, 72);

/// The gateway, drawn as on the overview with its ports and antennas.
pub(super) fn gateway_art(ui: &Ui, at: egui::Pos2, ports: &[bool], antennas: usize, fade: f32) {
    let scale = CHASSIS / super::overview::CASE.x;
    super::overview::router_art(ui.painter(), at, scale, ports, antennas, None, ui.visuals().dark_mode, fade);
}

/// An access point: a narrow box standing upright, with its light.
fn ap_art(ui: &Ui, at: egui::Pos2, fade: f32) {
    let f = |c: Color32| c.gamma_multiply(fade);
    let body = Rect::from_center_size(at, vec2(24.0, ICON));
    ui.painter().rect_filled(body, 5.0, f(BODY));
    ui.painter().rect_stroke(body, 5.0, Stroke::new(1.0, f(LID)), StrokeKind::Inside);
    ui.painter().rect_filled(Rect::from_min_size(body.min + vec2(4.0, 3.0), vec2(5.0, ICON - 6.0)), 2.0, f(LID));
    ui.painter().circle_filled(at + vec2(4.0, 13.0), 1.8, f(pal(ui).blue));
}

/// A card of square buttons, one under another; returns the one pressed.
fn strip(ui: &mut Ui, buttons: &[(&str, &str)]) -> Option<usize> {
    let p = pal(ui);
    let (card, _) = ui.allocate_exact_size(vec2(32.0, 32.0 * buttons.len() as f32), Sense::hover());
    ui.painter().rect_filled(card, 8.0, p.surface);
    ui.painter().rect_stroke(card, 8.0, Stroke::new(1.0, p.border), StrokeKind::Inside);
    let mut pressed = None;
    for (i, (icon, label)) in buttons.iter().enumerate() {
        let r = Rect::from_min_size(card.min + vec2(0.0, 32.0 * i as f32), vec2(32.0, 32.0));
        let resp = ui.interact(r, ui.scope_id().with((*icon, i)), Sense::click()).on_hover_text(tr(label));
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr(label)));
        if resp.hovered() {
            ui.painter().rect_filled(r.shrink(2.0), 6.0, p.hover);
        }
        if i > 0 {
            ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, p.border));
        }
        let (c, s) = (r.center(), Stroke::new(1.5, p.ink2));
        let line = |a: egui::Vec2, b: egui::Vec2| {
            ui.painter().line_segment([c + a, c + b], s);
        };
        match *icon {
            "+" => (line(vec2(-6.0, 0.0), vec2(6.0, 0.0)), line(vec2(0.0, -6.0), vec2(0.0, 6.0))).1,
            "-" => line(vec2(-6.0, 0.0), vec2(6.0, 0.0)),
            "fit" => {
                ui.painter().circle_stroke(c, 4.5, s);
                for d in [vec2(1.0, 0.0), vec2(-1.0, 0.0), vec2(0.0, 1.0), vec2(0.0, -1.0)] {
                    line(d * 4.5, d * 7.5);
                }
            }
            arrow => {
                // no arrow glyphs in the fonts
                let d = if arrow == "down" { vec2(0.0, 1.0) } else { vec2(1.0, 0.0) };
                let side = vec2(d.y, d.x) * 4.0;
                line(d * -6.0, d * 6.0);
                line(d * 6.0, d * 2.0 + side);
                line(d * 6.0, d * 2.0 - side);
            }
        }
        if resp.clicked() {
            pressed = Some(i);
        }
    }
    pressed
}

/// The path from the internet to a node.
fn path(nodes: &[Node], mut i: usize) -> Vec<usize> {
    let mut out = vec![i];
    while let Some(p) = nodes[i].parent {
        out.push(p);
        i = p;
    }
    out.reverse();
    out
}

fn rail(ui: &mut Ui, input: &Input, view: &mut View) {
    let p = pal(ui);
    ui.spacing_mut().item_spacing.y = 6.0;
    let w = ui.available_width();
    crate::widgets_controls::search_field(ui, &mut view.query, "Filter by name / IP", w);
    ui.add_space(8.0);
    ui.label(rt("Group by", 11.0, p.ink3));
    let mut group = view.group.unwrap_or(input.group);
    if seg(ui, &mut group, &["Device type", "Link band"], true) {
        view.group = Some(group);
    }
    ui.add_space(8.0);
    ui.label(rt("Access range", 11.0, p.ink3));
    let mut scopes: Vec<(String, String)> = Vec::new();
    for d in &input.devices {
        if !scopes.iter().any(|(k, _)| *k == d.link_key) {
            scopes.push((d.link_key.clone(), d.link.clone()));
        }
    }
    scopes.sort();
    scopes.extend(input.aps.iter().map(|a| (a.clone(), a.clone())));
    scopes.insert(0, (String::new(), tr("All clients")));
    for (key, label) in scopes {
        let n = input.devices.iter().filter(|d| key.is_empty() || d.link_key == key || d.ap.is_some_and(|i| input.aps[i] == key)).count();
        let (r, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
        let chosen = view.scope == key;
        if chosen || resp.hovered() {
            ui.painter().rect_filled(r, 8.0, if chosen { p.selected } else { p.hover });
        }
        let color = if chosen { p.blue } else { p.ink };
        let shown = fit(ui, &label, 12.5, w - 50.0);
        ui.painter().text(r.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, shown, FontId::proportional(12.5), color);
        ui.painter().text(r.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, n.to_string(), FontId::proportional(12.0), if chosen { p.blue } else { p.ink3 });
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
        if resp.clicked() {
            view.scope = key;
        }
    }
    ui.add_space(8.0);
    crate::widgets_controls::checkbox(ui, &mut view.active_only, "Active traffic only");
    ui.add_space(8.0);
    for (color, label) in [(p.up, "Upload particles"), (p.down, "Download particles")] {
        ui.horizontal(|ui| {
            dot(ui, color);
            ui.label(rt(label, 11.0, p.ink3));
        });
    }
}

fn draw(ui: &mut Ui, input: &Input, st: &mut State) {
    let mut view = std::mem::take(&mut st.topology);
    let p = pal(ui);
    egui::Panel::left("topology_rail").exact_size(224.0).resizable(false)
        .frame(egui::Frame::new().fill(p.surface).inner_margin(16))
        .show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| rail(ui, input, &mut view));
        });
    let mut nodes = tree(input, &view);
    // fitted anew when the tree on screen is another one; clicks change it from the next frame on
    let fitted = (view.vertical, view.group, view.flipped.iter().cloned().collect::<Vec<_>>(), format!("{}\n{}\n{}", view.scope, view.query, view.active_only));
    if view.fitted != fitted {
        view.scene = None;
        view.fitted = fitted;
    }
    let lit: Vec<usize> = view.spot.as_ref().and_then(|mac| nodes.iter().position(|n| n.mac.as_ref() == Some(mac))).map_or_else(Vec::new, |i| path(&nodes, i));
    let (mut flip, mut spot, mut moving) = (None, None, false);
    let zoom_range = 0.24..=2.5;
    let mut zoom_to = None;
    let strip_frame = egui::Frame::new().fill(p.bg).inner_margin(8);

    // the path of the chosen device
    if let Some(&last) = lit.last() {
        egui::Panel::bottom("topology_path").frame(strip_frame.fill(p.surface)).show(ui, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if button(ui, "Cancel", false).clicked() {
                    spot = Some(None);
                }
                if button(ui, "Details", false).clicked() {
                    st.go(Module::Clients, 0);
                    st.cl_sel = None;
                    st.route_client = nodes[last].mac.as_ref().map(|m| m.to_ascii_uppercase());
                }
                let chain = lit.iter().map(|&i| nodes[i].title.as_str()).collect::<Vec<_>>().join(" / ");
                let chain = fit(ui, &chain, 12.0, ui.available_width() - 8.0);
                ui.label(raw(chain, 12.0, p.ink));
            });
        });
    }

    let canvas = ui.available_rect_before_wrap();
    ui.painter().rect_filled(canvas, 0.0, p.bg);
    let mut content = Rect::NOTHING;
    let vertical = view.vertical;
    let now = ui.input(|i| i.time);
    // paused in the top bar: the dots stand still
    let dt = if st.live { (now - view.moved_at).clamp(0.0, 0.1) as f32 } else { 0.0 };
    view.moved_at = now;
    let first = view.scene.is_none();
    let mut scene = view.scene.unwrap_or(Rect::ZERO);
    if first {
        // sizes first, so that the very first frame is already fitted
        content = layout(ui, &mut nodes, vertical).expand(24.0);
        scene = fitting(content, canvas.size(), *zoom_range.start());
    }
    let zoomed = canvas.width() / scene.width().max(1.0);
    egui::Scene::new().zoom_range(zoom_range.clone()).show(ui, &mut scene, |ui| {
        if !first {
            content = layout(ui, &mut nodes, vertical).expand(24.0);
        }
        let fade = |i: usize| if lit.is_empty() || lit.contains(&i) { 1.0 } else { 0.3 };
        moving = links(ui, &nodes, vertical, &lit, &mut view.flows, dt, zoomed);
        for (i, n) in nodes.iter().enumerate() {
            node_of(ui, n, vertical, !lit.is_empty() && lit.contains(&i), fade(i));
            let mut clicked = false;
            if n.mac.is_some() || n.toggle.is_some() {
                clicked = ui.interact(n.rect, ui.scope_id().with(("node", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
            }
            if let Some((_, open)) = n.toggle {
                let c = fork(ui, n, vertical);
                ui.painter().circle_filled(c, 9.0, p.blue);
                let line = Stroke::new(1.8, Color32::WHITE);
                ui.painter().line_segment([c - vec2(4.0, 0.0), c + vec2(4.0, 0.0)], line);
                if !open {
                    ui.painter().line_segment([c - vec2(0.0, 4.0), c + vec2(0.0, 4.0)], line);
                }
                let button = Rect::from_center_size(c, vec2(22.0, 22.0));
                clicked |= ui.interact(button, ui.scope_id().with(("toggle", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
            }
            if clicked {
                match (&n.mac, &n.toggle) {
                    (Some(mac), _) => spot = Some((view.spot.as_ref() != Some(mac)).then(|| mac.clone())),
                    (None, Some((key, _))) => flip = Some(key.clone()),
                    _ => {}
                }
            }
        }
    });
    view.scene = Some(scene);

    // the controls lie on the canvas, in layers of their own above it
    let zoom = canvas.width() / scene.width().max(1.0);
    egui::Area::new(egui::Id::unique("topology_zoom")).order(egui::Order::Middle).pivot(Align2::LEFT_BOTTOM).fixed_pos(canvas.left_bottom() + vec2(14.0, -14.0)).show(ui.ctx(), |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let turn = if view.vertical { ("right", "Switch to horizontal") } else { ("down", "Switch to vertical") };
        match strip(ui, &[turn, ("fit", "Fit to screen")]) {
            Some(0) => view.vertical = !view.vertical,
            Some(_) => {
                view.scene = None;
                view.fitted = Default::default();
            }
            None => {}
        }
        match strip(ui, &[("+", "Zoom in"), ("-", "Zoom out")]) {
            Some(0) => zoom_to = Some((zoom + 0.1).min(*zoom_range.end())),
            Some(_) => zoom_to = Some((zoom - 0.1).max(*zoom_range.start())),
            None => {}
        }
    });
    if let (Some(z), Some(scene)) = (zoom_to, view.scene) {
        view.scene = Some(Rect::from_center_size(scene.center(), canvas.size() / z));
        ui.ctx().request_repaint();
    }
    egui::Area::new(egui::Id::unique("topology_expand")).order(egui::Order::Middle).pivot(Align2::RIGHT_TOP).fixed_pos(canvas.right_top() + vec2(-14.0, 14.0)).show(ui.ctx(), |ui| {
        let all_open = nodes.iter().all(|n| n.toggle.as_ref().is_none_or(|(_, open)| *open));
        if button(ui, if all_open { "Collapse all" } else { "Expand all" }, false).clicked() {
            // closed access points and the gateway open again; groups are flipped where they must be
            view.flipped.clear();
            if all_open == input.starts_open() {
                for d in &input.devices {
                    let ap = d.ap.map_or("", |i| input.aps[i].as_str());
                    let key = if view.group.unwrap_or(input.group) == 0 { category(d.kind).1 } else { &d.link_key };
                    view.flipped.insert(format!("{ap}/{key}"));
                }
            }
            ui.ctx().request_repaint();
        }
    });
    if nodes.len() <= 2 && !input.devices.is_empty() && !view.flipped.contains("gateway") {
        ui.painter().text(canvas.center_bottom() - vec2(0.0, 40.0), Align2::CENTER_CENTER, tr("No device matches the filter."), FontId::proportional(13.0), p.ink3);
    }
    if moving && st.live {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    }
    if let Some(key) = flip {
        if !view.flipped.remove(&key) {
            view.flipped.insert(key);
        }
    }
    if let Some(chosen) = spot {
        view.spot = chosen;
    }
    st.topology = view;
}

/// The view that holds all of `content`, never larger than life.
fn fitting(content: Rect, viewport: egui::Vec2, min_zoom: f32) -> Rect {
    let zoom = (viewport.x / content.width()).min(viewport.y / content.height()).clamp(min_zoom, 1.0);
    Rect::from_center_size(content.center(), viewport / zoom)
}

#[cfg(test)]
mod part_tests {
    use super::*;

    #[test]
    fn a_partly_measured_group_moves_but_shows_no_total() {
        let device = |n: u8, rates| Device { name: format!("d{n}"), ip: format!("10.0.0.{n}"), mac: n.to_string(), kind: None, ap: None, link_key: "wifi".into(), link: "Wi-Fi".into(), rates };
        let input = Input { gateway: "r".into(), gateway_sub: String::new(), ports: Vec::new(), antennas: 0, wan: (None, None), group: 1, aps: Vec::new(), devices: vec![device(2, (Some(1.0), Some(8.0))), device(3, (None, None))] };
        let nodes = tree(&input, &View::default());
        let group = nodes.iter().find(|n| matches!(n.look, Look::Group(..))).unwrap();
        assert_eq!((group.rates, group.flow), ((None, None), (Some(1.0), Some(8.0))));
        assert_eq!(part(input.devices[1..].iter()), (None, None));
    }
}
