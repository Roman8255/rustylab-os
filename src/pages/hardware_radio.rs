//! The radios tab: figures, the radios and their networks, the spectrum of what was heard, how
//! good the clients' signal is, and the clients. The agent tells about the radios and the
//! neighbours, the router's own list about the networks and their clients.

use super::ports::{bytes, pair, row, widths};
use super::{list, section, two, whole, word, Act, NONE};
use crate::i18n::{tr, trf};
use crate::icons::Icon;
use crate::openwrt::{Missing, WifiNetwork};
use crate::pages::kit;
use crate::sim::{fmt_rate, Band, Sim};
use crate::theme::pal;
use crate::widgets::*;
use crate::widgets_controls::{empty_state, table_header};
use crate::State;
use egui::{pos2, vec2, Align, Color32, Layout, Rect, Sense, Stroke, Ui};
use serde_json::Value;

/// Below this a client is weak.
const WEAK: i32 = -65;
const NEEDS_IWINFO: &str = "Connected devices and their signal need the package rpcd-mod-iwinfo on the router.";

#[derive(Default)]
struct Radio {
    name: String,
    band: Option<String>,
    up: Option<bool>,
    channel: Option<String>,
    width: Option<String>,
    txpower: Option<i64>,
    noise: Option<i64>,
    bitrate: Option<f64>,
    /// `None` while it was not scanned.
    neighbours: Option<Vec<Value>>,
    networks: Vec<WifiNetwork>,
    /// Whether the list of networks was read, so that an empty one means there are none.
    listed: bool,
}

impl Radio {
    fn of(r: &Value) -> Radio {
        Radio {
            name: word(r, "name").into(), band: r["band"].as_str().map(String::from), up: None, channel: r["channel"].as_u64().map(|c| c.to_string()),
            width: r["width"].as_str().map(String::from), txpower: r["txpower_dbm"].as_i64(), noise: r["noise_dbm"].as_i64(), bitrate: r["bitrate_mbps"].as_f64(),
            neighbours: r["neighbours"].as_array().cloned(), networks: Vec::new(), listed: false,
        }
    }

    fn band(&self) -> &str {
        self.band.as_deref().unwrap_or(&self.name)
    }

    /// Networks on the radio's own channel; `None` while it was not scanned.
    fn same_channel(&self) -> Option<usize> {
        let channel: u64 = self.channel.as_ref()?.parse().ok()?;
        Some(self.neighbours.as_ref()?.iter().filter(|n| n["channel"].as_u64() == Some(channel)).count())
    }

    fn channel_text(&self) -> String {
        let channel = match self.channel.as_deref() {
            Some("auto") => trf("Channel {}", &[&tr("automatic")]),
            Some(c) => trf("Channel {}", &[c]),
            None => NONE.into(),
        };
        match &self.width {
            Some(w) => format!("{channel} / {w}"),
            None => channel,
        }
    }
}

/// A device on a radio. Directions are the device's own: up is what it sends.
struct Client {
    name: String,
    address: String,
    network: String,
    radio: String,
    band: String,
    signal: Option<i32>,
    link: (Option<f32>, Option<f32>),
    now: (Option<f32>, Option<f32>),
    total: (Option<u64>, Option<u64>),
    /// The other end of a Wi-Fi uplink, which is no client.
    uplink: bool,
}

fn radios(sim: &Sim, st: &State, answer: Option<&Value>) -> Vec<Radio> {
    let mut all: Vec<Radio> = answer.filter(|v| v["available"] == true).map_or(&[][..], |v| list(v, "radios")).iter().map(Radio::of).collect();
    let own = sim.real.as_ref().filter(|_| !st.sample).and_then(|r| r.snap.hw.as_ref()).and_then(|h| h.radios.as_ref().ok());
    for r in own.into_iter().flatten() {
        let at = all.iter().position(|a| a.name == r.name).unwrap_or_else(|| {
            all.push(Radio { name: r.name.clone(), ..Radio::default() });
            all.len() - 1
        });
        let to = &mut all[at];
        to.up = r.up;
        to.listed = true;
        to.band = to.band.take().or(r.band.map(String::from));
        to.channel = to.channel.take().or_else(|| r.channel.clone());
        to.width = to.width.take().or_else(|| r.width_mhz.map(|w| format!("{w} MHz")));
        to.noise = to.noise.or_else(|| r.networks.iter().find_map(|n| n.noise).map(i64::from));
        to.networks = r.networks.clone();
    }
    all
}

fn clients(sim: &Sim, st: &State, radios: &[Radio]) -> Vec<Client> {
    if st.sample {
        return sim
            .devices
            .iter()
            .filter(|d| d.band != Band::Wired)
            .map(|d| Client {
                name: d.name.into(), address: d.ip.into(), network: sim.aps.get(d.ap.wrapping_sub(1)).map_or_else(String::new, |a| a.name.into()), radio: String::new(), band: d.band.label().into(),
                signal: Some(d.dbm), link: (None, None), now: (Some(d.up), Some(d.down)), total: (None, None), uplink: false,
            })
            .collect();
    }
    let real = sim.real.as_ref();
    let fresh = st.rt.as_ref().is_none_or(|(_, live)| live.error.is_none());
    let mut all = Vec::new();
    for r in radios {
        for n in &r.networks {
            let uplink = n.mode == "sta";
            // what the router receives is the device's upload, but its own download from an uplink
            let turn = |a, b| if uplink { (b, a) } else { (a, b) };
            for s in n.stations.iter().flatten() {
                let lease = real.and_then(|r| r.snap.leases.iter().flatten().find(|l| l.mac.eq_ignore_ascii_case(&s.mac)));
                let (rx, tx) = super::super::router_devices::now(s, fresh);
                all.push(Client {
                    name: lease.map_or_else(|| NONE.into(), |l| l.hostname.clone()), address: s.mac.clone(), network: if n.ssid.is_empty() { n.device.clone() } else { n.ssid.clone() },
                    radio: r.name.clone(), band: r.band().into(), signal: s.signal, link: turn(s.rx_link, s.tx_link), now: turn(rx, tx),
                    total: if uplink { (s.tx_bytes, s.rx_bytes) } else { (s.rx_bytes, s.tx_bytes) }, uplink,
                });
            }
        }
    }
    all
}

pub fn show(ui: &mut Ui, sim: &Sim, st: &mut State, answer: Option<&Value>, act: &mut Option<Act>) {
    let radios = radios(sim, st, answer);
    if radios.is_empty() {
        return nothing(ui, sim, st, answer);
    }
    let clients = clients(sim, st, &radios);
    tiles(ui, &radios, &clients);
    ui.add_space(8.0);
    table(ui, &radios, answer, act);
    let heard = radios.iter().any(|r| r.neighbours.is_some());
    ui.add_space(14.0);
    if answer.is_some_and(|v| v["available"] == true) {
        two(ui, st, |ui, st| spectrum_card(ui, st, &radios, heard), |ui, _| health(ui, &clients));
    } else {
        health(ui, &clients);
    }
    if !clients.is_empty() {
        ui.add_space(14.0);
        client_table(ui, st, &clients);
    }
    if st.sample {
        ui.add_space(14.0);
        super::sample::access_points(ui, sim);
    }
}

/// No radio at all: what is missing, and what the router does tell.
fn nothing(ui: &mut Ui, sim: &Sim, st: &State, answer: Option<&Value>) {
    let real = sim.real.as_ref().filter(|_| !st.sample);
    let own = real.and_then(|r| r.snap.hw.as_ref()).map(|h| &h.radios);
    let why = match (own, answer) {
        (Some(Err(m @ Missing::Denied)), _) => super::super::router_hw::why(*m, ""),
        (_, Some(v)) if v["available"] != true => word(v, "reason"),
        (Some(Err(m)), _) => super::super::router_hw::why(*m, "This router has no Wi-Fi."),
        (Some(Ok(_)), _) | (_, Some(_)) => "This router has no Wi-Fi.",
        (None, None) if st.agent.is_on() => return muted(ui, "Loading…"),
        (None, None) => "Ports and Wi-Fi are not being reported right now.",
    };
    let mut facts = Vec::new();
    if let Some(r) = real {
        for (label, value) in [("Model", &r.snap.model), ("System", &r.snap.release)] {
            if !value.is_empty() {
                facts.push((label, value.clone()));
            }
        }
    }
    kit::unavailable(ui, Icon::Wifi, "No Wi-Fi to show", why, &facts);
}

fn tiles(ui: &mut Ui, radios: &[Radio], clients: &[Client]) {
    let mut all: Vec<(String, String, String)> = radios
        .iter()
        .map(|r| {
            let value = r.channel.as_ref().map_or_else(|| NONE.into(), |c| if c == "auto" { tr("automatic") } else { format!("CH {c}") });
            let noise = r.noise.map(|n| trf("Noise {} dBm", &[&n.to_string()]));
            (trf("{} channel", &[r.band()]), value, [noise, r.width.clone()].into_iter().flatten().collect::<Vec<_>>().join(" / "))
        })
        .collect();
    let joined: Vec<&Client> = clients.iter().filter(|c| !c.uplink).collect();
    let known = joined.iter().filter(|c| c.signal.is_some()).count();
    // where the router cannot list the clients there is no figure to give
    let listed = radios.iter().flat_map(|r| &r.networks).any(|n| n.stations.is_ok()) || !clients.is_empty();
    if listed {
        all.push((tr("Wi-Fi clients"), joined.len().to_string(), trf("{} with a signal reading", &[&known.to_string()])));
    }
    if known > 0 {
        all.push((tr("Weak clients"), joined.iter().filter(|c| c.signal.is_some_and(|s| s < WEAK)).count().to_string(), trf("Below {} dBm", &[&WEAK.to_string()])));
    }
    let tiles: Vec<(&str, String, String)> = all.iter().map(|(a, b, c)| (a.as_str(), b.clone(), c.clone())).collect();
    kit::stat_tiles(ui, &tiles);
}

fn table(ui: &mut Ui, radios: &[Radio], answer: Option<&Value>, act: &mut Option<Act>) {
    let p = pal(ui);
    let agent = answer.filter(|v| v["available"] == true);
    let note = match agent.map(|v| v["scanned_s"].as_u64()) {
        Some(Some(s)) => trf("Scanned {}", &[&ago(s)]),
        Some(None) => tr("Not scanned yet. A scan interrupts Wi-Fi for a moment."),
        None => String::new(),
    };
    kit::section_head(ui, "Radios & channels", &note, |ui| {
        if let Some(v) = agent {
            if v["scanning"] == true {
                muted(ui, "Scanning…");
            } else if button(ui, "Scan again", false).clicked() {
                *act = Some(Act::Scan);
            }
        }
    });
    section(ui, false, |ui| {
        let w = widths(ui, [2.2, 0.8, 1.5, 0.9, 0.9, 1.0, 1.0, 1.0]);
        ui.spacing_mut().item_spacing.y = 0.0;
        table_header(ui, &[("Network", w[0]), ("Band", w[1]), ("Channel / width", w[2]), ("TX power", w[3]), ("Noise", w[4]), ("Link rate", w[5]), ("Same channel", w[6]), ("Rating", w[7])]);
        for r in radios {
            let networks: Vec<Option<&WifiNetwork>> = if r.networks.is_empty() { vec![None] } else { r.networks.iter().map(Some).collect() };
            for (i, n) in networks.into_iter().enumerate() {
                row(ui, (&r.name, i), &w, 46.0, false, |ui, column| match column {
                    0 => {
                        let name = n.map(|n| if n.ssid.is_empty() { n.device.as_str() } else { n.ssid.as_str() }).filter(|s| !s.is_empty()).unwrap_or(&r.name);
                        let under = match n {
                            Some(n) if n.device.is_empty() => format!("{} · {}", r.name, tr("off")),
                            Some(n) => match (&n.stations, n.mode == "sta") {
                                (Ok(list), false) => format!("{} · {}", r.name, trf("{} clients", &[&list.len().to_string()])),
                                (_, true) => format!("{} · {}", r.name, tr("uplink")),
                                _ => r.name.clone(),
                            },
                            None => String::new(),
                        };
                        // a network may be called like a text of the app, so it is not translated
                        let name = egui::Label::new(raw(name, 13.0, p.ink).strong()).truncate();
                        if under.is_empty() {
                            ui.add(name);
                        } else {
                            ui.vertical(|ui| {
                                ui.add_space(7.0);
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.add(name);
                                ui.add(egui::Label::new(raw(under, 11.0, p.ink3)).truncate());
                            });
                        }
                    }
                    1 => {
                        ui.label(raw(r.band(), 12.0, p.ink));
                    }
                    2 => {
                        ui.label(raw(r.channel_text(), 12.0, p.ink));
                    }
                    3 => {
                        ui.label(raw(r.txpower.map_or_else(|| NONE.into(), |v| format!("{v} dBm")), 12.0, p.ink));
                    }
                    4 => {
                        ui.label(raw(r.noise.map_or_else(|| NONE.into(), |v| format!("{v} dBm")), 12.0, p.ink));
                    }
                    5 => {
                        ui.label(raw(r.bitrate.map_or_else(|| NONE.into(), |v| fmt_rate(v as f32)), 12.0, p.ink));
                    }
                    6 => {
                        ui.label(raw(r.same_channel().map_or_else(|| NONE.into(), |v| v.to_string()), 12.0, p.ink));
                    }
                    // in a row of its own, or the badge grows to the height of the cell
                    _ => {
                        ui.horizontal(|ui| match (r.up, r.same_channel()) {
                            (Some(false), _) => badge(ui, "Off", p.ink2, p.subtle),
                            (_, Some(0)) => badge(ui, "Clear", p.ok, p.ok_soft),
                            (_, Some(_)) => badge(ui, "Shared", p.warn, p.subtle),
                            (Some(true), None) => badge(ui, "Online", p.ok, p.ok_soft),
                            (None, None) => {
                                ui.label(rt("Not scanned", 11.0, p.ink3));
                            }
                        });
                    }
                });
            }
        }
        ui.spacing_mut().item_spacing.y = 6.0;
        notes(ui, radios);
    });
}

/// What the table cannot say in a column.
fn notes(ui: &mut Ui, radios: &[Radio]) {
    let p = pal(ui);
    let mut said: Vec<String> = Vec::new();
    for r in radios {
        if r.listed && r.networks.is_empty() {
            said.push(format!("{}: {}", r.name, tr("No network is set up on this radio.")));
        }
        for n in &r.networks {
            if n.device.is_empty() {
                said.push(format!("{}: {}", r.name, tr("This network is off.")));
                continue;
            }
            if n.mode == "sta" {
                said.push(format!("{}: {}", r.name, tr("This radio is a client of that network.")));
            }
            if let Err(m) = &n.stations {
                let why = tr(super::super::router_hw::why(*m, NEEDS_IWINFO));
                if !said.contains(&why) {
                    said.push(why);
                }
            }
        }
    }
    for text in said {
        ui.add(egui::Label::new(raw(text, 12.0, p.ink3)).wrap());
    }
}

fn spectrum_card(ui: &mut Ui, st: &mut State, radios: &[Radio], heard: bool) {
    let p = pal(ui);
    section(ui, true, |ui| {
        let scanned: Vec<&Radio> = radios.iter().filter(|r| r.neighbours.is_some()).collect();
        st.hardware.band = st.hardware.band.min(scanned.len().saturating_sub(1));
        ui.horizontal(|ui| {
            title(ui, "Spectrum & channels");
            if scanned.len() > 1 {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let names: Vec<&str> = scanned.iter().map(|r| r.band()).collect();
                    seg_raw(ui, &mut st.hardware.band, &names);
                });
            }
        });
        if !heard {
            empty_state(ui, Icon::Wifi, "Press Scan again to see the networks around.", None);
            return;
        }
        let Some(r) = scanned.get(st.hardware.band) else { return };
        let neighbours = r.neighbours.as_deref().unwrap_or_default();
        ui.add_space(8.0);
        spectrum(ui, r, neighbours);
        ui.add_space(8.0);
        if neighbours.is_empty() {
            return muted(ui, "No other networks were heard.");
        }
        let mut sorted: Vec<&Value> = neighbours.iter().collect();
        sorted.sort_by_key(|n| -n["signal_dbm"].as_i64().unwrap_or(-200));
        let w = widths(ui, [1.4, 1.6, 0.8, 0.9]);
        ui.spacing_mut().item_spacing.y = 0.0;
        table_header(ui, &[("Name", w[0]), ("BSSID", w[1]), ("Channel", w[2]), ("Signal", w[3])]);
        for (i, n) in sorted.into_iter().take(12).enumerate() {
            row(ui, ("neighbour", i), &w, 28.0, false, |ui, column| {
                let (text, color) = match column {
                    0 => (Some(word(n, "ssid")).filter(|s| !s.is_empty()).unwrap_or(NONE).to_string(), p.ink),
                    1 => (word(n, "bssid").to_string(), p.ink2),
                    2 => (whole(&n["channel"], ""), p.ink2),
                    _ => (whole(&n["signal_dbm"], "dBm"), p.ink2),
                };
                ui.label(raw(text, 12.0, color));
            });
        }
    });
}

/// The networks heard, each a hill over its channel, as high as it is loud.
fn spectrum(ui: &mut Ui, r: &Radio, neighbours: &[Value]) {
    let p = pal(ui);
    let own: Option<u64> = r.channel.as_ref().and_then(|c| c.parse().ok());
    let channels = neighbours.iter().filter_map(|n| n["channel"].as_u64()).chain(own);
    let (lo, hi) = channels.fold((u64::MAX, 0), |(lo, hi), c| (lo.min(c), hi.max(c)));
    if lo > hi {
        return;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 160.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let (lo, hi) = (lo as f32 - 4.0, hi as f32 + 4.0);
    let plot = Rect::from_min_max(rect.min + vec2(32.0, 14.0), rect.max - vec2(4.0, 16.0));
    let x = |c: f32| plot.left() + (c - lo) / (hi - lo) * plot.width();
    let y = |dbm: f32| plot.bottom() - ((dbm + 100.0) / 70.0).clamp(0.0, 1.0) * plot.height();
    let font = egui::FontId::proportional(10.5);
    for level in [-30.0, -55.0, -75.0, -95.0] {
        painter.extend(egui::Shape::dashed_line(&[pos2(plot.left(), y(level)), pos2(plot.right(), y(level))], Stroke::new(1.0, p.hairline), 2.0, 4.0));
        painter.text(pos2(plot.left() - 6.0, y(level)), egui::Align2::RIGHT_CENTER, format!("{level}"), font.clone(), p.ink3);
    }
    if let Some(noise) = r.noise {
        painter.extend(egui::Shape::dashed_line(&[pos2(plot.left(), y(noise as f32)), pos2(plot.right(), y(noise as f32))], Stroke::new(1.0, p.ok), 4.0, 4.0));
    }
    let hill = |channel: f32, dbm: f32, color: Color32, width: f32| {
        let top = y(dbm).min(plot.bottom() - 3.0);
        let points = vec![pos2(x(channel - 2.0), plot.bottom()), pos2(x(channel - 1.0), top), pos2(x(channel + 1.0), top), pos2(x(channel + 2.0), plot.bottom())];
        painter.add(egui::Shape::convex_polygon(points.clone(), color.gamma_multiply(0.10), Stroke::NONE));
        painter.add(egui::Shape::line(points, Stroke::new(width, color)));
    };
    for n in neighbours {
        if let (Some(c), Some(dbm)) = (n["channel"].as_u64(), n["signal_dbm"].as_f64()) {
            hill(c as f32, dbm as f32, p.ink3, 1.0);
        }
    }
    if let Some(c) = own {
        // ours has no signal of its own: its band is marked, with no height to read off
        let band = Rect::from_min_max(pos2(x(c as f32 - 2.0), plot.top()), pos2(x(c as f32 + 2.0), plot.bottom()));
        painter.rect_filled(band, 0.0, p.blue.gamma_multiply(0.12));
        painter.line_segment([band.left_bottom(), band.right_bottom()], Stroke::new(3.0, p.blue));
        painter.text(pos2(x(c as f32), plot.top() - 7.0), egui::Align2::CENTER_CENTER, trf("Channel {}", &[&c.to_string()]), font.clone(), p.blue);
    }
    let mut marked: Vec<u64> = neighbours.iter().filter_map(|n| n["channel"].as_u64()).chain(own).collect();
    marked.sort_unstable();
    marked.dedup();
    let mut last = f32::MIN;
    for c in marked {
        if x(c as f32) - last > 24.0 {
            last = x(c as f32);
            painter.text(pos2(last, plot.bottom() + 9.0), egui::Align2::CENTER_CENTER, c.to_string(), font.clone(), p.ink3);
        }
    }
}

/// How the clients' signal is spread, and who is weak.
fn health(ui: &mut Ui, clients: &[Client]) {
    let p = pal(ui);
    section(ui, true, |ui| {
        let joined: Vec<(&Client, i32)> = clients.iter().filter(|c| !c.uplink).filter_map(|c| Some((c, c.signal?))).collect();
        let mut weak: Vec<&(&Client, i32)> = joined.iter().filter(|(_, s)| *s < WEAK).collect();
        weak.sort_by_key(|(_, s)| *s);
        ui.horizontal(|ui| {
            title(ui, "Wireless health");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !joined.is_empty() {
                    let (text, color) = if weak.is_empty() { ("Good", p.ok) } else { ("Needs attention", p.warn) };
                    ui.label(rt(text, 12.0, color).strong());
                }
            });
        });
        if joined.is_empty() {
            empty_state(ui, Icon::Wifi, "No Wi-Fi client reports a signal.", None);
            return;
        }
        ui.add_space(6.0);
        muted(ui, "Signal distribution");
        let steps = [("Excellent", p.ok, -50, 0), ("Very good", p.ok.gamma_multiply(0.6), WEAK, -50), ("Fair", p.warn, -75, WEAK), ("Poor", p.bad, i32::MIN, -75)];
        let counted = steps.map(|(_, _, from, to)| joined.iter().filter(|(_, s)| *s >= from && (*s < to || to == 0)).count());
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
        let mut at = bar.left();
        for ((_, color, ..), n) in steps.iter().zip(counted) {
            let width = bar.width() * n as f32 / joined.len() as f32;
            ui.painter().rect_filled(Rect::from_min_size(pos2(at, bar.top()), vec2(width, bar.height())), 2.0, *color);
            at += width;
        }
        ui.horizontal_wrapped(|ui| {
            for ((name, color, ..), n) in steps.iter().zip(counted) {
                if n > 0 {
                    dot(ui, *color);
                    ui.label(raw(format!("{} {n}", tr(name)), 11.0, p.ink2));
                    ui.add_space(8.0);
                }
            }
        });
        ui.add_space(6.0);
        hline(ui);
        ui.add_space(6.0);
        muted(ui, &trf("Weak clients (below {} dBm)", &[&WEAK.to_string()]));
        if weak.is_empty() {
            return muted(ui, "No client is weak.");
        }
        for (c, signal) in weak.into_iter().take(8) {
            ui.horizontal(|ui| {
                ui.label(raw(if c.name == NONE { &c.address } else { &c.name }, 13.0, p.ink));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(raw(format!("{signal} dBm"), 12.0, p.warn)));
            });
        }
    });
}

fn client_table(ui: &mut Ui, st: &mut State, clients: &[Client]) {
    let p = pal(ui);
    let mut bands: Vec<&str> = clients.iter().map(|c| c.band.as_str()).collect();
    // the faster band first, others after them
    bands.sort_unstable_by_key(|b| (["6 GHz", "5 GHz", "2.4 GHz"].iter().position(|x| x == b).unwrap_or(3), *b));
    bands.dedup();
    let weak = |c: &&Client| !c.uplink && c.signal.is_some_and(|s| s < WEAK);
    let joined = || clients.iter().filter(|c| !c.uplink);
    let mut names = vec![trf("All {}", &[&joined().count().to_string()])];
    names.extend(bands.iter().map(|b| format!("{b} · {}", joined().filter(|c| c.band == *b).count())));
    names.push(trf("Weak {}", &[&clients.iter().filter(weak).count().to_string()]));
    st.hardware.filter = st.hardware.filter.min(names.len() - 1);
    hline(ui);
    ui.add_space(8.0);
    kit::section_head(ui, "Wireless client signal", "", |ui| {
        seg_raw(ui, &mut st.hardware.filter, &names.iter().map(String::as_str).collect::<Vec<_>>());
    });
    let filter = st.hardware.filter;
    let shown: Vec<&Client> = clients.iter().filter(|c| filter == 0 || (filter <= bands.len() && c.band == bands[filter - 1]) || (filter > bands.len() && weak(c))).collect();
    // columns nobody can fill are left out
    let linked = clients.iter().any(|c| c.link.0.or(c.link.1).is_some());
    let live = clients.iter().any(|c| c.now.0.or(c.now.1).is_some());
    let total = clients.iter().any(|c| c.total.0.or(c.total.1).is_some());
    section(ui, false, |ui| {
        let columns: Vec<(&str, f32, usize)> = [("Client", 2.0, true), ("Network", 1.6, true), ("Band", 0.8, true), ("Link rate", 1.2, linked), ("Signal", 1.0, true), ("Live rate", 1.2, live), ("Since it joined", 1.2, total)]
            .into_iter()
            .enumerate()
            .filter(|(_, c)| c.2)
            .map(|(i, c)| (c.0, c.1, i))
            .collect();
        let all: f32 = columns.iter().map(|c| c.1).sum();
        let room = (ui.available_width() - 24.0).max(100.0);
        let w: Vec<f32> = columns.iter().map(|c| (room * c.1 / all).floor()).collect();
        ui.spacing_mut().item_spacing.y = 0.0;
        table_header(ui, &columns.iter().zip(&w).map(|(c, w)| (c.0, *w)).collect::<Vec<_>>());
        for (i, c) in shown.into_iter().enumerate() {
            row(ui, ("client", i), &w, 46.0, false, |ui, column| {
                use super::super::router_devices::rate;
                let two_lines = |ui: &mut Ui, top: &str, under: &str| {
                    if under.is_empty() {
                        ui.add(egui::Label::new(raw(top, 13.0, p.ink)).truncate());
                        return;
                    }
                    ui.vertical(|ui| {
                        ui.add_space(7.0);
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.add(egui::Label::new(raw(top, 13.0, p.ink)).truncate());
                        ui.add(egui::Label::new(raw(under, 11.0, p.ink3)).truncate());
                    });
                };
                match columns[column].2 {
                    0 => two_lines(ui, &c.name, &c.address),
                    1 if c.uplink => two_lines(ui, &c.network, &format!("{} · {}", c.radio, tr("uplink"))),
                    1 => two_lines(ui, &c.network, &c.radio),
                    2 => {
                        ui.label(raw(&c.band, 12.0, p.ink2));
                    }
                    3 => pair(ui, rate(c.link.0), rate(c.link.1)),
                    4 => match c.signal {
                        Some(dbm) => {
                            dot(ui, if dbm >= WEAK { p.ok } else if dbm >= -75 { p.warn } else { p.bad });
                            ui.label(rt(format!("{dbm} dBm"), 12.0, p.ink));
                        }
                        None => {
                            ui.label(rt(NONE, 12.0, p.ink3));
                        }
                    },
                    5 => pair(ui, rate(c.now.0), rate(c.now.1)),
                    _ => pair(ui, bytes(c.total.0), bytes(c.total.1)),
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_radio_not_scanned_is_not_rated() {
        let r = Radio::of(&json!({"name": "radio0", "channel": 36, "neighbours": null}));
        assert_eq!((r.same_channel(), r.band(), r.channel_text()), (None, "radio0", "Channel 36".into()));
        let heard = Radio::of(&json!({"name": "radio0", "channel": 36, "width": "HE80", "neighbours": [{"channel": 36}, {"channel": 1}]}));
        assert_eq!((heard.same_channel(), heard.channel_text()), (Some(1), "Channel 36 / HE80".into()));
    }
}
