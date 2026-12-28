use crate::icons::{self, Icon};
use crate::sim::*;
use crate::theme::pal;
use crate::widgets::*;
use crate::{Module, State};
use egui::{pos2, vec2, Align, Color32, Layout, Rect, Sense, Stroke, Ui};

/// The drawn router. One slot per LAN port; a lit one has something plugged in and blinks.
pub(super) fn chassis(ui: &mut Ui, t: f64, lit: &[bool]) {
    let p = pal(ui);
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(w, 150.0), Sense::hover());
    let c = r.center();
    let body = Rect::from_center_size(pos2(c.x, c.y - 4.0), vec2(250.0, 84.0));
    let pt = ui.painter();
    // soft shadow
    pt.rect_filled(body.translate(vec2(0.0, 12.0)).shrink2(vec2(8.0, 0.0)), 18.0, Color32::from_black_alpha(if ui.visuals().dark_mode { 70 } else { 22 }));
    pt.rect_filled(body, 12.0, Color32::from_rgb(0x1b, 0x1d, 0x22));
    pt.rect_filled(Rect::from_min_max(body.min, pos2(body.max.x, body.min.y + 34.0)), 12.0, Color32::from_rgb(0x26, 0x29, 0x30));
    for i in 0..14 {
        let x = body.left() + 24.0 + i as f32 * 15.0;
        pt.line_segment([pos2(x, body.top() + 8.0), pos2(x, body.top() + 28.0)], Stroke::new(2.0, Color32::from_rgb(0x14, 0x15, 0x18)));
    }
    let n = lit.len();
    for (i, on) in lit.iter().enumerate() {
        let x = body.left() + 38.0 + (6 - n.min(6)) as f32 * 15.0 + i as f32 * 30.0;
        let slot = Rect::from_center_size(pos2(x, body.bottom() - 22.0), vec2(22.0, 15.0));
        pt.rect_filled(slot, 2.0, Color32::from_rgb(0xc9, 0xcd, 0xd6));
        pt.rect_filled(slot.shrink(3.0), 1.0, Color32::from_rgb(0x2c, 0x2f, 0x36));
        if !on {
            continue;
        }
        let blink = hash((t * 2.0) as u64 + i as u64) > 0.35;
        pt.circle_filled(pos2(x, body.bottom() - 8.0), 1.8, if blink { Color32::from_rgb(0x34, 0xd3, 0x99) } else { Color32::from_rgb(0x2a, 0x6a, 0x55) });
        // cables
        pt.line_segment([pos2(x, slot.bottom()), pos2(x + (i as f32 - (n as f32 - 1.0) / 2.0) * 3.0, r.bottom() - 14.0)], Stroke::new(1.4, p.ink3.gamma_multiply(0.5)));
    }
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

fn left(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    let t = sim.time;
    ui.add_space(14.0);
    chassis(ui, sim.time, &[true; 6]);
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
    } else {
        kv(ui, "Tailnet IPv4", val(ui, "100.64.12.7"));
        kv(ui, "Exit node", val(ui, "none"));
    }
    match &sim.real {
        Some(r) => kv(ui, "Load / memory", val(ui, format!("{:.2}  {:.0}% of {:.1} GB", r.snap.load1, r.mem_used_frac() * 100.0, r.snap.mem_total as f32 / 1.0e9))),
        None => kv(ui, "CPU / memory", val(ui, format!("{:.1}%  4.2 / 15.4 GB", sim.cpu(t)))),
    }
    kv(ui, "Temp / power", val(ui, format!("{:.0}°C  {:.1} W", sim.temp(t), sim.power(t))));
    ui.horizontal(|ui| {
        ui.label(rt("Proxy core", 13.0, p.ink2));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if link(ui, "Smart routing 236 connections").clicked() { st.go(Module::Proxy, 0); }
        });
    });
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
    kv(ui, "24-hour traffic", val(ui, "174 GB (38.5% proxy)"));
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
    let names = ["Relay", "Fruit", "Cloud", "Search", "Code"];
    ui.columns(5, |cols| {
        for (i, c) in cols.iter_mut().enumerate() {
            c.vertical_centered(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                let col = [p.warn, p.ink, p.warn, p.blue, p.ink2][i];
                ui.painter().circle_filled(r.center(), 6.0, col);
                ui.painter().circle_filled(r.center(), 2.4, p.canvas);
                let ms = sim.latency(i, t);
                ui.label(rt(format!("{:.1}ms", ms), 12.0, if ms < 50.0 { p.ok } else { p.warn }));
                let _ = names;
            });
        }
    });
    ui.add_space(10.0);
    hline(ui);
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        title(ui, "Autopilot");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| { ui.label(rt("Managed", 12.5, p.blue)); });
    });
    ui.add_space(4.0);
    egui::Grid::new("autopilot").num_columns(2).spacing([14.0, 10.0]).min_col_width(150.0).show(ui, |ui| {
        for (i, s) in ["AI / LLM", "Video & streaming", "Development & code", "Cloud & office", "Apple / iCloud", "Smart home / IoT"].iter().enumerate() {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                ui.painter().rect_stroke(r, 3.0, Stroke::new(1.3, p.ink2), egui::StrokeKind::Middle);
                ui.label(rt(*s, 13.0, p.ink));
            });
            if i % 2 == 1 { ui.end_row(); }
        }
    });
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
    mirror_chart(ui, sim, |s, t| s.wan(t), 190.0, true);
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.label(rt("Active clients, 24h", 12.5, p.ink2));
    });
    ui.add_space(6.0);
    let n = ((ui.available_width() / 118.0) as usize).clamp(3, 7);
    let mut top: Vec<usize> = (0..sim.devices.len()).collect();
    top.sort_by(|a, b| sim.devices[*b].gb24.partial_cmp(&sim.devices[*a].gb24).unwrap());
    let cw = ui.available_width() / n as f32;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 92.0), Sense::hover());
    for (k, &i) in top.iter().take(n).enumerate() {
        let dv = &sim.devices[i];
        let cx = row.left() + cw * (k as f32 + 0.5);
        let tile = Rect::from_center_size(pos2(cx, row.top() + 22.0), vec2(46.0, 46.0));
        icons::device_glyph(ui.painter(), tile, dv.kind, ui.visuals().dark_mode);
        let name = if dv.name.len() > 16 { format!("{}…", &dv.name[..14]) } else { dv.name.to_string() };
        ui.painter().text(pos2(cx, row.top() + 58.0), egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(12.5), p.ink);
        ui.painter().text(pos2(cx, row.top() + 76.0), egui::Align2::CENTER_CENTER, fmt_gb(dv.gb24), egui::FontId::proportional(12.0), p.ink3);
        let hit = ui.interact(tile, ui.scope_id().with(("act", k)), Sense::click());
        if hit.clicked() { st.cl_sel = Some(i); st.go(Module::Clients, 0); }
        hit.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    ui.add_space(8.0);
    hline(ui);
    ui.add_space(14.0);
    // Wireless + zones
    let w = ui.available_width();
    let mut wireless = |ui: &mut Ui| {
            ui.horizontal(|ui| {
                title(ui, "Wireless experience");
                ui.add_space(8.0);
                seg(ui, &mut st.ov_band, &["5G", "2.4G"], false);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| { if link(ui, "View radios").clicked() { st.go(Module::Hardware, 1); } });
            });
            ui.add_space(8.0);
            let (good, fair, poor) = if st.ov_band == 0 { (9, 0, 0) } else { (7, 2, 0) };
            ui.horizontal(|ui| {
                ui.label(rt(crate::i18n::trf("Good {}", &[&good.to_string()]), 12.5, p.ink2));
                ui.add_space(ui.available_width() * 0.4);
                ui.label(rt(crate::i18n::trf("Fair {}", &[&fair.to_string()]), 12.5, p.ink2));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| { ui.label(rt(crate::i18n::trf("Poor {}", &[&poor.to_string()]), 12.5, p.ink2)); });
            });
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
            let total = (good + fair + poor).max(1) as f32;
            let gw = r.width() * good as f32 / total;
            let fw = r.width() * fair as f32 / total;
            ui.painter().rect_filled(r, 4.5, p.warn);
            ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(gw + fw, 9.0)), 4.5, p.warn);
            ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(gw, 9.0)), 4.5, p.ok);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                muted(ui, &crate::i18n::trf("{}: {} sampled / 21 wireless", &[if st.ov_band == 0 { "5G" } else { "2.4G" }, &(good + fair + poor).to_string()]));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| { ui.label(rt("Good coverage on this band", 12.0, p.ok)); });
            });
    };
    let zones = |ui: &mut Ui| {
            title(ui, "Zones & transparent DNS");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                for (l, n, c) in [("Internal zone", "15", p.ink), ("IoT zone", "11", p.blue), ("Connections", "2,124", p.ink)] {
                    ui.vertical(|ui| {
                        ui.set_min_width(84.0);
                        ui.label(rt(l, 12.0, p.ink3));
                        ui.label(rt(n, 22.0, c).strong());
                    });
                }
            });
            ui.add_space(2.0);
            muted(ui, "Fake-IP · DoH/DoT · transparent proxy");
    };
    if w < 780.0 {
        wireless(ui);
        ui.add_space(16.0);
        zones(ui);
    } else {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(w * 0.58);
                wireless(ui);
            });
            ui.add_space(24.0);
            ui.vertical(|ui| zones(ui));
        });
    }
    ui.add_space(16.0);
    // AP list
    let colw = (ui.available_width() / 2.0).min(380.0);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
    for (i, a) in sim.aps.iter().enumerate() {
        let x = row.left() + colw * i as f32;
        let tile = Rect::from_min_size(pos2(x, row.top() + 4.0), vec2(38.0, 38.0));
        icons::device_glyph(ui.painter(), tile, icons::Kind::Ap, ui.visuals().dark_mode);
        ui.painter().text(pos2(x + 50.0, row.top() + 13.0), egui::Align2::LEFT_CENTER, a.name, egui::FontId::proportional(13.5), p.ink);
        ui.painter().text(pos2(x + 50.0, row.top() + 33.0), egui::Align2::LEFT_CENTER, format!("CH {} / 160 MHz / CH {} / 20 MHz", a.ch5, a.ch24), egui::FontId::proportional(12.0), p.ink3);
        ui.painter().text(pos2(x + colw - 24.0, row.top() + 13.0), egui::Align2::RIGHT_CENTER, crate::i18n::tr("Online"), egui::FontId::proportional(12.5), p.ok);
        ui.painter().text(pos2(x + colw - 24.0, row.top() + 33.0), egui::Align2::RIGHT_CENTER, format!("{}", a.clients), egui::FontId::proportional(12.5), p.ink2);
    }
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        title(ui, "Wireless coverage density");
        ui.label(rt("5G good coverage", 12.5, p.ok));
    });
    ui.add_space(8.0);
    coverage_bar(ui, sim);
    ui.add_space(22.0);
    hline(ui);
    ui.add_space(14.0);
    title(ui, "Top live traffic");
    ui.add_space(8.0);
    egui::Grid::new("toptraffic").num_columns(4).min_col_width(120.0).spacing([20.0, 8.0]).show(ui, |ui| {
        for h in ["Devices", "Access & IP", "Band / signal", "Live rate"] { th(ui, h); }
        ui.end_row();
        let mut rows: Vec<(usize, f32, f32)> = (0..sim.devices.len()).map(|i| { let (u, d) = sim.device_rate(&sim.devices[i], t); (i, u, d) }).collect();
        rows.sort_by(|a, b| (b.1 + b.2).partial_cmp(&(a.1 + a.2)).unwrap());
        for (i, u, d) in rows.into_iter().take(6) {
            let dv = &sim.devices[i];
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                icons::device_glyph(ui.painter(), r, dv.kind, ui.visuals().dark_mode);
                ui.label(raw(dv.name, 13.0, p.ink).strong());
            });
            ui.label(rt(format!("{}  {}", if dv.band == Band::Wired { "Wired" } else { "Wi-Fi" }, dv.ip), 13.0, p.ink2));
            ui.label(rt(if dv.band == Band::Wired { "Wired".to_string() } else { format!("{} / {} dBm", dv.band.label(), dv.dbm) }, 13.0, p.ink2));
            ui.horizontal(|ui| {
                rl(ui, format!("↑ {}", fmt_rate(u)), 13.0, p.up);
                rl(ui, format!("↓ {}", fmt_rate(d)), 13.0, p.down);
            });
            ui.end_row();
        }
    });
    ui.add_space(20.0);
}

fn coverage_bar(ui: &mut Ui, sim: &Sim) {
    let dots: Vec<(f32, f32)> = sim.devices.iter().filter(|d| d.band == Band::G5).map(|d| (d.dbm as f32, (hash(d.seed) - 0.5) * 6.0)).collect();
    signal_scale(ui, &dots);
}

/// Signal strengths on one scale; each dot is (dBm, a small offset up or down).
pub(super) fn signal_scale(ui: &mut Ui, dots: &[(f32, f32)]) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
    let y = r.top() + 8.0;
    let x_of = |dbm: f32| r.left() + r.width() * ((dbm + 90.0) / 55.0).clamp(0.0, 1.0);
    let seg = |a: f32, b: f32, c: Color32| ui.painter().rect_filled(Rect::from_min_max(pos2(x_of(a), y - 1.5), pos2(x_of(b), y + 1.5)), 0.0, c);
    seg(-90.0, -75.0, p.bad.gamma_multiply(0.8));
    seg(-75.0, -65.0, p.warn);
    seg(-65.0, -35.0, p.ok);
    for (dbm, jitter) in dots {
        let color = if *dbm >= -65.0 { p.ok } else if *dbm >= -75.0 { p.warn } else { p.bad };
        ui.painter().circle(pos2(x_of(*dbm), y + jitter * 0.4), 5.0, p.canvas, Stroke::new(1.6, color));
    }
    for k in 0..12 {
        let dbm = -90.0 + k as f32 * 5.0;
        ui.painter().text(pos2(x_of(dbm), r.bottom() - 6.0), egui::Align2::CENTER_CENTER, format!("{dbm:.0}"), egui::FontId::proportional(11.5), p.ink3);
    }
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    let p = pal(ui);
    // The scroll bars sit at the very edge of each column; the content keeps clear of them.
    let pad = |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| {
        egui::Frame::new().inner_margin(egui::Margin { left: 24, right: 26, top: 0, bottom: 0 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    };
    egui::Panel::left("ov_left").exact_size(380.0).resizable(false).frame(egui::Frame::new().fill(p.canvas))
        .show(ui, |ui| {
            let r = ui.max_rect();
            ui.painter().line_segment([pos2(r.right(), r.top()), pos2(r.right(), r.bottom())], Stroke::new(1.0, p.hairline));
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| pad(ui, &mut |ui| left(ui, sim, st)));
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
