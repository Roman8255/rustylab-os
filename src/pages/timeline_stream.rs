//! The wide column of the Time machine: the day's traffic with the moment chosen on it, the
//! outages, and the events in columns.

use super::side::{kind_icon, kind_of};
use super::{at, clock_of, day_name, device_of, level_of, outages, tone, Data, Row, Span, DAY, KINDS, REFETCH};
use super::super::events::{SPANS, SPAN_NAMES};
use super::super::router_devices::rate;
use super::super::router_stats::{day, span};
use crate::i18n::{tr, trf};
use crate::icons;
use crate::theme::{fs, pal};
use crate::widgets::*;
use crate::widgets_controls::select;
use crate::State;
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, Ui};

pub(super) fn show(ui: &mut Ui, st: &mut State, data: &Data, alone: bool) {
    egui::ScrollArea::vertical().id_salt("tl-events").auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: 20, right: 20, top: 14, bottom: 20 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if data.real {
                if let Some((_, live)) = &st.rt {
                    super::super::router::problem(ui, live);
                }
            }
            traffic(ui, st, data);
            ui.add_space(14.0);
            events(ui, st, data, alone);
        });
    });
}

/// How many bars fit the chart.
fn columns_in(width: f32) -> usize {
    ((width / 3.0) as usize).max(1)
}

/// Upload and download of each of the chart's `n` columns, averaged.
fn columns(traffic: &[Span], n: usize) -> Vec<[Option<f32>; 2]> {
    let mut sums = vec![[(0.0f32, 0u32); 2]; n];
    let width = DAY as f64 / n as f64;
    for s in traffic {
        // column 0 is the oldest
        let last = n as f64 - s.age as f64 / width;
        let first = (n as f64 - (s.age + s.len) as f64 / width).max(0.0);
        for i in first as usize..(last.ceil() as usize).min(n) {
            for (sum, v) in sums[i].iter_mut().zip([s.up, s.down]) {
                if let Some(v) = v {
                    *sum = (sum.0 + v, sum.1 + 1);
                }
            }
        }
    }
    sums.into_iter().map(|c| c.map(|(sum, k)| (k > 0).then(|| sum / k as f32))).collect()
}

/// The reading that covers the moment `ago` seconds back, or the newest one when it is that close.
fn reading(traffic: &[Span], ago: u64) -> [Option<f32>; 2] {
    let found = traffic.iter().find(|s| ago >= s.age && ago < s.age + s.len).or_else(|| {
        traffic.iter().min_by_key(|s| s.age).filter(|s| ago < s.age && s.age - ago <= s.len + REFETCH)
    });
    found.map_or([None, None], |s| [s.up, s.down])
}

fn traffic(ui: &mut Ui, st: &mut State, data: &Data) {
    let p = pal(ui);
    let chosen_ago = ((1.0 - st.tl_pos) as f64 * DAY as f64) as u64;
    card(ui, |ui| {
        let [up, down] = reading(&data.traffic, chosen_ago);
        let link = data.history.as_ref().and_then(|h| at(h, chosen_ago)).and_then(|s| s.up);
        let step = data.traffic.iter().map(|s| s.len).max().unwrap_or(60);
        ui.horizontal_wrapped(|ui| {
            // a part that does not fit goes to the next line whole
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            let when = if chosen_ago < step { tr("Latest reading") } else { trf("{} ago", &[&span(chosen_ago)]) };
            ui.label(raw(when, fs::LG, p.ink).strong());
            ui.add_space(6.0);
            if up.is_none() && down.is_none() {
                muted(ui, "Nothing measured at this time");
            } else {
                rl(ui, format!("↑ {}", rate(up)), fs::BASE, p.up);
                rl(ui, format!("↓ {}", rate(down)), fs::BASE, p.down);
            }
            match link {
                Some(true) => { ui.label(rt("Link up", fs::BASE, p.ok)); }
                Some(false) => { ui.label(rt("Link dropped", fs::BASE, p.bad)); }
                None => {}
            }
        });
        if data.real {
            muted(ui, "Traffic and outages of the last 24 hours, as the router measured them.");
        }
        ui.add_space(8.0);
        // a bar is at least as long as the readings it is drawn from
        let bar = DAY / columns_in(ui.available_width()) as u64;
        chart(ui, st, data);
        ui.horizontal(|ui| {
            muted(ui, &trf("{} ago", &[&span(DAY)]));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| muted(ui, "Now"));
        });
        let known: u64 = data.traffic.iter().filter(|s| s.up.or(s.down).is_some()).map(|s| s.len).sum();
        if data.real && known > 0 && known < DAY - 3600 {
            muted(ui, &trf("Measured for {}", &[&span(known)]));
        }

        ui.add_space(6.0);
        hline(ui);
        ui.add_space(6.0);
        let Some(h) = &data.history else {
            muted(ui, "The router does not say whether the connection was up.");
            return;
        };
        let down = outages(h);
        if down.is_empty() {
            let known = day(h).known_s;
            if known > 0 {
                muted(ui, &trf("No outage seen in the {} that were measured.", &[&span(known)]));
            } else {
                muted(ui, "The router does not say whether the connection was up.");
            }
        }
        for (long, ended) in down {
            ui.horizontal(|ui| {
                dot(ui, p.bad);
                // one dropped reading marks its whole step, so the length is only an upper bound
                let text = trf("Link was down for at most {}, until {} ago", &[&span(long), &span(ended)]);
                ui.add(egui::Label::new(raw(text, fs::BASE, p.ink)).wrap());
            });
        }
        muted(ui, &trf("Each bar is {}; a shorter drop may not show.", &[&span(u64::from(h.step_s).max(bar))]));
    });
}

/// Upload up and download down over the whole day; what was not measured stays empty.
fn chart(ui: &mut Ui, st: &mut State, data: &Data) {
    let p = pal(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 130.0), Sense::click_and_drag());
    if let Some(pt) = resp.interact_pointer_pos() {
        st.tl_pos = ((pt.x - r.left()) / r.width()).clamp(0.0, 1.0);
    }
    let painter = ui.painter();
    chart_grid(painter, ui, r);
    let x_of = |ago: u64| r.right() - r.width() * (ago.min(DAY) as f32 / DAY as f32);
    if let Some(h) = &data.history {
        for s in h.steps.iter().filter(|s| s.age_s < DAY && s.up == Some(false)) {
            let shade = Rect::from_min_max(pos2(x_of(s.age_s + u64::from(h.step_s)), r.top()), pos2(x_of(s.age_s), r.bottom()));
            painter.rect_filled(shade, 0.0, p.bad.gamma_multiply(0.18));
        }
    }
    let n = columns_in(r.width());
    let bars = columns(&data.traffic, n);
    let top = bars.iter().flatten().flatten().fold(0.1f32, |a, b| a.max(*b));
    let (mid, half, w) = (r.center().y, r.height() / 2.0 - 4.0, r.width() / n as f32);
    for (i, [up, down]) in bars.iter().enumerate() {
        let x = r.left() + i as f32 * w;
        // a measured idle line still shows, as a short dash
        if let Some(u) = up {
            painter.rect_filled(Rect::from_min_max(pos2(x, mid - (half * u / top).max(1.0)), pos2(x + w - 1.0, mid)), 0.0, p.up);
        }
        if let Some(d) = down {
            painter.rect_filled(Rect::from_min_max(pos2(x, mid), pos2(x + w - 1.0, mid + (half * d / top).max(1.0))), 0.0, p.down);
        }
    }
    if data.traffic.iter().all(|s| s.up.or(s.down).is_none()) {
        let text = fit(ui, &tr("The router has not told any history yet."), fs::SM, r.width() - 8.0);
        painter.text(pos2(r.center().x, r.top() + 24.0), Align2::CENTER_CENTER, text, FontId::proportional(fs::SM), p.ink3);
    }
    if let Some(pt) = resp.hover_pos() {
        let ago = (((r.right() - pt.x) / r.width()).clamp(0.0, 1.0) as f64 * DAY as f64) as u64;
        let [up, down] = reading(&data.traffic, ago);
        chart_marker(ui.painter(), ui, pt.x, r);
        let then = crate::clock::SystemTime::now().checked_sub(std::time::Duration::from_secs(ago));
        chart_tip(ui, then.and_then(wall_clock), ago, up, down);
    }
    let x = r.left() + r.width() * st.tl_pos;
    ui.painter().line_segment([pos2(x, r.top()), pos2(x, r.bottom())], Stroke::new(2.0, p.blue));
    ui.painter().circle_filled(pos2(x, r.top()), 4.0, p.blue);
}

/// Widths of the columns: time, subject, event, details, address.
fn widths(total: f32) -> [f32; 5] {
    let time = 48.0;
    let ip = if total >= 600.0 { 108.0 } else { 0.0 };
    // what happened always shows; a narrow list leaves the details to the opened row
    let event = 118.0;
    let rest = total - 16.0 - time - ip - event;
    let subject = if total >= 480.0 { (rest * if total >= 600.0 { 0.45 } else { 0.55 }).min(250.0) } else { rest };
    [time, subject, event, rest - subject, ip]
}

/// One cell of a row: its text cut to the column.
fn cell(ui: &Ui, left: f32, y: f32, width: f32, s: &str, size: f32, color: Color32) {
    if width > 12.0 && !s.is_empty() {
        ui.painter().text(pos2(left, y), Align2::LEFT_CENTER, fit(ui, s, size, width - 10.0), FontId::proportional(size), color);
    }
}

/// The agent's "old → new": the font has no such arrow.
fn arrows(s: &str) -> String {
    s.replace('→', "»")
}

/// What a row says in each column.
struct Cells {
    subject: String,
    event: String,
    detail: String,
    ip: String,
}

fn cells(data: &Data, r: &Row) -> Cells {
    let device = device_of(data, r);
    let times = if r.times > 1 { format!(" ×{}", r.times) } else { String::new() };
    // a lease event says "who · address" or "who · old → new"
    let lease = r.category == "device" || r.category == "address";
    let (who, address) = r.detail.split_once(" · ").filter(|_| lease).unwrap_or(("", ""));
    if lease && !who.is_empty() {
        let event = match r.text.as_str() {
            "Device got an address" => tr("Got address"),
            "Address lease ended" => tr("Lease ended"),
            "Device changed its address" => tr("New address"),
            other => tr(other),
        };
        let change = address.contains('→');
        let ip = address.rsplit(' ').next().unwrap_or("").to_string();
        return Cells { subject: device.map_or(who, |d| &d.name).to_string(), event: event + &times, detail: if change { arrows(address) } else { String::new() }, ip };
    }
    match device {
        Some(d) => Cells { subject: d.name.clone(), event: tr(&r.text) + &times, detail: arrows(&r.detail), ip: d.ip.clone() },
        None => Cells { subject: tr(&r.text) + &times, event: String::new(), detail: arrows(&r.detail), ip: String::new() },
    }
}

fn events(ui: &mut Ui, st: &mut State, data: &Data, alone: bool) {
    let p = pal(ui);
    if alone {
        ui.horizontal_wrapped(|ui| {
            let names = KINDS.map(|k| k.0);
            select(ui, "event-kind", &mut st.events.kind, &names, 190.0);
        });
    }
    ui.horizontal(|ui| {
        ui.set_min_height(32.0);
        ui.label(rt("Events", fs::LG, p.ink).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            select(ui, "event-span", &mut st.events.span, &SPAN_NAMES, 120.0);
        });
    });
    if let Some(mac) = st.route_mac.clone() {
        ui.horizontal_wrapped(|ui| {
            let name = data.devices.iter().find(|d| d.mac.eq_ignore_ascii_case(&mac)).map_or(mac.as_str(), |d| &d.name);
            ui.label(raw(name, fs::MD, p.ink).strong());
            if link(ui, "All devices").clicked() {
                st.route_mac = None;
            }
        });
    }
    if let Some(why) = &data.why {
        empty(ui, why);
        return;
    }
    if data.shown.is_empty() {
        empty(ui, "No events in this time.");
    }
    let jump = st.events.jump.take();
    let chosen = ((1.0 - st.tl_pos) as f64 * DAY as f64) as u64;
    // the row the ruler points at: the nearest to the chosen moment, once one was chosen
    let active = (st.tl_pos < 1.0).then(|| data.shown.iter().enumerate().min_by_key(|(_, r)| r.ago.abs_diff(chosen)).map(|(i, _)| i)).flatten();
    let width = ui.available_width();
    let w = widths(width);
    let mut today = String::new();
    ui.spacing_mut().item_spacing.y = 0.0;
    for (i, r) in data.shown.iter().enumerate() {
        let name = day_name(r.ago);
        if name != today {
            today = name;
            header(ui, &today, data.shown[i..].iter().take_while(|x| day_name(x.ago) == today).map(|x| x.times).sum(), w);
        }
        let (rect, resp) = ui.allocate_exact_size(vec2(width, 42.0), Sense::click());
        if jump == Some(i) {
            ui.scroll_to_rect(rect, Some(egui::Align::Center));
        }
        if active == Some(i) || resp.hovered() {
            ui.painter().rect_filled(rect, 8.0, if active == Some(i) { p.selected } else { p.hover });
        }
        focus_ring(ui, rect, 8.0, &resp);
        let c = cells(data, r);
        let color = tone(ui, level_of(r));
        let y = rect.center().y;
        let mut x = rect.left() + 8.0;
        cell(ui, x, y, w[0], &clock_of(r.ago), fs::SM, p.ink3);
        x += w[0];
        let art = Rect::from_center_size(pos2(x + 13.0, y), vec2(26.0, 26.0));
        match device_of(data, r) {
            Some(d) => icons::device_art(ui.painter(), art, d.kind),
            None => {
                ui.painter().circle_filled(art.center(), 13.0, color.gamma_multiply(0.14));
                kind_icon(ui.painter(), kind_of(&r.category), art.shrink(6.0), color);
            }
        }
        // a row without a device says what happened across two columns
        let room = if c.event.is_empty() { w[1] + w[2] } else { w[1] };
        cell(ui, x + 36.0, y, room - 36.0, &c.subject, fs::BASE, p.ink);
        x += room;
        if !c.event.is_empty() {
            cell(ui, x, y, w[2], &c.event, fs::SM, color);
            x += w[2];
        }
        cell(ui, x, y, w[3], &c.detail, fs::SM, p.ink2);
        cell(ui, rect.right() - w[4], y, w[4], &c.ip, fs::SM, p.ink3);
        ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, p.hairline));
        let key = format!("{} {} {}", r.ts, r.text, r.detail);
        let open = st.events.open.as_ref() == Some(&key);
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            st.events.open = (!open).then(|| key.clone());
            if r.ago < DAY {
                st.tl_pos = 1.0 - r.ago as f32 / DAY as f32;
            }
        }
        if open {
            details(ui, st, r);
        }
    }
    ui.spacing_mut().item_spacing.y = 6.0;
    ui.add_space(10.0);
    if data.cut {
        muted(ui, "Only the newest 200 events are shown.");
    }
    if st.events.span < SPANS.len() - 1 && button(ui, "Load more days", false).clicked() {
        st.events.span += 1;
    }
}

/// The head of a day, with the names of the columns.
fn header(ui: &mut Ui, day: &str, count: usize, w: [f32; 5]) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    let y = rect.center().y;
    let left = rect.left() + 8.0;
    ui.painter().text(pos2(left, y), Align2::LEFT_CENTER, day, FontId::proportional(fs::BASE), p.ink);
    let after = left + text_width(ui, day, fs::BASE) + 10.0;
    let first = left + w[0] + w[1];
    cell(ui, after, y, first - after, &trf("{} entries", &[&count.to_string()]), fs::SM, p.ink3);
    let mut x = first;
    for (name, width) in [("Event", w[2]), ("Details", w[3])] {
        cell(ui, x, y, width, &tr(name), fs::SM, p.ink3);
        x += width;
    }
    cell(ui, rect.right() - w[4], y, w[4], &tr("IP"), fs::SM, p.ink3);
    ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, p.border));
}

fn details(ui: &mut Ui, st: &mut State, r: &Row) {
    let p = pal(ui);
    egui::Frame::new().inner_margin(egui::Margin { left: 56, right: 8, top: 6, bottom: 10 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let detail = arrows(&r.detail);
        let when = format!("{} {}", day_name(r.ago), clock_of(r.ago));
        for (name, value) in [("Time", when.as_str()), ("Details", detail.as_str()), ("MAC", r.mac.as_str())] {
            if !value.is_empty() {
                ui.horizontal_top(|ui| {
                    ui.label(rt(name, fs::SM, p.ink3));
                    ui.add(egui::Label::new(raw(value, fs::SM, p.ink)).wrap());
                });
            }
        }
        if !r.mac.is_empty() && st.route_mac.is_none() && link(ui, "Only this device").clicked() {
            st.route_mac = Some(r.mac.to_uppercase());
        }
    });
}

fn empty(ui: &mut Ui, why: &str) {
    let p = pal(ui);
    ui.vertical_centered(|ui| {
        ui.add_space(28.0);
        let (r, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 22.0, p.subtle);
        icons::draw(ui.painter(), icons::Icon::Clock, r.shrink(12.0), p.ink3);
        ui.add_space(8.0);
        muted(ui, why);
        ui.add_space(20.0);
    });
}
