//! Ports and Wi-Fi of a connected OpenWrt router, in the look of the sample page
//! (`hardware.rs`) but holding only what the router reported.
use super::body;
use crate::i18n::trf;
use crate::openwrt::{Hardware, Missing, Port, Radio, Real, Station, WifiNetwork};
use crate::sim::{fmt_rate, Sim};
use crate::theme::pal;
use crate::widgets::*;
use crate::State;
use egui::{Align, Grid, Layout, Ui};

const NONE: &str = "—";

fn size(v: Option<u64>) -> String {
    match v {
        None => NONE.into(),
        Some(b) if b >= 1_000_000_000 => format!("{:.1} GB", b as f64 / 1.0e9),
        Some(b) => format!("{:.1} MB", b as f64 / 1.0e6),
    }
}

fn rate(v: Option<f32>) -> String {
    v.map(fmt_rate).unwrap_or_else(|| NONE.into())
}

fn link_speed((mbps, full): (u32, bool)) -> String {
    let speed = if mbps >= 1000 { format!("{} Gbps", mbps as f32 / 1000.0) } else { format!("{mbps} Mbps") };
    if full { speed } else { trf("{}, half duplex", &[&speed]) }
}

/// What to tell when a part could not be read.
fn why(ui: &mut Ui, m: Missing, not_installed: &str) {
    muted(ui, match m {
        Missing::NotInstalled => not_installed,
        Missing::Denied => "The router does not allow reading this yet. Run scripts/allow-speed-test.sh once, it installs the permission file, then connect again.",
        Missing::Failed => "The router did not answer this question.",
    });
}

pub fn show(ui: &mut Ui, sim: &Sim, st: &State, tab: usize) {
    body(ui, |ui| {
        content(ui, sim, st, tab);
        if !st.agent.is_on() {
            ui.add_space(14.0);
            muted(ui, "Port history, sensors, fan control, Wi-Fi scan and host services need the router agent. Set its address in Settings.");
        }
    });
}

/// The same without a page of its own, for the hardware page with the agent.
pub fn content(ui: &mut Ui, sim: &Sim, st: &State, tab: usize) {
    let p = pal(ui);
    ui.label(rt(if tab == 0 { "Physical ports" } else { "Radios & channels" }, 18.0, p.ink).strong());
    if let Some(e) = st.rt.as_ref().and_then(|(_, live)| live.error.as_ref()) {
        ui.label(rt(trf("Router problem: {}", &[e]), 13.0, p.bad));
    }
    ui.add_space(10.0);
    let fresh = st.rt.as_ref().is_none_or(|(_, live)| live.error.is_none());
    let Some((real, hw)) = sim.real.as_ref().and_then(|r| Some((r, r.snap.hw.as_ref()?))) else {
        let lost = sim.real.as_ref().is_some_and(|r| r.had_hw);
        muted(ui, if lost { "Ports and Wi-Fi are not being reported right now." } else { "Waiting for the first reading…" });
        return;
    };
    if tab == 0 {
        ports(ui, hw);
        ui.add_space(20.0);
        device(ui, real);
    } else {
        match &hw.radios {
            Err(m) => why(ui, *m, "This router has no Wi-Fi."),
            Ok(all) if all.is_empty() => muted(ui, "This router has no Wi-Fi."),
            Ok(all) => for r in all {
                radio(ui, real, r, fresh);
                ui.add_space(10.0);
            },
        }
    }
}

fn ports(ui: &mut Ui, hw: &Hardware) {
    let p = pal(ui);
    let list = match &hw.ports {
        Ok(list) if !list.is_empty() => list,
        Ok(_) => return muted(ui, "The router reports no physical ports."),
        Err(m) => return why(ui, *m, "The router did not answer this question."),
    };
    Grid::new("router-ports").num_columns(7).min_col_width(96.0).spacing([20.0, 8.0]).show(ui, |ui| {
        for h in ["Port", "Link", "Negotiated", "Receiving", "Sending", "Received", "Sent"] {
            th(ui, h);
        }
        ui.end_row();
        for port in list {
            let wan = hw.wan_port.as_ref() == Some(&port.name);
            ui.label(rt(port_name(port, wan), 13.0, p.ink).strong());
            ui.horizontal(|ui| {
                let (color, text) = match port.link {
                    Some(true) => (p.ok, "Connected"),
                    Some(false) => (p.offline, "Nothing connected"),
                    None => (p.offline, NONE),
                };
                dot(ui, color);
                ui.label(rt(text, 13.0, if port.link == Some(true) { p.ok } else { p.ink3 }));
            });
            for text in [port.speed.map(link_speed).unwrap_or_else(|| NONE.into()), rate(port.rx_mbps), rate(port.tx_mbps), size(port.rx_bytes), size(port.tx_bytes)] {
                ui.label(rt(text, 13.0, p.ink2));
            }
            ui.end_row();
        }
    });
    ui.add_space(6.0);
    muted(ui, "As the router sees it: received is what arrives at the port. The speed is an average of about ten seconds.");
}

fn port_name(port: &Port, wan: bool) -> String {
    let name = port.name.to_uppercase();
    if wan && name != "WAN" { format!("{name} (WAN)") } else { name }
}

fn device(ui: &mut Ui, real: &Real) {
    let s = &real.snap;
    let text = |v: &str| if v.is_empty() { "not reported".to_string() } else { v.to_string() };
    card(ui, |ui| {
        title(ui, "Device");
        ui.add_space(4.0);
        kv(ui, "Model", val(ui, text(&s.model)));
        kv(ui, "System", val(ui, text(&s.release)));
        let memory = if s.mem_total > 0 { format!("{:.0}% / {}", real.mem_used_frac() * 100.0, size(Some(s.mem_total))) } else { String::new() };
        kv(ui, "Load", val(ui, if s.mem_total > 0 { format!("{:.2}", s.load1) } else { text("") }));
        kv(ui, "Memory", val(ui, text(&memory)));
        kv(ui, "Temperature", val(ui, text(&s.temp_c.map(|t| format!("{t:.0}°C")).unwrap_or_default())));
        super::router_stats::machine(ui, &s.metrics);
    });
}

fn radio(ui: &mut Ui, real: &Real, r: &Radio, fresh: bool) {
    let p = pal(ui);
    card(ui, |ui| {
        ui.horizontal(|ui| {
            title(ui, r.band.unwrap_or(&r.name));
            match r.up {
                Some(true) => badge(ui, "Online", p.ok, p.ok_soft),
                Some(false) => badge(ui, "Off", p.ink2, p.subtle),
                None => {}
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let channel = r.channel.as_ref().map(|c| if c == "auto" { trf("Channel {}", &[&crate::i18n::tr("automatic")]) } else { trf("Channel {}", &[c]) });
                let width = r.width_mhz.map(|w| format!("{w} MHz"));
                muted(ui, &[Some(r.name.clone()), channel, width].into_iter().flatten().collect::<Vec<_>>().join(" · "));
            });
        });
        if r.networks.is_empty() {
            ui.add_space(6.0);
            muted(ui, "No network is set up on this radio.");
        }
        for (i, n) in r.networks.iter().enumerate() {
            ui.add_space(10.0);
            if i > 0 {
                hline(ui);
                ui.add_space(10.0);
            }
            network(ui, real, r, n, i, fresh);
        }
    });
}

fn network(ui: &mut Ui, real: &Real, r: &Radio, n: &WifiNetwork, i: usize, fresh: bool) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        let name = if n.ssid.is_empty() { n.device.as_str() } else { n.ssid.as_str() };
        // a network may be called like a text of the app, so it is not translated
        ui.label(egui::RichText::new(name).size(13.0).color(p.ink).strong());
        // there the only entry is the other router
        if let (Ok(list), false) = (&n.stations, n.mode == "sta") {
            ui.label(rt(trf("{} clients", &[&list.len().to_string()]), 13.0, p.ink2));
        }
        if n.mode == "sta" {
            muted(ui, "This radio is a client of that network.");
        }
        if let Some(noise) = n.noise {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| muted(ui, &trf("Noise {} dBm", &[&noise.to_string()])));
        }
    });
    if n.device.is_empty() {
        return muted(ui, "This network is off.");
    }
    let list = match &n.stations {
        Ok(list) if list.is_empty() => return,
        Ok(list) => list,
        Err(m) => return why(ui, *m, "Connected devices and their signal need the package rpcd-mod-iwinfo on the router."),
    };
    ui.add_space(4.0);
    let has = super::router_devices::counted(list.iter());
    Grid::new(("router-wifi", &r.name, i)).min_col_width(70.0).spacing([20.0, 8.0]).show(ui, |ui| {
        for (h, shown) in [("Name", true), ("Signal", true), ("Link rate", true), ("Live rate", has.0), ("Since it joined", has.1)] {
            if shown {
                th(ui, h);
            }
        }
        ui.end_row();
        for s in list {
            station(ui, real, s, n.mode == "sta", fresh, has);
            ui.end_row();
        }
    });
}

fn station(ui: &mut Ui, real: &Real, s: &Station, uplink: bool, fresh: bool, has: (bool, bool)) {
    let p = pal(ui);
    let lease = real.snap.leases.iter().flatten().find(|l| l.mac.eq_ignore_ascii_case(&s.mac));
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        // two lines, so that the table fits the smallest window
        ui.label(egui::RichText::new(fit(ui, lease.map_or(NONE, |l| &l.hostname), 13.0, 170.0)).size(13.0).color(p.ink));
        ui.label(raw(&s.mac, 12.0, p.ink2));
    });
    ui.horizontal(|ui| match s.signal {
        Some(dbm) => {
            dot(ui, if dbm >= -65 { p.ok } else if dbm >= -75 { p.warn } else { p.bad });
            ui.label(rt(format!("{dbm} dBm"), 13.0, p.ink));
        }
        None => { ui.label(rt(NONE, 13.0, p.ink3)); }
    });
    // what the router receives is the device's upload, but its own download from an uplink
    let (up, down) = if uplink { (s.tx_link, s.rx_link) } else { (s.rx_link, s.tx_link) };
    use super::router_devices::{both, now};
    both(ui, rate(up), rate(down));
    // as above, the other way round for an uplink
    let turn = |(a, b)| if uplink { (b, a) } else { (a, b) };
    if has.0 {
        let (up, down) = turn(now(s, fresh));
        both(ui, super::router_devices::rate(up), super::router_devices::rate(down));
    }
    if has.1 {
        let (up, down) = if uplink { (s.tx_bytes, s.rx_bytes) } else { (s.rx_bytes, s.tx_bytes) };
        both(ui, size(up), size(down));
    }
}
