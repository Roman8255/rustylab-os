use super::overview_cards::{self as cards, Extra};
use super::overview_view as view;
use crate::icons::{self, Icon};
use crate::sim::*;
use crate::theme::pal;
use crate::widgets::*;
use crate::{Module, State};
use egui::{pos2, vec2, Align, Color32, Layout, Rect, Sense, Stroke, Ui};

pub(super) const ANTENNA: Color32 = Color32::from_rgb(0x3a, 0x3e, 0x48);

/// Where the antennas stand, left to right of the middle: one at the right, more spread evenly
/// from the left end to the right one.
fn antenna_places(n: usize) -> Vec<f32> {
    const END: f32 = 100.0;
    match n {
        0 => Vec::new(),
        1 => vec![END],
        _ => (0..n).map(|i| -END + 2.0 * END * i as f32 / (n - 1) as f32).collect(),
    }
}

/// Size of the drawn router's case before scaling.
pub(super) const CASE: egui::Vec2 = vec2(250.0, 84.0);

/// The drawn router. One slot per LAN port; a lit one has something plugged in and blinks.
/// One antenna per Wi-Fi network the router sends out.
pub(super) fn chassis(ui: &mut Ui, t: f64, lit: &[bool], antennas: usize) {
    let p = pal(ui);
    let w = ui.available_width();
    // the antennas need room above the case
    let above = if antennas > 0 { 24.0 } else { 0.0 };
    let (r, _) = ui.allocate_exact_size(vec2(w, 150.0 + above), Sense::hover());
    let at = r.center() + vec2(0.0, above / 2.0 - 4.0);
    let slots = router_art(ui.painter(), at, 1.0, lit, antennas, Some(t), ui.visuals().dark_mode, 1.0);
    // cables
    let n = lit.len();
    for (i, (on, from)) in lit.iter().zip(slots).enumerate() {
        if *on {
            let to = pos2(from.x + (i as f32 - (n as f32 - 1.0) / 2.0) * 3.0, r.bottom() - 14.0);
            ui.painter().line_segment([from, to], Stroke::new(1.4, p.ink3.gamma_multiply(0.5)));
        }
    }
}

/// The router itself, the same picture on every page: `at` is the middle of its case, `s` its
/// size beside the one of the overview. Without a time the port lights do not blink.
/// Returns the foot of every slot.
#[allow(clippy::too_many_arguments)]
pub(super) fn router_art(pt: &egui::Painter, at: egui::Pos2, s: f32, lit: &[bool], antennas: usize, t: Option<f64>, dark: bool, fade: f32) -> Vec<egui::Pos2> {
    let f = |c: Color32| c.gamma_multiply(fade);
    let body = Rect::from_center_size(at, CASE * s);
    // behind the case, so their feet are covered by it
    for x in antenna_places(antennas) {
        let x = at.x + x * s;
        let rod = Rect::from_min_max(pos2(x - 3.0 * s, body.top() - 44.0 * s), pos2(x + 3.0 * s, body.top() + 8.0 * s));
        pt.rect_filled(rod, 3.0 * s, f(ANTENNA));
        pt.rect_filled(Rect::from_min_max(pos2(rod.left() - 2.0 * s, body.top() - 6.0 * s), pos2(rod.right() + 2.0 * s, body.top() + 8.0 * s)), 2.0 * s, f(Color32::from_rgb(0x4a, 0x4f, 0x5a)));
    }
    // soft shadow
    pt.rect_filled(body.translate(vec2(0.0, 12.0 * s)).shrink2(vec2(8.0 * s, 0.0)), 18.0 * s, f(Color32::from_black_alpha(if dark { 70 } else { 22 })));
    pt.rect_filled(body, 12.0 * s, f(Color32::from_rgb(0x1b, 0x1d, 0x22)));
    pt.rect_filled(Rect::from_min_max(body.min, pos2(body.max.x, body.min.y + 34.0 * s)), 12.0 * s, f(Color32::from_rgb(0x26, 0x29, 0x30)));
    for i in 0..14 {
        let x = body.left() + (24.0 + i as f32 * 15.0) * s;
        pt.line_segment([pos2(x, body.top() + 8.0 * s), pos2(x, body.top() + 28.0 * s)], Stroke::new((2.0 * s).max(1.0), f(Color32::from_rgb(0x14, 0x15, 0x18))));
    }
    let n = lit.len();
    let apart = (210.0 / n.max(1) as f32).min(30.0);
    // many ports: narrower slots, so that they never touch
    let slot = vec2(22.0f32.min(apart - 3.0), 15.0) * s;
    let mut feet = Vec::with_capacity(n);
    for (i, on) in lit.iter().enumerate() {
        // centred as a group, closer together when there are many
        let x = at.x + (i as f32 - (n as f32 - 1.0) / 2.0) * apart * s;
        let port = Rect::from_center_size(pos2(x, body.bottom() - 22.0 * s), slot);
        pt.rect_filled(port, 2.0 * s, f(Color32::from_rgb(0xc9, 0xcd, 0xd6)));
        pt.rect_filled(port.shrink(3.0 * s), s, f(Color32::from_rgb(0x2c, 0x2f, 0x36)));
        feet.push(pos2(x, port.bottom()));
        if *on {
            let blink = t.is_none_or(|t| hash((t * 2.0) as u64 + i as u64) > 0.35);
            pt.circle_filled(pos2(x, body.bottom() - 8.0 * s), (1.8 * s).max(1.0), f(if blink { Color32::from_rgb(0x34, 0xd3, 0x99) } else { Color32::from_rgb(0x2a, 0x6a, 0x55) }));
        }
    }
    feet
}

pub(super) fn mini_stats(ui: &mut Ui, items: &[(String, &str)]) {
    let p = pal(ui);
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(w, 36.0), Sense::hover());
    ui.painter().rect_filled(r, 10.0, p.subtle);
    for (i, (n, l)) in items.iter().enumerate() {
        let cx = r.left() + r.width() * (i as f32 + 0.5) / items.len() as f32;
        let job = {
            let mut j = egui::text::LayoutJob::default();
            j.append(n, 0.0, egui::TextFormat { font_id: egui::FontId::proportional(13.0), color: p.ink, ..Default::default() });
            j.append(&format!(" {}", crate::i18n::tr(l)), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.0), color: p.ink2, ..Default::default() });
            j
        };
        let g = ui.painter().layout_job(job);
        ui.painter().galley(pos2(cx - g.size().x / 2.0, r.center().y - g.size().y / 2.0), g, p.ink);
    }
}

fn left(ui: &mut Ui, sim: &mut Sim, st: &mut State, extra: &Extra) {
    let p = pal(ui);
    let t = sim.time;
    compact(ui);
    ui.add_space(14.0);
    chassis(ui, sim.time, &[true; 6], 2);
    ui.vertical_centered(|ui| {
        match &sim.real {
            Some(r) => muted(ui, &format!("{} · up {}d {}h", r.snap.hostname, r.snap.uptime_s / 86400, (r.snap.uptime_s / 3600) % 24)),
            None => muted(ui, "Up 42d 1h"),
        }
    });
    ui.add_space(10.0);
    mini_stats(ui, &[("6/6".into(), "ports"), ("2".into(), "AP"), (format!("{}", sim.clients_online()), "clients"), (format!("{}", sim.containers.iter().filter(|c| c.running).count()), "Docker")]);
    ui.add_space(10.0);
    seg(ui, &mut st.ov_wan, &["WAN1", "Tailscale"], true);
    ui.add_space(6.0);
    if st.ov_wan == 0 {
        kv(ui, "WAN IPv4", val(ui, sim.real.as_ref().and_then(|r| r.snap.wan_ip.clone()).unwrap_or_else(|| "203.0.113.24".into())));
        kv(ui, "IPv6 prefix", val(ui, "2001:db8:20::/60"));
    } else if let Some(ts) = cards::tailscale(extra) {
        cards::tailscale_rows(ui, ts);
    }
    match &sim.real {
        Some(r) => kv(ui, "Load / memory", val(ui, format!("{:.2}  {:.0}% of {:.1} GB", r.snap.load1, r.mem_used_frac() * 100.0, r.snap.mem_total as f32 / 1.0e9))),
        None => kv(ui, "CPU / memory", val(ui, format!("{:.1}%  4.2 / 15.4 GB", sim.cpu(t)))),
    }
    kv(ui, "Temp / power", val(ui, format!("{:.0}°C  {:.1} W", sim.temp(t), sim.power(t))));
    if cards::proxy(ui, extra) {
        st.go(Module::Proxy, 0);
    }
    ui.add_space(8.0);
    hline(ui);
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        icons::draw(ui.painter(), Icon::Cloud, Rect::from_min_size(ui.cursor().min + vec2(0.0, 2.0), vec2(16.0, 16.0)), p.blue);
        ui.add_space(22.0);
        ui.label(rt("Fiber Provider", 13.5, p.ink).strong());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if link(ui, "Speed test").clicked() { st.go(Module::Speed, 0); }
        });
    });
    let (u, d) = sim.wan(t);
    kv(ui, "24-hour traffic", val(ui, "174 GB"));
    ui.horizontal(|ui| {
        ui.label(rt("Live rate", 13.0, p.ink2));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            rl(ui, format!("↓ {}", fmt_rate(d)), 13.0, p.down);
            rl(ui, format!("↑ {}", fmt_rate(u)), 13.0, p.up);
        });
    });
    ui.horizontal(|ui| {
        ui.label(rt("Peak bandwidth", 13.0, p.ink2));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| { rl(ui, "↓ 1000M", 13.0, p.down); });
    });
    ui.horizontal(|ui| {
        ui.label(rt("24h line health ", 12.0, p.ink2));
        ui.label(rt("100.00%", 12.0, p.ok));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| { muted(ui, "Reconnected 0 times"); });
    });
    strip(ui, 24, &[], p.ok, p.warn);
    ui.add_space(12.0);
    cards::probes(ui, extra);
    ui.add_space(10.0);
    hline(ui);
    ui.add_space(12.0);
    let kinds = [(Icon::Play, "Video & streaming"), (Icon::File, "Development & code"), (Icon::Copy, "AI / LLM"), (Icon::Cloud, "Cloud & office"), (Icon::Cloud, "Apple / iCloud"), (Icon::Home, "Smart home / IoT")];
    if view::autopilot(ui, "Managed", &kinds.map(|(i, n)| (i, n.to_string(), String::new()))) {
        st.go(Module::Proxy, 0);
    }
    ui.add_space(10.0);
    hline(ui);
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        title(ui, "Services & storage");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| { ui.label(rt("Active", 12.5, p.ok)); });
    });
    kv(ui, "Tailscale", val(ui, "Online"));
    kv(ui, "Containers", { let n = sim.containers.iter().filter(|c| c.running).count().to_string(); rt(crate::i18n::trf("{} / {} running", &[&n, &n]), 13.0, p.ok) });
    kv(ui, "Local storage", val(ui, "NVMe 41°C  SATA 36°C"));
    ui.add_space(10.0);
    hline(ui);
    ui.add_space(12.0);
    if view::activity(ui, Some(&[]), true) {
        st.go(Module::Timeline, 0);
    }
    ui.add_space(16.0);
}

fn right(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    let t = sim.time;
    ui.add_space(18.0);
    let (u, d) = sim.wan(t);
    ui.horizontal(|ui| {
        ui.label(rt("Live internet throughput", 16.0, p.ink).strong());
        ui.add_space(8.0);
        ui.label(rt("24-hour total", 13.0, p.ink2));
        ui.label(rt("174 GB", 13.0, p.ink).strong());
        rl(ui, format!("↑ {}", fmt_rate(u)), 13.5, p.up);
        rl(ui, format!("↓ {}", fmt_rate(d)), 13.5, p.down);
        if ui.available_width() > 330.0 {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                muted(ui, "Last 14 min");
                ui.add_space(10.0);
                rl(ui, "Peak ↑ 85.1 Mbps / ↓ 1.08 Gbps", 12.0, p.ink3);
            });
        }
    });
    ui.add_space(8.0);
    mirror_chart(ui, sim, |s, t| s.wan(t), 230.0, true);
    ui.add_space(14.0);
    ui.label(rt("Active clients, 24h", 11.5, p.ink3));
    ui.add_space(6.0);
    let mut top: Vec<usize> = (0..sim.devices.len()).collect();
    top.sort_by(|a, b| sim.devices[*b].gb24.total_cmp(&sim.devices[*a].gb24));
    let tiles: Vec<_> = top.iter().take(8).map(|&i| { let d = &sim.devices[i]; view::Tile { name: d.name.into(), kind: d.kind, under: fmt_gb(d.gb24) } }).collect();
    if let Some(k) = view::tiles(ui, &tiles) {
        st.cl_sel = Some(top[k]);
        st.go(Module::Clients, 0);
    }
    ui.add_space(8.0);
    hline(ui);
    ui.add_space(14.0);

    st.ov_band = st.ov_band.min(1);
    let band = if st.ov_band == 0 { Band::G5 } else { Band::G24 };
    let on_band: Vec<_> = sim.devices.iter().filter(|d| d.band == band).map(|d| (d.name.to_string(), d.dbm)).collect();
    let wifi = view::Wifi {
        on_band: on_band.len(),
        signals: on_band,
        wireless: sim.devices.iter().filter(|d| d.band != Band::Wired).count(),
        band: if st.ov_band == 0 { "5G".into() } else { "2.4G".into() },
        missing: None,
    };
    let zones = view::Zones {
        metrics: vec![("Internal zone", "15".into(), false), ("IoT zone", "11".into(), true), ("Conntrack", "2,124".into(), false)],
        line: crate::i18n::tr("Fake-IP · DoH/DoT · transparent proxy"),
    };
    let (mut radios, mut policy) = (false, false);
    let sel = &mut st.ov_band;
    view::halves(ui, |ui| {
        radios = view::experience(ui, &wifi, sel, &["5G", "2.4G"]);
        cards::weak_clients(ui, wifi.signals.clone());
    }, |ui| policy = view::zones(ui, &zones, true));
    ui.add_space(12.0);
    let mut aps: Vec<_> = sim.aps.iter().map(|a| view::Ap {
        name: a.name.into(),
        under: format!("CH {} / 160 MHz / CH {} / 20 MHz", a.ch5, a.ch24),
        state: Some((crate::i18n::tr("Online"), true)),
        count: a.clients.to_string(),
        mesh: false,
    }).collect();
    aps.push(view::Ap { name: crate::i18n::tr("Mesh backhaul"), under: "ETH2 2.5G".into(), state: Some(("2500 Mbps".into(), true)), count: crate::i18n::tr("View topology"), mesh: true });
    match view::aps(ui, &aps) {
        Some(i) if i == sim.aps.len() => st.go(Module::Topology, 0),
        Some(_) => radios = true,
        None => {}
    }
    ui.add_space(8.0);
    let floor = view::coverage(ui, &wifi, true);
    ui.add_space(8.0);
    hline(ui);
    ui.add_space(14.0);

    let mut busy: Vec<(usize, f32, f32)> = (0..sim.devices.len()).map(|i| { let (u, d) = sim.device_rate(&sim.devices[i], t); (i, u, d) }).collect();
    busy.sort_by(|a, b| (b.1 + b.2).total_cmp(&(a.1 + a.2)));
    busy.truncate(8);
    let rows: Vec<_> = busy.iter().map(|&(i, u, d)| {
        let dv = &sim.devices[i];
        let wired = dv.band == Band::Wired;
        view::Row {
            name: dv.name.into(), kind: dv.kind, ip: dv.ip.into(),
            access: if wired { "Wired".into() } else { dv.band.label().into() },
            dbm: (!wired).then_some(dv.dbm), up: Some(u), down: Some(d),
            volume: view::Volume::One(fmt_gb(dv.gb24)),
        }
    }).collect();
    let (row, all) = view::traffic(ui, &rows, sim.devices.len(), "24h traffic");
    if let Some(k) = row {
        st.cl_sel = Some(busy[k].0);
    }
    if radios {
        st.go(Module::Hardware, 1);
    } else if policy {
        st.go(Module::Policy, 0);
    } else if floor {
        st.go(Module::Topology, 1);
    } else if row.is_some() || all {
        st.go(Module::Clients, 0);
    }
    ui.add_space(20.0);
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    let extra = cards::read(sim, st);
    // The scroll bars sit at the very edge of each column; the content keeps clear of them.
    let pad = |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| {
        egui::Frame::new().inner_margin(egui::Margin { left: 24, right: 26, top: 0, bottom: 0 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    };
    egui::Panel::left("ov_left").exact_size((ui.available_width() * 0.27).clamp(300.0, 340.0)).resizable(false).frame(egui::Frame::new().fill(p.canvas))
        .show(ui, |ui| {
            let r = ui.max_rect();
            ui.painter().line_segment([pos2(r.right(), r.top()), pos2(r.right(), r.bottom())], Stroke::new(1.0, p.hairline));
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| pad(ui, &mut |ui| left(ui, sim, st, &extra)));
        });
    egui::CentralPanel::default().frame(egui::Frame::new().fill(p.canvas)).show(ui, |ui| {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 32, right: 30, top: 0, bottom: 0 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                right(ui, sim, st);
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::antenna_places;

    #[test]
    fn antennas_stand_right_then_at_both_ends_then_evenly_between() {
        assert!(antenna_places(0).is_empty());
        assert_eq!(antenna_places(1), [100.0]);
        assert_eq!(antenna_places(2), [-100.0, 100.0]);
        assert_eq!(antenna_places(3), [-100.0, 0.0, 100.0]);
        let four = antenna_places(4);
        assert_eq!((four[0], four[3]), (-100.0, 100.0));
        assert!(four.windows(2).all(|w| (w[1] - w[0] - 200.0 / 3.0).abs() < 0.01), "{four:?}");
    }
}
