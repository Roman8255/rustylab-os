use crate::icons;
use crate::sim::*;
use crate::theme::pal;
use crate::widgets::{fit, muted, rl, text_width};
use crate::State;
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, Ui};

pub fn show(ui: &mut Ui, sim: &mut Sim, _st: &mut State, tab: usize) {
    if tab == 0 { flow(ui, sim) } else { floorplan(ui, sim) }
}

/// Width of a box unless its texts need more.
const NODE: f32 = 150.0;

fn node(ui: &Ui, c: egui::Pos2, label: &str, sub: &str, kind: icons::Kind) {
    wide_node(ui, c, NODE, label, sub, kind);
}

fn wide_node(ui: &Ui, c: egui::Pos2, width: f32, label: &str, sub: &str, kind: icons::Kind) {
    let p = pal(ui);
    let r = Rect::from_center_size(c, vec2(width, 46.0));
    ui.painter().rect_filled(r, 12.0, p.surface);
    ui.painter().rect_stroke(r, 12.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    icons::device_glyph(ui.painter(), Rect::from_min_size(r.min + vec2(7.0, 7.0), vec2(32.0, 32.0)), kind, ui.visuals().dark_mode);
    ui.painter().text(pos2(r.left() + 46.0, r.top() + 15.0), Align2::LEFT_CENTER, label, FontId::proportional(12.5), p.ink);
    ui.painter().text(pos2(r.left() + 46.0, r.top() + 32.0), Align2::LEFT_CENTER, sub, FontId::proportional(11.0), p.ink3);
}

fn pipe(ui: &Ui, a: egui::Pos2, b: egui::Pos2, t: f64, rate: f32, col: Color32) {
    let p = pal(ui);
    let mid = pos2((a.x + b.x) / 2.0, a.y);
    let pts = [a, mid, pos2(mid.x, b.y), b];
    ui.painter().add(egui::Shape::line(pts.to_vec(), Stroke::new(1.5, p.border)));
    // moving dots: more dots for more traffic
    let n = (1.0 + rate.sqrt() * 0.35).min(6.0) as i32;
    let len = (mid.x - a.x).abs() + (b.y - a.y).abs() + (b.x - mid.x).abs();
    for k in 0..n {
        let f = ((t * 0.35 + k as f64 / n as f64) % 1.0) as f32 * len;
        let l1 = (mid.x - a.x).abs();
        let l2 = (b.y - a.y).abs();
        let pt = if f < l1 { pos2(a.x + f * (mid.x - a.x).signum(), a.y) }
            else if f < l1 + l2 { pos2(mid.x, a.y + (f - l1) * (b.y - a.y).signum()) }
            else { pos2(mid.x + (f - l1 - l2) * (b.x - mid.x).signum(), b.y) };
        ui.painter().circle_filled(pt, 2.6, col);
    }
}

fn flow(ui: &mut Ui, sim: &mut Sim) {
    let p = pal(ui);
    let t = sim.time;
    let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, p.bg);
    let w = rect.width();
    let x0 = rect.left() + 130.0;
    let colw = ((w - 260.0) / 3.0).max(180.0);
    let cy = rect.center().y;
    let inet = pos2(x0, cy);
    let gw = pos2(x0 + colw, cy);
    let (u, d) = sim.wan(t);
    node(ui, inet, "Internet", &fmt_rate(d), icons::Kind::Nas);
    node(ui, gw, "RustyLab gateway", "10.0.0.1 · 6 ports", icons::Kind::Ap);
    pipe(ui, pos2(inet.x + 75.0, cy), pos2(gw.x - 75.0, cy), t, d, p.down);
    let groups = [("Living Room AP", 14usize, icons::Kind::Ap, -150.0), ("Bedroom AP", 7, icons::Kind::Ap, -50.0), ("Studio Mac Studio", 1, icons::Kind::Desktop, 50.0), ("NAS Backup", 1, icons::Kind::Nas, 150.0)];
    for (i, (name, n, kind, dy)) in groups.iter().enumerate() {
        let c = pos2(gw.x + colw, cy + dy);
        node(ui, c, name, &format!("{n} client{}", if *n > 1 { "s" } else { "" }), *kind);
        pipe(ui, pos2(gw.x + 75.0, cy), pos2(c.x - 75.0, c.y), t + i as f64 * 0.3, 8.0 + 20.0 * hash(i as u64 + 4), p.up);
        if *n > 1 {
            for k in 0..3 {
                let leaf = pos2(c.x + colw * 0.85, c.y - 28.0 + k as f32 * 28.0);
                let r = Rect::from_center_size(leaf, vec2(120.0, 22.0));
                ui.painter().rect_filled(r, 11.0, p.surface);
                ui.painter().rect_stroke(r, 11.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                let dv = &sim.devices[(i * 3 + k) % sim.devices.len()];
                ui.painter().text(r.center(), Align2::CENTER_CENTER, dv.name.chars().take(16).collect::<String>(), FontId::proportional(11.0), p.ink2);
                ui.painter().line_segment([pos2(c.x + 75.0, c.y), pos2(r.left(), r.center().y)], Stroke::new(1.0, p.border));
            }
        }
    }
    ui.painter().text(pos2(rect.left() + 20.0, rect.top() + 20.0), Align2::LEFT_CENTER, format!("Up {}    Down {}", fmt_rate(u), fmt_rate(d)), FontId::proportional(13.0), p.ink2);
}

/// The connected router with the devices it gave an address, grouped by the Wi-Fi network they
/// are on. Dots move only on lines whose speed is known: the one to the internet, and those to
/// Wi-Fi groups whose every device was measured.
pub fn real(ui: &mut Ui, sim: &Sim, st: &mut State) {
    let p = pal(ui);
    let Some((_, live)) = &st.rt else { return };
    let empty = crate::connect::Status::default();
    let s = live.status.as_ref().unwrap_or(&empty);
    let (up, down) = live.rate();
    let t = ui.ctx().input(|i| i.time);
    let lan_ip = sim.real.as_ref().and_then(|r| r.snap.leases.as_ref()).is_some();
    let Some(clients) = s.clients.as_ref().filter(|_| lan_ip) else {
        super::body(ui, |ui| muted(ui, "This router does not report its clients."));
        return;
    };
    let mut groups: Vec<(String, Vec<&crate::connect::Client>)> = Vec::new();
    for c in clients {
        match groups.iter_mut().find(|(name, _)| *name == c.link) {
            Some((_, all)) => all.push(c),
            None => groups.push((c.link.clone(), vec![c])),
        }
    }
    groups.sort_by(|a, b| (a.0.is_empty(), &a.0).cmp(&(b.0.is_empty(), &b.0)));
    let snap = sim.real.as_ref().map(|r| &r.snap);
    let fresh = live.error.is_none();
    // (upload, download) of one device now
    let device = |mac: &str| super::router_devices::station(snap, mac).map_or((None, None), |(_, s)| super::router_devices::now(s, fresh));
    let any_rate = clients.iter().any(|c| device(&c.mac) != (None, None));
    egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
        const ROW: f32 = 30.0;
        const SHOWN: usize = 12;
        let height = |n: usize| (n.min(SHOWN + 1) as f32 * ROW).max(60.0) + 16.0;
        let total: f32 = groups.iter().map(|(_, all)| height(all.len())).sum();
        let count = |n: usize| crate::i18n::trf("{} clients", &[&n.to_string()]);
        let label = |ui: &Ui, name: &str| if name.is_empty() { crate::i18n::tr("Wired or unknown") } else { fit(ui, name, 12.5, 150.0) };
        // as wide as the longest text needs, so that no translation leaves its box
        let group_w = groups.iter().map(|(name, all)| text_width(ui, &label(ui, name), 12.5).max(text_width(ui, &count(all.len()), 11.0)) + 58.0).fold(NODE, f32::max).ceil();
        let leaf_w = if any_rate { 410.0 } else { 230.0 };
        let rate = super::router_devices::rate;
        // the two speeds of the line make this box wider than the others
        let speeds = format!("{}  /  {}", crate::i18n::trf("Upload {}", &[&rate(up)]), crate::i18n::trf("Download {}", &[&rate(down)]));
        let inet_w = (text_width(ui, &speeds, 11.0) + 58.0).max(NODE).ceil();
        let inet_x = (inet_w / 2.0 + 12.0).max(100.0);
        let gap = NODE / 2.0 + group_w.max(inet_w) / 2.0 + 24.0;
        let fixed = inet_x + group_w / 2.0 + 40.0 + leaf_w + 16.0;
        let size = vec2(ui.available_width().max(fixed + 2.0 * gap), ui.available_height().max(total + 60.0));
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let colw = ((rect.width() - fixed) / 2.0).max(gap);
        let cy = rect.center().y;
        let (inet, gw) = (pos2(rect.left() + inet_x, cy), pos2(rect.left() + inet_x + colw, cy));
        wide_node(ui, inet, inet_w, &crate::i18n::tr("Internet"), &speeds, icons::Kind::Nas);
        let router = fit(ui, s.model.as_deref().unwrap_or("Router"), 12.5, 96.0);
        node(ui, gw, &router, s.wan_ip.as_deref().unwrap_or("—"), icons::Kind::Ap);
        // a line, with dots only when something is known to flow
        let line = |ui: &Ui, a: egui::Pos2, b: egui::Pos2, mbps: Option<f32>| match mbps.filter(|v| *v > 0.001) {
            Some(v) => pipe(ui, a, b, t, v, p.down),
            None => {
                let mid = (a.x + b.x) / 2.0;
                ui.painter().add(egui::Shape::line(vec![a, pos2(mid, a.y), pos2(mid, b.y), b], Stroke::new(1.5, p.border)));
            }
        };
        line(ui, pos2(inet.x + inet_w / 2.0, cy), pos2(gw.x - NODE / 2.0, cy), down);
        let mut y = cy - total / 2.0;
        for (name, all) in &groups {
            let h = height(all.len());
            let c = pos2(gw.x + colw, y + h / 2.0);
            y += h;
            let kind = if name.is_empty() { icons::Kind::Laptop } else { icons::Kind::Ap };
            // the sum of a group only when each of its devices was measured
            let sum = all.iter().map(|d| device(&d.mac).1).sum::<Option<f32>>();
            line(ui, pos2(gw.x + NODE / 2.0, cy), pos2(c.x - group_w / 2.0, c.y), sum);
            wide_node(ui, c, group_w, &label(ui, name), &count(all.len()), kind);
            let shown = all.len().min(SHOWN);
            let rows = shown + usize::from(all.len() > SHOWN);
            let top = c.y - (rows as f32 - 1.0) * ROW / 2.0;
            for k in 0..rows {
                let r = Rect::from_min_size(pos2(c.x + group_w / 2.0 + 40.0, top + k as f32 * ROW - 12.0), vec2(leaf_w, 24.0));
                ui.painter().line_segment([pos2(c.x + group_w / 2.0, c.y), pos2(r.left(), r.center().y)], Stroke::new(1.0, p.border));
                ui.painter().rect_filled(r, 12.0, p.surface);
                ui.painter().rect_stroke(r, 12.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                let found = all.get(k).filter(|_| k < shown);
                let text = match found {
                    Some(d) if d.name.is_empty() => d.ip.clone(),
                    Some(d) => format!("{}  {}", fit(ui, &d.name, 11.5, 100.0), d.ip),
                    None => format!("+{}", all.len() - shown),
                };
                let measured = found.map(|d| device(&d.mac)).filter(|r| *r != (None, None));
                let (at, anchor) = match measured {
                    Some(_) => (pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER),
                    None => (r.center(), Align2::CENTER_CENTER),
                };
                ui.painter().text(at, anchor, text, FontId::proportional(11.5), p.ink2);
                if let Some((up, down)) = measured {
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(10.0, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
                    child.spacing_mut().item_spacing.x = 8.0;
                    rl(&mut child, format!("↓ {}", rate(down)), 11.5, p.down);
                    rl(&mut child, format!("↑ {}", rate(up)), 11.5, p.up);
                }
            }
        }
    });
}

fn floorplan(ui: &mut Ui, sim: &mut Sim) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, p.bg);
    let area = rect.shrink2(vec2(rect.width() * 0.12, 40.0));
    let rooms = [("Living room", 0.0, 0.0, 0.52, 0.62), ("Kitchen", 0.52, 0.0, 0.48, 0.38), ("Study", 0.52, 0.38, 0.48, 0.62), ("Bedroom", 0.0, 0.62, 0.52, 0.38)];
    for (name, x, y, w, h) in rooms {
        let r = Rect::from_min_size(pos2(area.left() + area.width() * x, area.top() + area.height() * y), vec2(area.width() * w, area.height() * h)).shrink(2.0);
        ui.painter().rect_filled(r, 4.0, p.surface);
        ui.painter().rect_stroke(r, 4.0, Stroke::new(2.0, p.border), egui::StrokeKind::Inside);
        ui.painter().text(r.left_top() + vec2(12.0, 14.0), Align2::LEFT_CENTER, name, FontId::proportional(13.0), p.ink3);
    }
    let ap_pos = [pos2(area.left() + area.width() * 0.26, area.top() + area.height() * 0.32), pos2(area.left() + area.width() * 0.26, area.top() + area.height() * 0.82)];
    for (i, c) in ap_pos.iter().enumerate() {
        for r in [60.0f32, 110.0, 160.0] {
            ui.painter().circle_stroke(*c, r + (sim.time as f32 * 6.0 + i as f32 * 20.0) % 12.0, Stroke::new(1.0, p.blue_soft));
        }
        icons::device_glyph(ui.painter(), Rect::from_center_size(*c, vec2(32.0, 32.0)), icons::Kind::Ap, ui.visuals().dark_mode);
        ui.painter().text(*c + vec2(0.0, 26.0), Align2::CENTER_CENTER, sim.aps[i].name, FontId::proportional(11.5), p.ink2);
    }
    for (i, d) in sim.devices.iter().enumerate().filter(|(_, d)| d.band != Band::Wired) {
        let ap = ap_pos[(d.ap.max(1) - 1).min(1)];
        let ang = hash(d.seed) * std::f32::consts::TAU;
        let dist = 40.0 + (-(d.dbm as f32) - 40.0) * 3.6;
        let pt = ap + vec2(ang.cos() * dist, ang.sin() * dist * 0.7);
        let pt = pos2(pt.x.clamp(rect.left() + 40.0, rect.right() - 40.0), pt.y.clamp(rect.top() + 40.0, rect.bottom() - 40.0));
        ui.painter().circle_filled(pt, 6.0, if d.dbm > -60 { p.ok } else { p.warn });
        if i % 3 == 0 { ui.painter().text(pt + vec2(10.0, 0.0), Align2::LEFT_CENTER, d.name.chars().take(14).collect::<String>(), FontId::proportional(10.5), p.ink3); }
    }
}
