//! collapsible groups and devices on a canvas that pans and zooms, with a filter rail beside it.
//! The sample home and a connected router are turned into the same `Input`. Names from outside are
//! drawn with the painter, which never translates them.

use crate::i18n::{tr, trf};
use crate::icons::{self, Kind};
use crate::sim::Sim;
use crate::theme::pal;
use crate::widgets::*;
use crate::{Module, State};
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, Ui};
use std::collections::BTreeSet;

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
    Input { gateway: st.title().into(), gateway_sub: "10.0.0.1".into(), wan: (Some(up), Some(down)), group: 0, aps: sim.aps.iter().map(|a| a.name.into()).collect(), devices: devices.collect() }
}

pub fn show_sample(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let input = sample(sim, st);
    draw(ui, &input, st);
}

/// The connected router with the devices it gave an address. Dots move only on lines whose speed
/// is known: the one to the internet, and those whose every device was measured.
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
    let input = Input {
        gateway: s.model.clone().unwrap_or_else(|| "Router".into()),
        gateway_sub: s.wan_ip.clone().unwrap_or_else(|| "—".into()),
        wan: live.rate(),
        group: 1,
        aps: Vec::new(),
        devices: devices.collect(),
    };
    draw(ui, &input, st);
}

enum Glyph {
    Device(Kind),
    Internet,
    Group,
}

struct Node {
    title: String,
    sub: String,
    glyph: Glyph,
    rates: Rates,
    /// Set on a node with children: its key and whether they are shown.
    toggle: Option<(String, bool)>,
    mac: Option<String>,
    parent: Option<usize>,
    depth: usize,
    rect: Rect,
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
    let add = |nodes: &mut Vec<Node>, parent: Option<usize>, title: String, sub: String, glyph: Glyph, rates: Rates| {
        let depth = parent.map_or(0, |p: usize| nodes[p].depth + 1);
        nodes.push(Node { title, sub, glyph, rates, toggle: None, mac: None, parent, depth, rect: Rect::NOTHING });
        nodes.len() - 1
    };
    let internet = add(&mut nodes, None, tr("Internet"), String::new(), Glyph::Internet, input.wan);
    let gateway = add(&mut nodes, Some(internet), input.gateway.clone(), input.gateway_sub.clone(), Glyph::Device(Kind::Ap), input.wan);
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
                let n = add(&mut nodes, Some(gateway), name, count(mine.len()), Glyph::Device(Kind::Ap), sum(mine.iter().copied()));
                nodes[n].toggle = Some((key, open));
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
            let g = add(&mut nodes, Some(parent), label, count(all.len()), Glyph::Group, sum(all.iter().copied()));
            nodes[g].toggle = Some((key, open));
            if !open {
                continue;
            }
            all.sort_by_key(|d| d.ip.parse::<std::net::Ipv4Addr>().ok());
            for d in all {
                let n = add(&mut nodes, Some(g), d.name.clone(), d.ip.clone(), Glyph::Device(d.kind.unwrap_or(Kind::Laptop)), d.rates);
                nodes[n].mac = Some(d.mac.clone());
            }
        }
    }
    nodes
}

const HEIGHT: f32 = 62.0;
const TITLE_MAX: f32 = 170.0;

fn rate(v: Option<f32>) -> String {
    super::router_devices::rate(v)
}

/// Width a card needs for its texts.
fn width(ui: &Ui, n: &Node) -> f32 {
    let title = text_width(ui, &n.title, 12.5).min(TITLE_MAX);
    let rates = text_width(ui, &rate(n.rates.0), 11.0) + text_width(ui, &rate(n.rates.1), 11.0) + 26.0;
    (title.max(text_width(ui, &n.sub, 11.0)).max(rates) + 58.0).max(150.0).ceil()
}

/// Places the cards: depth along one axis, the leaves next to each other along the other,
/// every parent in the middle of its children.
fn layout(ui: &Ui, nodes: &mut [Node], vertical: bool) -> Rect {
    let widths: Vec<f32> = nodes.iter().map(|n| width(ui, n)).collect();
    let deepest = nodes.iter().map(|n| n.depth).max().unwrap_or(0);
    let column: Vec<f32> = (0..=deepest).map(|d| nodes.iter().zip(&widths).filter(|(n, _)| n.depth == d).map(|(_, w)| *w).fold(0.0, f32::max)).collect();
    let children: Vec<Vec<usize>> = (0..nodes.len()).map(|i| (i + 1..nodes.len()).filter(|c| nodes[*c].parent == Some(i)).collect()).collect();
    let slot = if vertical { widths.iter().copied().fold(0.0, f32::max) + 18.0 } else { HEIGHT + 10.0 };
    // places across: a walk down the tree
    let mut across = vec![0.0f32; nodes.len()];
    fn place(i: usize, children: &[Vec<usize>], slot: f32, next: &mut f32, across: &mut [f32]) {
        if children[i].is_empty() {
            across[i] = *next + slot / 2.0;
            *next += slot;
            return;
        }
        for &c in &children[i] {
            place(c, children, slot, next, across);
        }
        across[i] = (across[children[i][0]] + across[children[i][children[i].len() - 1]]) / 2.0;
    }
    if !nodes.is_empty() {
        place(0, &children, slot, &mut 0.0, &mut across);
    }
    let mut bounds = Rect::NOTHING;
    for (i, n) in nodes.iter_mut().enumerate() {
        n.rect = if vertical {
            Rect::from_center_size(pos2(across[i], n.depth as f32 * (HEIGHT + 56.0) + HEIGHT / 2.0), vec2(widths[i], HEIGHT))
        } else {
            let x: f32 = column[..n.depth].iter().map(|w| w + 64.0).sum();
            Rect::from_min_size(pos2(x, across[i] - HEIGHT / 2.0), vec2(column[n.depth], HEIGHT))
        };
        bounds = bounds.union(n.rect);
    }
    bounds
}

/// The line from a parent to a child, and along it dots: upload towards the parent, download
/// towards the child, only where the speed is known.
fn link(ui: &Ui, from: Rect, to: Rect, vertical: bool, rates: Rates, fade: f32) -> bool {
    let p = pal(ui);
    let (a, b) = if vertical { (from.center_bottom(), to.center_top()) } else { (from.right_center(), to.left_center()) };
    let pts = if vertical {
        let mid = (a.y + b.y) / 2.0;
        [a, pos2(a.x, mid), pos2(b.x, mid), b]
    } else {
        let mid = (a.x + b.x) / 2.0;
        [a, pos2(mid, a.y), pos2(mid, b.y), b]
    };
    let total = rates.0.unwrap_or(0.0) + rates.1.unwrap_or(0.0);
    let thick = if total > 0.001 { (3.0 + (1.0 + total).ln() * 1.6).min(14.0) } else { 2.0 };
    let color = if total > 0.001 { p.blue.gamma_multiply(0.2 * fade) } else { p.border_strong.gamma_multiply(fade) };
    ui.painter().add(egui::Shape::line(pts.to_vec(), Stroke::new(thick, color)));
    let lengths = [pts[0].distance(pts[1]), pts[1].distance(pts[2]), pts[2].distance(pts[3])];
    let length: f32 = lengths.iter().sum();
    let at = |mut d: f32| {
        for (i, l) in lengths.iter().enumerate() {
            if d <= *l && *l > 0.0 {
                return pts[i] + (pts[i + 1] - pts[i]) * (d / l);
            }
            d -= l;
        }
        b
    };
    let t = ui.ctx().input(|i| i.time);
    let mut moving = false;
    for (mbps, color, back) in [(rates.0, p.up, true), (rates.1, p.down, false)] {
        let Some(v) = mbps.filter(|v| *v > 0.001) else { continue };
        moving = true;
        let count = (1.0 + v.sqrt() * 0.35).min(6.0) as usize;
        for k in 0..count {
            // the two directions never start at the same place
            let f = ((t * 0.3 + k as f64 / count as f64 + if back { 0.07 } else { 0.0 }) % 1.0) as f32;
            ui.painter().circle_filled(at(length * if back { 1.0 - f } else { f }), 2.6, color.gamma_multiply(fade));
        }
    }
    moving
}

fn card_of(ui: &mut Ui, n: &Node, lit: bool, fade: f32) {
    let p = pal(ui);
    let r = n.rect;
    let f = |c: Color32| c.gamma_multiply(fade);
    ui.painter().rect_filled(r, 12.0, f(p.surface));
    ui.painter().rect_stroke(r, 12.0, Stroke::new(if lit { 2.0 } else { 1.0 }, f(if lit { p.blue } else { p.border })), StrokeKind::Inside);
    let tile = Rect::from_min_size(r.min + vec2(9.0, 15.0), vec2(32.0, 32.0));
    match n.glyph {
        Glyph::Device(kind) => icons::device_glyph(ui.painter(), tile, kind, ui.visuals().dark_mode),
        Glyph::Internet => icons::draw(ui.painter(), icons::Icon::Globe, tile.shrink(4.0), f(p.blue)),
        Glyph::Group => icons::draw(ui.painter(), icons::Icon::Grid, tile.shrink(6.0), f(p.blue)),
    }
    let x = r.left() + 48.0;
    let title = fit(ui, &n.title, 12.5, TITLE_MAX);
    ui.painter().text(pos2(x, r.top() + 14.0), Align2::LEFT_CENTER, title, FontId::proportional(12.5), f(p.ink));
    ui.painter().text(pos2(x, r.top() + 31.0), Align2::LEFT_CENTER, &n.sub, FontId::proportional(11.0), f(p.ink3));
    if n.rates != (None, None) {
        let line = Rect::from_min_max(pos2(x, r.top() + 40.0), pos2(r.right() - 4.0, r.bottom() - 4.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(line).layout(egui::Layout::left_to_right(egui::Align::Center)));
        child.spacing_mut().item_spacing.x = 8.0;
        child.set_opacity(fade);
        rl(&mut child, format!("↑ {}", rate(n.rates.0)), 11.0, p.up);
        rl(&mut child, format!("↓ {}", rate(n.rates.1)), 11.0, p.down);
    }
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
        let shown = format!("{}  {n}", fit(ui, &label, 12.5, w - 40.0));
        if ui.selectable_label(view.scope == key, raw(shown, 12.5, p.ink)).clicked() {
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
    let strip = egui::Frame::new().fill(p.bg).inner_margin(8);

    // canvas controls, above the canvas: the canvas has a layer of its own, on top of this one
    egui::Panel::top("topology_tools").frame(strip).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            let zoom = view.scene.map(|s| ui.available_width() / s.width().max(1.0));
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
            }
            if button(ui, if view.vertical { "Switch to horizontal" } else { "Switch to vertical" }, false).clicked() {
                view.vertical = !view.vertical;
            }
            if button(ui, "Fit to screen", false).clicked() {
                view.scene = None;
                view.fitted = Default::default();
            }
            if button(ui, "+", false).on_hover_text(tr("Zoom in")).clicked() {
                zoom_to = zoom.map(|z| (z + 0.1).min(*zoom_range.end()));
            }
            if button(ui, "-", false).on_hover_text(tr("Zoom out")).clicked() {
                zoom_to = zoom.map(|z| (z - 0.1).max(*zoom_range.start()));
            }
        });
    });

    // the path of the chosen device
    if let Some(&last) = lit.last() {
        egui::Panel::bottom("topology_path").frame(strip.fill(p.surface)).show(ui, |ui| {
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
    if let (Some(z), Some(scene)) = (zoom_to, view.scene) {
        view.scene = Some(Rect::from_center_size(scene.center(), canvas.size() / z));
    }
    let mut content = Rect::NOTHING;
    let vertical = view.vertical;
    let first = view.scene.is_none();
    let mut scene = view.scene.unwrap_or(Rect::ZERO);
    if first {
        // sizes first, so that the very first frame is already fitted
        content = layout(ui, &mut nodes, vertical).expand(24.0);
        scene = fitting(content, canvas.size(), *zoom_range.start());
    }
    egui::Scene::new().zoom_range(zoom_range.clone()).show(ui, &mut scene, |ui| {
        if !first {
            content = layout(ui, &mut nodes, vertical).expand(24.0);
        }
        let fade = |i: usize| if lit.is_empty() || lit.contains(&i) { 1.0 } else { 0.3 };
        for i in 0..nodes.len() {
            if let Some(parent) = nodes[i].parent {
                moving |= link(ui, nodes[parent].rect, nodes[i].rect, vertical, nodes[i].rates, fade(i));
            }
        }
        for (i, n) in nodes.iter().enumerate() {
            card_of(ui, n, !lit.is_empty() && lit.contains(&i), fade(i));
            let clicks = n.mac.is_some() || n.toggle.is_some();
            if clicks && ui.interact(n.rect, ui.scope_id().with(("node", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                match (&n.mac, &n.toggle) {
                    (Some(mac), _) => spot = Some((view.spot.as_ref() != Some(mac)).then(|| mac.clone())),
                    (None, Some((key, _))) => flip = Some(key.clone()),
                    _ => {}
                }
            }
            if let Some((_, open)) = n.toggle {
                let c = if vertical { n.rect.center_bottom() } else { n.rect.right_center() };
                ui.painter().circle_filled(c, 9.0, p.blue);
                let line = Stroke::new(1.8, Color32::WHITE);
                ui.painter().line_segment([c - vec2(4.0, 0.0), c + vec2(4.0, 0.0)], line);
                if !open {
                    ui.painter().line_segment([c - vec2(0.0, 4.0), c + vec2(0.0, 4.0)], line);
                }
            }
        }
    });
    view.scene = Some(scene);
    if nodes.len() <= 2 && !input.devices.is_empty() && !view.flipped.contains("gateway") {
        ui.painter().text(canvas.center_bottom() - vec2(0.0, 40.0), Align2::CENTER_CENTER, tr("No device matches the filter."), FontId::proportional(13.0), p.ink3);
    }
    if moving {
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
