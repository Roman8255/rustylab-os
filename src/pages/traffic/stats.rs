//! The "Statistics" tab: traffic over time, findings, devices, protocols and names.
use super::{body, cell, device_of, empty_flows, fmt_bytes, label_cell, origin, txt, up_down, Source, TrafficState};
use crate::i18n::{tr, trf};
use crate::sim::Sim;
use crate::theme::pal;
use crate::traffic::flows::DeviceActivity;
use crate::traffic::insight::{category, Finding, Insight, Severity, SERIES_SECS};
use crate::traffic::Proto;
use crate::widgets::*;
use crate::State;
use egui::{pos2, vec2, Align, Layout, Rect, Sense, Stroke, Ui};
use std::net::IpAddr;

/// Devices, destinations and names listed.
const LISTED: usize = 10;

/// What the tab (and the export row of the Connections tab) remembers.
#[derive(Default)]
pub struct InsightUi {
    /// Device shown in detail.
    pub selected: Option<IpAddr>,
    csv_path: String,
    /// Outcome of the last export, and whether it failed.
    note: Option<(String, bool)>,
}

/// A share bar with a name on the left and a value on the right.
fn share(ui: &mut Ui, name: &str, value: String, frac: f32) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        label_cell(ui, 170.0, txt(name, 13.0, p.ink));
        let bar = (ui.available_width() - 190.0).max(60.0);
        cell(ui, bar, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(bar, 6.0), Sense::hover());
            ui.painter().rect_filled(r, 3.0, p.track);
            if frac > 0.0 {
                let fill = Rect::from_min_size(r.min, vec2((bar * frac.min(1.0)).max(6.0), 6.0));
                ui.painter().rect(fill, 3.0, p.blue, Stroke::NONE, egui::StrokeKind::Inside);
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(txt(value, 12.5, p.ink2));
        });
    });
}

/// Upload up in blue, download down in green, one 2 px bar per second, newest on the
/// right. A second that was not captured is left empty; a quiet one has a 1 px stub.
fn chart(ui: &mut Ui, insight: &Insight, device: Option<IpAddr>, height: f32) {
    let p = pal(ui);
    let width = ui.available_width();
    let n = ((width / 3.0) as usize).clamp(2, SERIES_SECS as usize);
    let samples = insight.series(device, n);
    let peak = samples.iter().flatten().map(|s| s.0.max(s.1)).max().unwrap_or(0).max(1);
    ui.horizontal(|ui| {
        rl(ui, format!("↑ {}", tr("Upload")), 12.0, p.up);
        rl(ui, format!("↓ {}", tr("Download")), 12.0, p.down);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(txt(trf("Peak {} per second", &[&fmt_bytes(peak)]), 11.5, p.ink3));
        });
    });
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter_at(rect);
    let (mid, half) = (rect.center().y, height / 2.0 - 2.0);
    painter.line_segment([pos2(rect.left(), mid), pos2(rect.right(), mid)], Stroke::new(1.0_f32, p.hairline));
    let left = rect.right() - n as f32 * 3.0;
    for (i, s) in samples.iter().enumerate() {
        let Some((up, down)) = *s else { continue };
        let x = left + i as f32 * 3.0 + 1.0;
        let bar = |v: u64| (v as f32 / peak as f32 * half).clamp(1.0, half);
        painter.rect_filled(Rect::from_min_max(pos2(x, mid - bar(up) - 0.5), pos2(x + 2.0, mid - 0.5)), 0.0, p.up);
        painter.rect_filled(Rect::from_min_max(pos2(x, mid + 0.5), pos2(x + 2.0, mid + bar(down) + 0.5)), 0.0, p.down);
    }
    if let Some(at) = resp.hover_pos() {
        let i = ((at.x - left) / 3.0).floor();
        if i >= 0.0 && (i as usize) < n {
            let sample = samples.get(i as usize).copied().flatten();
            let ago = (n - 1 - i as usize).to_string();
            resp.on_hover_ui_at_pointer(|ui| {
                ui.label(txt(trf("{} s before the newest packet", &[&ago]), 11.5, p.ink3));
                match sample {
                    Some((up, down)) => {
                        rl(ui, format!("↑ {}", fmt_bytes(up)), 12.5, p.up);
                        rl(ui, format!("↓ {}", fmt_bytes(down)), 12.5, p.down);
                    }
                    None => muted(ui, "Not measured"),
                }
            });
        }
    }
}

/// `m:ss` between a packet and the newest one.
fn ago(newest_us: u64, us: u64) -> String {
    let s = newest_us.saturating_sub(us) / 1_000_000;
    format!("{}:{:02}", s / 60, s % 60)
}

fn device_name(sim: &Sim, source: Source, ip: IpAddr) -> String {
    device_of(sim, source, ip).map_or_else(|| ip.to_string(), |d| d.name.to_string())
}

fn clickable(ui: &mut Ui, text: egui::RichText) -> bool {
    ui.add(egui::Label::new(text).truncate().sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn finding_row(ui: &mut Ui, sim: &Sim, source: Source, f: &Finding, newest: u64) -> bool {
    let p = pal(ui);
    let (fg, bg) = match f.severity() {
        Severity::Warning => (p.bad, p.bad_soft),
        Severity::Notice => (p.warn, p.warn_soft),
        Severity::Info => (p.blue, p.blue_soft),
    };
    let mut open = false;
    ui.horizontal_wrapped(|ui| {
        badge(ui, f.severity().label(), fg, bg);
        ui.label(rt(f.title(), 13.0, p.ink).strong());
        open = clickable(ui, txt(device_name(sim, source, f.device), 13.0, p.blue));
        ui.label(txt(trf("{} ago", &[&ago(newest, f.last_us)]), 11.5, p.ink3));
    });
    let (template, args) = f.explanation();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    ui.add(egui::Label::new(txt(trf(template, &args), 12.0, p.ink2)).wrap());
    ui.add_space(6.0);
    open
}

/// Everything known about one device. Returns false when it was closed.
fn detail(ui: &mut Ui, sim: &Sim, t: &TrafficState, ip: IpAddr) -> bool {
    let p = pal(ui);
    let insight = t.store.insight();
    let Some(d) = insight.device(ip) else { return true };
    let newest = insight.newest_us();
    let mut open = true;
    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(txt(device_name(sim, t.source, ip), 15.0, p.ink).strong());
            ui.label(txt(format!("{ip}  {}", d.mac), 12.0, p.ink3));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                open = !button(ui, "Close", false).clicked();
            });
        });
        ui.label(txt(trf("First seen {} ago, last seen {} ago (counted from the newest packet).", &[&ago(newest, d.first_us), &ago(newest, d.last_us)]), 12.0, p.ink3));
        ui.add_space(6.0);
        chart(ui, insight, Some(ip), 80.0);
        ui.add_space(8.0);
        title(ui, "Kinds of traffic");
        let categories = d.categories();
        let total: u64 = categories.iter().map(|x| x.1).sum::<u64>().max(1);
        for (name, bytes) in &categories {
            share(ui, &tr(name), fmt_bytes(*bytes), *bytes as f32 / total as f32);
        }
        ui.add_space(8.0);
        title(ui, "Talks to");
        let width = (ui.available_width() - 500.0).max(160.0);
        for (key, peer) in d.top_peers(LISTED) {
            let name = peer.name.as_deref().or_else(|| t.store.name_of(key.remote)).map_or_else(|| key.remote.to_string(), str::to_string);
            let proto = if peer.proto == Proto::Other { key.transport.label() } else { peer.proto.label() };
            let port = if key.port == 0 { String::new() } else { format!(" {}", key.port) };
            ui.horizontal(|ui| {
                label_cell(ui, width, txt(name, 12.5, p.ink));
                label_cell(ui, 250.0, txt(format!("{} · {proto}{port}", tr(category(key.transport, key.port, peer.proto))), 12.0, p.ink2));
                up_down(ui, Some(peer.up), Some(peer.down), 110.0);
            });
        }
        if d.peers.len() > LISTED {
            ui.label(txt(trf("{} more destinations", &[&(d.peers.len() - LISTED).to_string()]), 12.0, p.ink3));
        }
        if d.unlisted > 0 {
            muted(ui, "Too many destinations: some are not listed.");
        }
        let lookups = d.top_lookups(LISTED);
        if !lookups.is_empty() {
            ui.add_space(8.0);
            title(ui, "Names looked up");
            let most = lookups.first().map_or(1, |x| x.1).max(1);
            for (name, count) in lookups {
                share(ui, name, trf("{} times", &[&count.to_string()]), count as f32 / most as f32);
            }
        }
    });
    open
}

/// One file to write to, and the buttons that write it. An existing file is kept.
fn export_row(ui: &mut Ui, state: &mut InsightUi, buttons: &[&str], web: bool) -> Option<usize> {
    let p = pal(ui);
    let mut pressed = None;
    ui.horizontal_wrapped(|ui| {
        if !web {
            ui.add(egui::TextEdit::singleline(&mut state.csv_path).hint_text(tr("Export to file, e.g. ~/traffic.csv")).desired_width(280.0).align(egui::Align2::LEFT_CENTER));
        }
        for (i, label) in buttons.iter().enumerate() {
            if button(ui, label, false).clicked() {
                pressed = Some(i);
            }
        }
    });
    if let Some((text, bad)) = &state.note {
        ui.label(txt(text.clone(), 12.0, if *bad { p.bad } else { p.ink2 }));
    }
    pressed
}

/// `name`: what a browser saves the download under; on a computer the typed path counts.
#[cfg(target_arch = "wasm32")]
fn export(state: &mut InsightUi, name: &str, csv: String) {
    state.note = Some(match crate::webapp::files::download(name, "text/csv;charset=utf-8", csv.as_bytes()) {
        Ok(()) => (trf("Exported to {}", &[name]), false),
        Err(e) => (trf("Could not save: {}", &[&tr(&e)]), true),
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn export(state: &mut InsightUi, _name: &str, csv: String) {
    use super::expand_home;
    use crate::traffic::insight::write_new;
    let path = state.csv_path.trim().to_string();
    state.note = Some(if path.is_empty() {
        (tr("Type where to save the file first."), true)
    } else {
        match write_new(&expand_home(&path), &csv) {
            Ok(()) => (trf("Exported to {}", &[&path]), false),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (tr("That file already exists. Choose another name."), true),
            Err(e) => (trf("Could not save: {}", &[&e.to_string()]), true),
        }
    });
}

/// "Export CSV" of the connections shown.
pub(super) fn export_connections(ui: &mut Ui, t: &mut TrafficState, web: bool) {
    if export_row(ui, &mut t.insight_ui, &["Export connections (CSV)"], web).is_some() {
        let flows = t.flow_cache.as_ref().map_or(&[][..], |c| &c.flows);
        export(&mut t.insight_ui, "connections.csv", crate::traffic::insight::connections_csv(flows));
    }
}

pub(super) fn statistics(ui: &mut Ui, sim: &Sim, st: &mut State) {
    let p = pal(ui);
    let kernel = st.traffic.update_flows(sim);
    let protocols = st.traffic.flow_cache.as_ref().map_or_else(Vec::new, |c| c.protocols.clone());
    body(ui, |ui| {
        ui.label(rt("What the traffic is made of", 18.0, p.ink).strong());
        origin(ui, st.traffic.source, kernel);
        ui.add_space(10.0);
        let t = &st.traffic;
        let insight = t.store.insight();
        // the kernel table has no packets, so no history and no findings
        let captured = !kernel && !insight.is_empty();
        let devices = t.flow_cache.as_ref().map_or(&[][..], |c| &c.devices);
        if protocols.is_empty() && devices.is_empty() && !captured {
            return empty_flows(ui, st);
        }
        let mut select = None;
        let mut close = false;
        let mut pressed = None;
        if captured {
            card(ui, |ui| {
                title(ui, "Traffic over time");
                chart(ui, insight, None, 110.0);
            });
            ui.add_space(10.0);
            card(ui, |ui| {
                title(ui, "Findings");
                muted(ui, "Observations from the captured packets, not proof that something is wrong.");
                ui.add_space(6.0);
                let findings = insight.findings();
                if findings.is_empty() {
                    muted(ui, "Nothing unusual noticed so far.");
                }
                for f in findings.iter().take(LISTED * 2) {
                    if finding_row(ui, sim, t.source, f, insight.newest_us()) {
                        select = Some(f.device);
                    }
                }
                if findings.len() > LISTED * 2 {
                    ui.label(txt(trf("{} more findings are in the export.", &[&(findings.len() - LISTED * 2).to_string()]), 12.0, p.ink3));
                }
            });
            ui.add_space(10.0);
            card(ui, |ui| {
                title(ui, "Devices");
                muted(ui, "Click a device for details.");
                ui.add_space(4.0);
                for (ip, d) in insight.devices().into_iter().take(LISTED * 2) {
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 250.0).max(160.0);
                        cell(ui, w, |ui| {
                            if clickable(ui, txt(device_name(sim, t.source, ip), 13.0, p.blue)) {
                                select = Some(ip);
                            }
                        });
                        up_down(ui, Some(d.up), Some(d.down), 110.0);
                    });
                }
                if insight.skipped > 0 {
                    muted(ui, "Too many devices: some are not listed.");
                }
            });
            ui.add_space(10.0);
            if let Some(ip) = t.insight_ui.selected.filter(|ip| insight.device(*ip).is_some()) {
                close = !detail(ui, sim, t, ip);
                ui.add_space(10.0);
            }
        }
        card(ui, |ui| {
            title(ui, "Protocols");
            ui.add_space(4.0);
            if protocols.is_empty() {
                muted(ui, "Protocol shares need captured packets.");
            }
            let total: u64 = protocols.iter().map(|x| x.2).sum::<u64>().max(1);
            for (proto, count, bytes) in &protocols {
                let frac = *bytes as f32 / total as f32;
                share(ui, &tr(proto.label()), format!("{:.0} % · {} · {}", frac * 100.0, fmt_bytes(*bytes), trf("{} packets", &[&count.to_string()])), frac);
            }
        });
        ui.add_space(10.0);
        if !captured {
            card(ui, |ui| {
                title(ui, "Top devices");
                ui.add_space(4.0);
                for d in devices.iter().take(8) {
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 250.0).max(160.0);
                        label_cell(ui, w, txt(device_name(sim, t.source, d.ip), 13.0, p.ink));
                        up_down(ui, d.up, d.down, 110.0);
                    });
                }
                muted(ui, "History and findings need captured packets.");
            });
            ui.add_space(10.0);
        }
        card(ui, |ui| {
            title(ui, "Top names");
            ui.add_space(4.0);
            let names = top_names(devices);
            if names.is_empty() {
                muted(ui, "No host names seen yet.");
            }
            let most = names.first().map_or(1, |x| x.1).max(1);
            for (name, bytes) in names.iter().take(10) {
                share(ui, name, fmt_bytes(*bytes), *bytes as f32 / most as f32);
            }
        });
        if captured {
            ui.add_space(10.0);
            card(ui, |ui| {
                title(ui, "Export");
                pressed = export_row(ui, &mut st.traffic.insight_ui, &["Export devices (CSV)", "Export findings (CSV)"], st.web);
            });
        }
        let t = &mut st.traffic;
        if let Some(which) = pressed {
            let insight = t.store.insight();
            let csv = if which == 0 {
                insight.devices_csv(|ip| device_of(sim, t.source, ip).map(|d| d.name.to_string()))
            } else {
                insight.findings_csv()
            };
            export(&mut t.insight_ui, if which == 0 { "devices.csv" } else { "findings.csv" }, csv);
        }
        if close {
            t.insight_ui.selected = None;
        }
        if select.is_some() {
            t.insight_ui.selected = select;
        }
    });
}

/// Host names over all devices, most bytes first.
fn top_names(devices: &[DeviceActivity]) -> Vec<(String, u64)> {
    let mut sum = std::collections::BTreeMap::<&str, u64>::new();
    for (n, b) in devices.iter().flat_map(|d| &d.names) {
        *sum.entry(n).or_default() += b;
    }
    let mut out: Vec<(String, u64)> = sum.into_iter().map(|(n, b)| (n.to_string(), b)).collect();
    out.sort_by_key(|x| std::cmp::Reverse(x.1));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Module;

    fn draw(ctx: &egui::Context, sim: &mut Sim, st: &mut State) {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(920.0, 580.0))), ..Default::default() };
        let _ = crate::draw_frame(&ctx, input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| crate::pages::show(ui, sim, st));
        });
    }

    #[test]
    fn device_detail_draws_and_export_keeps_existing_files() {
        let ctx = egui::Context::default();
        let mut sim = Sim::new();
        let mut st = State { sample: true, ..State::default() };
        st.go(Module::Traffic, 2);
        sim.time += 100.0;
        draw(&ctx, &mut sim, &mut st);
        let first = st.traffic.store.insight().devices().first().map(|x| x.0);
        assert!(first.is_some());
        st.traffic.insight_ui.selected = first;
        draw(&ctx, &mut sim, &mut st);

        let file = std::env::temp_dir().join(format!("rustylab-stats-{}.csv", std::process::id()));
        let _ = std::fs::remove_file(&file);
        st.traffic.insight_ui.csv_path = file.display().to_string();
        export(&mut st.traffic.insight_ui, "x.csv", "a".into());
        assert_eq!(st.traffic.insight_ui.note.as_ref().map(|n| n.1), Some(false));
        export(&mut st.traffic.insight_ui, "x.csv", "b".into());
        assert_eq!(st.traffic.insight_ui.note.as_ref().map(|n| n.1), Some(true));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a");
        std::fs::remove_file(&file).unwrap();
    }
}
