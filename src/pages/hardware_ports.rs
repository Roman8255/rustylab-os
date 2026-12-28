//! The ports tab: the drawn router with its sockets, the table of ports, cooling, what the
//! machine is made of and how busy it is. Drawn from one shape of data, whether the agent, the
//! window app's own reading or the sample home filled it.

use super::{cooling, list, section, trend, two, word, Act, NONE};
use crate::i18n::{tr, trf};
use crate::openwrt::{Hardware, Real};
use crate::sim::{fmt_rate, hash, Sim};
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::{empty_state, table_header};
use crate::State;
use egui::{pos2, vec2, Color32, Rect, Sense, Stroke, Ui};
use serde_json::Value;

const SOCKET: egui::Vec2 = vec2(66.0, 64.0);

/// One port. `up` and `down` are already turned: up is towards the internet.
#[derive(Default)]
pub struct PortRow {
    pub name: String,
    pub wan: bool,
    pub link: Option<bool>,
    pub speed: Option<u64>,
    pub half: bool,
    pub up: Option<f32>,
    pub down: Option<f32>,
    pub up_bytes: Option<u64>,
    pub down_bytes: Option<u64>,
    pub rx_errors: Option<u64>,
    pub tx_errors: Option<u64>,
    pub crc: Option<u64>,
}

/// (upload, download): what the WAN receives is download, what a home port receives is a
/// device's upload.
pub fn turned<T>(rx: T, tx: T, wan: bool) -> (T, T) {
    if wan { (tx, rx) } else { (rx, tx) }
}

impl PortRow {
    fn of(p: &Value) -> PortRow {
        let wan = p["wan"] == true;
        let (up, down) = turned(p["rx_mbps"].as_f64().map(|v| v as f32), p["tx_mbps"].as_f64().map(|v| v as f32), wan);
        let (up_bytes, down_bytes) = turned(p["rx_bytes"].as_u64(), p["tx_bytes"].as_u64(), wan);
        PortRow {
            name: word(p, "name").into(), wan, link: p["carrier"].as_bool(), speed: p["speed_mbps"].as_u64(), half: p["duplex"] == "half", up, down, up_bytes, down_bytes,
            rx_errors: p["rx_errors"].as_u64(), tx_errors: p["tx_errors"].as_u64(), crc: p["rx_crc_errors"].as_u64(),
        }
    }

    /// All errors counted on a port; `None` when none of the counters can be read.
    fn errors(&self) -> Option<u64> {
        [self.rx_errors, self.tx_errors, self.crc].into_iter().flatten().reduce(u64::saturating_add)
    }

    fn speed_text(&self) -> String {
        let Some(mbps) = self.speed else { return NONE.into() };
        let text = if mbps >= 1000 { format!("{} Gbps", mbps as f32 / 1000.0) } else { format!("{mbps} Mbps") };
        if self.half { trf("{}, half duplex", &[&text]) } else { text }
    }

    fn label(&self) -> String {
        let name = self.name.to_uppercase();
        if self.wan && name != "WAN" { format!("{name} (WAN)") } else { name }
    }
}

/// The ports the agent told, or else those of the window app's own reading.
pub fn rows(status: Option<&Value>, hw: Option<&Hardware>) -> Vec<PortRow> {
    let agent: Vec<PortRow> = status.map_or(&[][..], |s| list(s, "ports")).iter().map(PortRow::of).collect();
    if !agent.is_empty() {
        return agent;
    }
    let Some((hw, Ok(own))) = hw.map(|h| (h, &h.ports)) else { return Vec::new() };
    own.iter()
        .map(|p| {
            let wan = hw.wan_port.as_ref() == Some(&p.name);
            let (up, down) = turned(p.rx_mbps, p.tx_mbps, wan);
            let (up_bytes, down_bytes) = turned(p.rx_bytes, p.tx_bytes, wan);
            PortRow { name: p.name.clone(), wan, link: p.link, speed: p.speed.map(|s| u64::from(s.0)), half: p.speed.is_some_and(|s| !s.1), up, down, up_bytes, down_bytes, ..PortRow::default() }
        })
        .collect()
}

/// The middle of socket `i` of a row of `n`: the row is centred as a group.
pub fn socket_x(center: f32, i: usize, n: usize, pitch: f32) -> f32 {
    center + (i as f32 - (n as f32 - 1.0) / 2.0) * pitch
}

/// How many sockets fit side by side.
pub fn per_row(width: f32, gap: f32) -> usize {
    (((width + gap) / (SOCKET.x + gap)) as usize).max(1)
}

/// The drawn router with a socket for every port, centred as a group; a press chooses one.
fn drawing(ui: &mut Ui, st: &mut State, ports: &[PortRow], time: f64) {
    let p = pal(ui);
    let gap = 6.0;
    let width = ui.available_width();
    let inner = (width - 32.0).min(6.0 * SOCKET.x + 5.0 * gap);
    let rows: Vec<&[PortRow]> = ports.chunks(per_row(inner, gap)).collect();
    let widest = rows.first().map_or(0, |r| r.len()) as f32;
    let body_w = (widest * (SOCKET.x + gap) + 60.0).max(300.0).min(width);
    let body_h = 40.0 + rows.len() as f32 * SOCKET.y + 6.0;
    let (area, _) = ui.allocate_exact_size(vec2(width, body_h + 36.0), Sense::hover());
    let body = Rect::from_center_size(pos2(area.center().x, area.top() + 2.0 + body_h / 2.0), vec2(body_w, body_h));
    let painter = ui.painter().clone();
    painter.rect_filled(body.translate(vec2(0.0, 14.0)).shrink2(vec2(10.0, 0.0)), 18.0, Color32::from_black_alpha(if ui.visuals().dark_mode { 70 } else { 22 }));
    painter.rect_filled(body, 12.0, Color32::from_rgb(0x1b, 0x1d, 0x22));
    painter.rect_filled(Rect::from_min_max(body.min, pos2(body.max.x, body.min.y + 34.0)), 12.0, Color32::from_rgb(0x26, 0x29, 0x30));
    let vents = ((body_w - 48.0) / 15.0) as usize + 1;
    for i in 0..vents {
        let x = socket_x(body.center().x, i, vents, 15.0);
        painter.line_segment([pos2(x, body.top() + 8.0), pos2(x, body.top() + 28.0)], Stroke::new(2.0, Color32::from_rgb(0x14, 0x15, 0x18)));
    }
    for (line, row) in rows.iter().enumerate() {
        let top = body.top() + 40.0 + line as f32 * SOCKET.y;
        for (i, port) in row.iter().enumerate() {
            let x = socket_x(body.center().x, i, row.len(), SOCKET.x + gap);
            let r = Rect::from_min_size(pos2(x - SOCKET.x / 2.0, top), SOCKET);
            let chosen = st.hardware.port.as_deref() == Some(port.name.as_str());
            let resp = ui.interact(r, ui.scope_id().with(("socket", &port.name)), Sense::click());
            if chosen || resp.hovered() {
                painter.rect_filled(r, 8.0, Color32::from_white_alpha(if chosen { 20 } else { 10 }));
            }
            let hole = Rect::from_center_size(pos2(x, top + 18.0), vec2(30.0, 22.0));
            painter.rect_filled(hole, 3.0, if chosen { p.blue } else { Color32::from_rgb(0xc9, 0xcd, 0xd6) });
            painter.rect_filled(hole.shrink(4.0), 1.0, Color32::from_rgb(0x2c, 0x2f, 0x36));
            let linked = port.link == Some(true);
            let light = match port.speed {
                _ if !linked => Color32::from_rgb(0x4b, 0x50, 0x5a),
                Some(s) if s >= 2500 => p.blue,
                Some(s) if s < 1000 => p.warn,
                _ => Color32::from_rgb(0x34, 0xd3, 0x99),
            };
            let blink = linked && hash((time * 2.0) as u64 + i as u64) <= 0.35;
            painter.circle_filled(pos2(x, top + 37.0), 2.6, if blink { light.gamma_multiply(0.55) } else { light });
            let name = fit(ui, &port.label(), 11.0, SOCKET.x - 2.0);
            painter.text(pos2(x, top + 51.0), egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(11.0), Color32::from_rgb(0xc9, 0xcd, 0xd6));
            if port.errors().is_some_and(|n| n > 0) {
                painter.circle_filled(pos2(r.right() - 9.0, r.top() + 9.0), 3.0, p.bad);
            }
            // a cable leaves what is plugged in
            if linked && line + 1 == rows.len() {
                let end = pos2(x + (i as f32 - (row.len() as f32 - 1.0) / 2.0) * 4.0, area.bottom() - 4.0);
                painter.line_segment([pos2(x, body.bottom()), end], Stroke::new(1.6, p.ink3.gamma_multiply(0.6)));
            }
            focus_ring(ui, r, 8.0, &resp);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                st.hardware.port = Some(port.name.clone());
            }
        }
    }
}

/// A row of one of the page's tables: `cell` draws column `i`.
pub fn row(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, widths: &[f32], height: f32, chosen: bool, mut cell: impl FnMut(&mut Ui, usize)) -> egui::Response {
    let p = pal(ui);
    let total: f32 = widths.iter().sum::<f32>() + 24.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, height), Sense::hover());
    let resp = ui.interact(rect, ui.scope_id().with(("row", id)), Sense::click());
    if chosen || resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, if chosen { p.selected } else { p.hover });
    }
    let mut x = rect.left() + 12.0;
    for (i, w) in widths.iter().enumerate() {
        let at = Rect::from_min_size(pos2(x, rect.top()), vec2(w - 6.0, height));
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt(("cell", i, resp.id)).max_rect(at).layout(egui::Layout::left_to_right(egui::Align::Center)));
        child.set_clip_rect(at.intersect(ui.clip_rect()));
        child.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        child.spacing_mut().item_spacing.x = 5.0;
        cell(&mut child, i);
        x += w;
    }
    ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, p.hairline));
    focus_ring(ui, rect, 8.0, &resp);
    resp
}

/// Column widths from their weights, filling what is there.
pub fn widths<const N: usize>(ui: &Ui, weights: [f32; N]) -> [f32; N] {
    let all: f32 = weights.iter().sum();
    let room = (ui.available_width() - 24.0).max(100.0);
    weights.map(|w| (room * w / all).floor())
}

pub fn bytes(v: Option<u64>) -> String {
    super::super::router::size(v)
}

/// Upload over download, in the middle of a table row.
pub fn pair(ui: &mut Ui, up: String, down: String) {
    ui.vertical(|ui| {
        ui.add_space(8.0);
        super::super::router_devices::both(ui, up, down);
    });
}

fn speed_of(v: Option<f32>) -> String {
    v.map_or_else(|| NONE.into(), fmt_rate)
}

fn table(ui: &mut Ui, st: &mut State, ports: &[PortRow]) {
    let p = pal(ui);
    section(ui, false, |ui| {
        ui.horizontal(|ui| {
            title(ui, "Physical ports");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                muted(ui, &trf("{} of {} ports up", &[&ports.iter().filter(|x| x.link == Some(true)).count().to_string(), &ports.len().to_string()]));
            });
        });
        ui.add_space(6.0);
        let w = widths(ui, [1.2, 1.7, 1.2, 1.0, 0.6]);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            table_header(ui, &[("Port", w[0]), ("Link speed", w[1]), ("Live rate", w[2]), ("Total", w[3]), ("Errors", w[4])]);
            for port in ports {
                let chosen = st.hardware.port.as_deref() == Some(port.name.as_str());
                let clicked = row(ui, &port.name, &w, 46.0, chosen, |ui, i| match i {
                    0 => {
                        ui.label(raw(port.label(), 13.0, p.ink).strong());
                    }
                    1 => match port.link {
                        Some(true) => {
                            dot(ui, p.ok);
                            ui.label(rt(port.speed_text(), 12.0, p.ink));
                        }
                        Some(false) => {
                            dot(ui, p.offline);
                            ui.label(rt("Nothing connected", 12.0, p.ink3));
                        }
                        None => {
                            ui.label(rt(NONE, 12.0, p.ink3));
                        }
                    },
                    2 => pair(ui, speed_of(port.up), speed_of(port.down)),
                    3 => pair(ui, bytes(port.up_bytes), bytes(port.down_bytes)),
                    _ => {
                        let n = port.errors();
                        ui.label(raw(n.map_or_else(|| NONE.into(), |n| n.to_string()), 13.0, if n.is_some_and(|n| n > 0) { p.warn } else { p.ink3 }));
                    }
                })
                .clicked();
                if clicked {
                    st.hardware.port = Some(port.name.clone());
                }
            }
        });
        ui.add_space(8.0);
        ui.add(egui::Label::new(rt("Upload is what goes towards the internet. Speeds are an average of the last seconds.", 11.0, p.ink3)).wrap());
    });
}

/// The chosen port under the drawing: its counters and, from the agent, its history.
fn inspector(ui: &mut Ui, port: &PortRow, history: Option<Option<&Value>>) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.label(raw(port.label(), 14.0, p.ink).strong());
        match port.link {
            Some(true) => badge(ui, "Connected", p.ok, p.ok_soft),
            Some(false) => badge(ui, "Nothing connected", p.ink2, p.subtle),
            None => {}
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            rl(ui, format!("↓ {}", speed_of(port.down)), 12.5, p.down);
            ui.add_space(6.0);
            rl(ui, format!("↑ {}", speed_of(port.up)), 12.5, p.up);
        });
    });
    let count = |v: Option<u64>| v.map_or_else(|| NONE.to_string(), |n| n.to_string());
    kv(ui, "Negotiated", val(ui, port.speed_text()));
    // the window app's own reading has no error counters
    if port.errors().is_some() {
        kv(ui, "Errors received / sent", raw_val(ui, format!("{} / {}", count(port.rx_errors), count(port.tx_errors))));
        kv(ui, "Checksum errors", raw_val(ui, count(port.crc)));
    }
    if let Some(history) = history {
        ui.add_space(6.0);
        trend(ui, history.filter(|h| h["port"] == port.name.as_str()), port.wan);
    }
}

fn facts(real: &Real) -> Vec<(&'static str, Option<String>)> {
    let s = &real.snap;
    let said = |v: &str| (!v.is_empty()).then(|| v.to_string());
    vec![
        ("Model", said(&s.model)),
        ("System", said(&s.release)),
        ("Host name", said(&s.hostname)),
        ("Uptime", (s.uptime_s > 0).then(|| trf("{}d {}h", &[&(s.uptime_s / 86400).to_string(), &(s.uptime_s / 3600 % 24).to_string()]))),
        ("WAN IPv4", s.wan_ip.clone()),
        ("Storage", s.metrics.disk.filter(|d| d.0 > 0).map(|(all, free)| format!("{:.0}% / {}", all.saturating_sub(free) as f64 / all as f64 * 100.0, bytes(Some(all))))),
    ]
}

fn bar(ui: &mut Ui, label: &str, value: String, frac: f32) {
    let p = pal(ui);
    kv(ui, label, raw_val(ui, value));
    progress(ui, frac.clamp(0.0, 1.0), if frac >= 0.85 { p.warn } else { p.blue }, 6.0);
    ui.add_space(4.0);
}

fn compute(ui: &mut Ui, sim: &Sim, st: &State, status: Option<&Value>) {
    let p = pal(ui);
    let real = sim.real.as_ref().filter(|_| !st.sample);
    section(ui, true, |ui| {
        title(ui, "Compute & sensors");
        ui.add_space(4.0);
        let metrics = real.map(|r| &r.snap.metrics);
        if let Some(cpu) = metrics.and_then(|m| m.cpu).or_else(|| st.sample.then(|| sim.cpu(sim.time))) {
            bar(ui, "CPU", format!("{cpu:.0}%"), cpu / 100.0);
        }
        match real {
            Some(r) if r.snap.mem_total > 0 => {
                bar(ui, "Memory", format!("{:.0}% / {}", r.mem_used_frac() * 100.0, bytes(Some(r.snap.mem_total))), r.mem_used_frac());
                kv(ui, "Load", raw_val(ui, format!("{:.2}", r.snap.load1)));
            }
            _ if st.sample => bar(ui, "Memory", "27% / 16.0 GB".into(), 0.27),
            _ => {}
        }
        let agent = status.map(|s| &s["conntrack"]);
        let tracked = agent.and_then(|c| Some((c["count"].as_u64()?, c["max"].as_u64()?))).or_else(|| metrics.and_then(|m| m.connections));
        kv(ui, "Tracked connections", raw_val(ui, tracked.map_or_else(|| format!("{NONE} / {NONE}"), |(n, max)| format!("{n} / {max}"))));
        if let Some(cores) = status.and_then(|s| s["cpu"]["cores"].as_u64()) {
            kv(ui, "Processor cores", raw_val(ui, cores.to_string()));
        }
        // the agent's sensors are listed below, with their names
        let listed = status.is_some_and(|s| !list(s, "temperatures").is_empty());
        if let Some(t) = real.and_then(|r| r.snap.temp_c).filter(|_| !listed) {
            kv(ui, "Temperature", raw_val(ui, format!("{t:.0}°C")));
        }
        let Some(status) = status else { return };
        let temps = list(status, "temperatures");
        ui.add_space(6.0);
        hline(ui);
        ui.add_space(8.0);
        if temps.is_empty() {
            return muted(ui, "This machine reports no temperatures.");
        }
        let columns = ((ui.available_width() / 150.0) as usize).clamp(1, 3);
        for line in temps.chunks(columns) {
            ui.columns(columns, |cols| {
                for (ui, t) in cols.iter_mut().zip(line) {
                    let name = [word(t, "chip"), word(t, "label")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
                    let celsius = t["celsius"].as_f64();
                    ui.add(egui::Label::new(raw(name, 11.0, p.ink3)).truncate());
                    let color = match celsius {
                        Some(c) if c >= 75.0 => p.bad,
                        Some(c) if c >= 65.0 => p.warn,
                        Some(_) => p.ok,
                        None => p.ink3,
                    };
                    ui.label(raw(celsius.map_or_else(|| NONE.into(), |c| format!("{c:.0}°C")), 16.0, color).strong());
                }
            });
            ui.add_space(4.0);
        }
    });
}

fn platform(ui: &mut Ui, sim: &Sim, st: &State, ports: usize) {
    section(ui, true, |ui| {
        title(ui, "Platform & interfaces");
        ui.add_space(4.0);
        if st.sample {
            kv(ui, "Processor", val(ui, "4-core low-power x86, 3.6 GHz boost"));
            kv(ui, "Memory", val(ui, "16 GB DDR5 · 27% used"));
            kv(ui, "Storage", val(ui, "NVMe 1 TB · SATA 2 TB"));
            kv(ui, "Network", val(ui, "6 × 2.5 GbE"));
            return;
        }
        let Some(real) = &sim.real else { return muted(ui, "Waiting for the first reading…") };
        for (label, value) in facts(real) {
            match value {
                Some(v) => kv(ui, label, raw_val(ui, v)),
                None => kv(ui, label, val(ui, "not reported")),
            }
        }
        if ports > 0 {
            kv(ui, "Network ports", raw_val(ui, ports.to_string()));
        }
    });
}

/// The figures under the drawing, only those that are known.
fn counts(ui: &mut Ui, sim: &Sim, st: &State, ports: &[PortRow], hw: Option<&Hardware>) {
    let up = ports.iter().filter(|x| x.link == Some(true)).count();
    let mut all = vec![(format!("{up}/{}", ports.len()), "ports")];
    if let Some(leases) = sim.real.as_ref().filter(|_| !st.sample).and_then(|r| r.snap.leases.as_ref()) {
        all.push((leases.len().to_string(), "clients"));
    }
    if st.sample {
        all.push((sim.clients_online().to_string(), "clients"));
    }
    if let Some(Ok(radios)) = hw.map(|h| &h.radios) {
        let stations: usize = radios.iter().flat_map(|r| &r.networks).filter(|n| n.mode != "sta").filter_map(|n| n.stations.as_ref().ok()).map(Vec::len).sum();
        all.push((stations.to_string(), "Wi-Fi"));
    }
    super::super::overview::mini_stats(ui, &all);
}

/// What the tab is drawn from. `status` comes from the agent (or the sample home), `history`
/// is `None` where nobody keeps one.
pub struct Tab<'a> {
    pub status: Option<&'a Value>,
    pub history: Option<Option<&'a Value>>,
    /// Why there are no ports, when there are none.
    pub missing: &'a str,
}

pub fn show(ui: &mut Ui, sim: &Sim, st: &mut State, tab: Tab, act: &mut Option<Act>) {
    let p = pal(ui);
    let hw = sim.real.as_ref().filter(|_| !st.sample).and_then(|r| r.snap.hw.as_ref());
    let ports = rows(tab.status, hw);
    if !ports.is_empty() && !ports.iter().any(|x| st.hardware.port.as_ref() == Some(&x.name)) {
        // the port with something plugged in is the one to show first
        st.hardware.port = ports.iter().find(|x| x.link == Some(true)).or(ports.first()).map(|x| x.name.clone());
    }
    two(
        ui,
        st,
        |ui, st| {
            section(ui, false, |ui| {
                title(ui, "Front panel");
                if let Some(real) = sim.real.as_ref().filter(|_| !st.sample) {
                    ui.add(egui::Label::new(raw(format!("{}  {}", real.snap.model, real.snap.release).trim(), 11.0, p.ink3)).truncate());
                }
                ui.add_space(8.0);
                if ports.is_empty() {
                    empty_state(ui, crate::icons::Icon::Cpu, &tr(tab.missing), None);
                    return;
                }
                drawing(ui, st, &ports, sim.time);
                counts(ui, sim, st, &ports, hw);
                if let Some(port) = ports.iter().find(|x| st.hardware.port.as_ref() == Some(&x.name)) {
                    ui.add_space(12.0);
                    hline(ui);
                    ui.add_space(10.0);
                    inspector(ui, port, tab.history);
                }
            });
        },
        |ui, st| {
            if !ports.is_empty() {
                table(ui, st, &ports);
                ui.add_space(14.0);
            }
            match tab.status {
                Some(s) => cooling(ui, st, s, sim, act),
                None => platform(ui, sim, st, ports.len()),
            }
        },
    );
    ui.add_space(14.0);
    if tab.status.is_some() {
        two(ui, st, |ui, st| compute(ui, sim, st, tab.status), |ui, st| platform(ui, sim, st, ports.len()));
    } else {
        compute(ui, sim, st, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_ports_are_centred_as_a_group() {
        let row = |n| (0..n).map(|i| socket_x(100.0, i, n, 74.0)).collect::<Vec<_>>();
        assert_eq!(row(1), [100.0]);
        assert_eq!(row(2), [63.0, 137.0]);
        assert_eq!(row(3), [26.0, 100.0, 174.0]);
        // six ports where five fit: a full row and one in the middle below
        assert_eq!((per_row(5.0 * 66.0 + 4.0 * 8.0, 8.0), per_row(10.0, 8.0)), (5, 1));
    }

    #[test]
    fn a_port_is_turned_towards_the_internet() {
        let wan = PortRow::of(&json!({"name": "eth0", "wan": true, "rx_mbps": 2.0, "tx_mbps": 1.0}));
        assert_eq!((wan.up, wan.down, wan.label()), (Some(1.0), Some(2.0), "ETH0 (WAN)".into()));
        let lan = PortRow::of(&json!({"name": "lan1", "speed_mbps": 100, "duplex": "half"}));
        assert_eq!((lan.up, lan.errors(), lan.speed_text()), (None, None, "100 Mbps, half duplex".into()));
    }
}
