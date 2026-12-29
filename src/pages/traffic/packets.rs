//! The "Packets" tab: list, detail tree and hex view.
use super::{follow, source_bar, txt, Selected, Source, TrafficState, BIG_STORE, ROW_H};
use crate::i18n::{tr, trf};
use crate::theme::{pal, Pal};
use crate::traffic::filter::{narrowed, Filter};
use crate::traffic::{dns_time, filter_fields};
use crate::traffic::{Layer, Packet, Proto};
use crate::widgets::*;
use crate::State;
use egui::{pos2, vec2, Align, Align2, Color32, FontId, Frame, Key, Layout, Margin, Modifiers, Rect, ScrollArea, Sense, TextEdit, Ui};

const TYPING_PAUSE: std::time::Duration = std::time::Duration::from_millis(400);

impl TrafficState {
    /// Re-reads the filter text and brings `shown` up to date. Returns how many
    /// rows left the top of the list because the store dropped their packets.
    fn refresh_shown(&mut self) -> usize {
        if self.filter_text != self.applied_text && !self.still_typing() {
            self.applied_text = self.filter_text.clone();
            match Filter::parse(&self.filter_text) {
                Ok(f) => {
                    self.filter = f;
                    self.filter_error = None;
                    self.shown.clear();
                    self.scanned = 0;
                    self.jump = true;
                }
                Err(e) => self.filter_error = Some(e),
            }
        }
        let packets = self.store.packets();
        let first = packets.front().map_or(u64::MAX, |p| p.seq);
        let gone = self.shown.partition_point(|&s| s < first);
        self.shown.drain(..gone);
        let start = packets.partition_point(|p| p.seq < self.scanned);
        for p in packets.iter().skip(start) {
            if self.filter.matches(p) {
                self.shown.push(p.seq);
            }
        }
        self.scanned = packets.back().map_or(self.scanned, |p| p.seq + 1);
        gone
    }

    /// Matching a field filter against a very long list takes a moment: there it waits for
    /// a pause in the typing instead of stalling every letter.
    fn still_typing(&mut self) -> bool {
        if self.store.packets().len() <= BIG_STORE {
            return false;
        }
        match &self.typed {
            Some((text, at)) if *text == self.filter_text => at.elapsed() < TYPING_PAUSE,
            _ => {
                self.typed = Some((self.filter_text.clone(), crate::clock::Instant::now()));
                true
            }
        }
    }

    pub(super) fn packet(&self, seq: u64) -> Option<&Packet> {
        let packets = self.store.packets();
        packets.get(packets.partition_point(|p| p.seq < seq)).filter(|p| p.seq == seq)
    }

    /// Moves the selection by `by` rows of the list. A selected packet that is not in the
    /// list (filtered out or dropped) counts from where it would be; without a selection it
    /// starts at the newest row, or at the first visible one when the list was scrolled.
    fn move_selection(&mut self, by: isize) {
        let Some(last) = self.shown.len().checked_sub(1) else { return };
        let row = match &self.selected {
            Some(s) => {
                let at = self.shown.partition_point(|&x| x < s.packet.seq);
                let there = self.shown.get(at) == Some(&s.packet.seq);
                // between two rows the next one down is `at` itself
                at.saturating_add_signed(if by > 0 && !there { by - 1 } else { by })
            }
            None if self.at_end => last,
            None => (self.scroll_y / ROW_H).ceil() as usize,
        };
        let seq = self.shown.get(row.min(last)).copied();
        if let Some(packet) = seq.and_then(|s| self.packet(s)).map(Selected::new) {
            self.selected = Some(packet);
            self.mark = None;
            self.reveal = true;
        }
    }

    /// Arrow keys, unless a text field or another control has the keyboard.
    pub(super) fn arrow_keys(&mut self, ui: &Ui) {
        if ui.memory(|m| m.focused().is_some()) {
            return;
        }
        let (down, up) = ui.input_mut(|i| (i.count_and_consume_key(Modifiers::NONE, Key::ArrowDown), i.count_and_consume_key(Modifiers::NONE, Key::ArrowUp)));
        if down != up {
            self.move_selection(down as isize - up as isize);
        }
    }

    /// Where the list must be scrolled to for the selected row to be seen, starting from `y`.
    pub(super) fn revealed(&self, y: f32, view_h: f32) -> Option<f32> {
        let seq = self.selected.as_ref()?.packet.seq;
        let top = self.shown.binary_search(&seq).ok()? as f32 * ROW_H;
        Some(y.min(top).max(top + ROW_H - view_h).max(0.0))
    }
}

pub(super) fn packets(ui: &mut Ui, st: &mut State) {
    Frame::new().inner_margin(Margin { left: 28, right: 28, top: 14, bottom: 12 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let p = pal(ui);
        source_bar(ui, st);
        let web = st.web;
        let t = &mut st.traffic;
        let gone = t.refresh_shown();
        if t.filter_text != t.applied_text {
            ui.ctx().request_repaint_after(TYPING_PAUSE);
        }
        t.arrow_keys(ui);
        ui.add_space(4.0);
        counters(ui, t, p);
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            // fields as tall as the button beside them
            ui.spacing_mut().interact_size.y = 32.0;
            ui.add(TextEdit::singleline(&mut t.filter_text).hint_text(tr("Display filter, e.g. dns or port 443")).desired_width((ui.available_width() - 40.0).clamp(220.0, 640.0)).align(egui::Align2::LEFT_CENTER));
            // a browser chooses itself where a download goes
            if !web {
                ui.add(TextEdit::singleline(&mut t.save_path).hint_text(tr("Save to file, e.g. ~/capture.pcap")).desired_width(220.0).align(egui::Align2::LEFT_CENTER));
            }
            if button(ui, "Save as .pcap", false).clicked() {
                t.save_file(false);
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (label, term) in CHIPS {
                if chip(ui, label, t.filter_text.trim() == term, p) {
                    t.filter_text = term.to_string();
                }
            }
            ui.add_space(8.0);
            if link(ui, "Filter help").clicked() {
                t.filter_help = !t.filter_help;
            }
            if (t.selected.is_some() || !t.at_end) && !t.shown.is_empty() && link(ui, "Jump to newest").clicked() {
                t.selected = None;
                t.mark = None;
                t.jump = true;
            }
            ui.add_space(8.0);
            ui.spacing_mut().interact_size.y = 32.0;
            // a browser chooses itself where a download goes
            if !web {
                ui.add(TextEdit::singleline(&mut t.save_path).hint_text(tr("Save to file, e.g. ~/capture.pcap")).desired_width(240.0).align(egui::Align2::LEFT_CENTER));
            }
            if button(ui, "Save as .pcap", false).clicked() {
                t.save_file(false);
            }
            if !t.filter_text.trim().is_empty() && button(ui, "Save shown as .pcap", false).clicked() {
                t.save_file(true);
            }
            if button(ui, "Export shown (CSV)", false).clicked() {
                t.export_packets();
            }
        });
        ui.horizontal_wrapped(|ui| {
            if let Some(e) = &t.filter_error {
                ui.label(txt(trf("Filter not applied: {}", &[&tr(e)]), 12.0, p.bad));
            }
            if let Some(n) = &t.note {
                ui.label(txt(n.text.clone(), 12.0, if n.bad { p.bad } else { p.ok }));
            }
        });
        if t.filter_help {
            filter_help(ui, p);
        }
        let avail = ui.available_height().max(160.0);
        let table_h = if t.selected.is_some() { (avail * 0.48).max(110.0) } else { avail };
        ui.allocate_ui(vec2(ui.available_width(), table_h), |ui| {
            ui.set_min_height(table_h);
            table(ui, t, gone, table_h, p);
        });
        if t.selected.is_some() {
            hline(ui);
            details(ui, t);
        }
    });
}

/// Ready-made filters: the label and what it puts into the filter field.
const CHIPS: [(&str, &str); 7] = [("All", ""), ("DNS", "dns"), ("TLS", "tls"), ("HTTP", "http"), ("QUIC", "quic"), ("ARP", "arp"), ("Problems", "problem")];

fn chip(ui: &mut egui::Ui, label: &str, on: bool, p: &'static Pal) -> bool {
    let (fg, bg) = if on { (p.blue, p.blue_soft) } else { (p.ink2, p.track) };
    let text = egui::RichText::new(tr(label)).size(12.0).color(fg);
    let b = egui::Button::new(text).fill(bg).stroke(egui::Stroke::NONE).corner_radius(egui::CornerRadius::same(12)).min_size(vec2(0.0, 24.0));
    ui.add(b).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// How much there is, and what is missing.
fn counters(ui: &mut Ui, t: &TrafficState, p: &'static Pal) {
    let kept = t.store.packets().len();
    let mut items = vec![
        ("Packets", kept.to_string(), p.ink),
        ("Shown", t.shown.len().to_string(), p.ink),
        ("Traffic", super::fmt_bytes(t.store.wire_bytes()), p.ink),
        ("Memory", super::fmt_bytes(t.store.memory() as u64), p.ink),
    ];
    if t.store.dropped() > 0 {
        items.push(("Old packets dropped", t.store.dropped().to_string(), p.warn));
    }
    if t.refused > 0 && t.source != Source::File {
        items.push(("Not taken in", t.refused.to_string(), p.bad));
    }
    ui.horizontal_wrapped(|ui| {
        for (name, value, color) in items {
            Frame::new().fill(p.surface).stroke(egui::Stroke::new(1.0, p.hairline)).corner_radius(egui::CornerRadius::same(10)).inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(txt(tr(name), 11.5, p.ink3));
                    ui.label(txt(value, 14.0, color).strong());
                });
            });
        }
    });
}

/// What the display filter understands: an example and what it selects.
const EXAMPLES: [(&str, &str); 7] = [
    ("dns or port 443", "A protocol or a port"),
    ("ip.src == 10.0.0.0/24", "An address or a network"),
    ("dns.name contains example", "Part of a name"),
    ("dns.rcode != 0", "A field that differs from a value"),
    ("tcp.flags.rst", "A flag that is set"),
    ("retransmission or duplicate-ack", "Packets sent again or asked for again"),
    ("not arp and len > 500", "Terms joined with and, or, not and brackets"),
];

fn filter_help(ui: &mut Ui, p: &'static Pal) {
    egui::Grid::new("filter-help").num_columns(2).spacing(vec2(18.0, 2.0)).show(ui, |ui| {
        for (example, what) in EXAMPLES {
            ui.label(txt(example, 12.0, p.ink).monospace());
            ui.label(txt(tr(what), 12.0, p.ink3));
            ui.end_row();
        }
    });
    muted(ui, "Right-click a field of a packet to filter by it.");
}

/// Column widths; "Info" takes what is left.
fn columns(width: f32) -> [f32; 7] {
    let addr = ((width - 700.0) * 0.25 + 116.0).clamp(116.0, 210.0);
    let fixed = [56.0, 76.0, addr, addr, 70.0, 56.0];
    let used: f32 = fixed.iter().sum();
    [fixed[0], fixed[1], fixed[2], fixed[3], fixed[4], fixed[5], (width - used).max(120.0)]
}

fn row_texts(ui: &Ui, rect: Rect, texts: [(&str, Color32); 7], size: f32) {
    let widths = columns(rect.width());
    let mut x = rect.left();
    for (w, (s, color)) in widths.iter().zip(texts) {
        let clip = Rect::from_min_size(pos2(x, rect.top()), vec2(w - 8.0, rect.height())).intersect(ui.clip_rect());
        ui.painter().with_clip_rect(clip).text(pos2(x + 4.0, rect.center().y), Align2::LEFT_CENTER, s, FontId::proportional(size), color);
        x += w;
    }
}

fn proto_color(p: &Pal, proto: Proto) -> Color32 {
    match proto {
        Proto::Dns | Proto::Mdns => p.blue,
        Proto::Tls | Proto::Quic | Proto::Http => p.ok,
        Proto::Arp | Proto::Dhcp | Proto::Icmp | Proto::Icmpv6 => p.warn,
        _ => p.ink2,
    }
}

fn with_port(address: String, port: Option<u16>) -> String {
    match port {
        Some(n) if address.contains(':') && address.parse::<std::net::Ipv6Addr>().is_ok() => format!("[{address}]:{n}"),
        Some(n) => format!("{address}:{n}"),
        None => address,
    }
}

/// The info line, with what the packets before it say about it in front.
fn info_of(pk: &Packet) -> std::borrow::Cow<'_, str> {
    match pk.d.mark {
        Some(m) => format!("[{}] {}", tr(m.label()), pk.d.info).into(),
        None => pk.d.info.as_str().into(),
    }
}

/// Everything known about one packet, as text for the clipboard.
fn as_text(pk: &Packet, layers: &[Layer]) -> String {
    let mut out = format!("#{} {} -> {} {} {} B\n{}\n", pk.seq, pk.d.src(), pk.d.dst(), pk.d.proto.label(), pk.raw.orig_len, info_of(pk));
    for l in layers {
        out.push_str(&format!("\n{}\n", l.name));
        for f in &l.fields {
            out.push_str(&format!("  {}: {}\n", f.name, f.value));
        }
    }
    out.push('\n');
    for (i, line) in pk.raw.data.chunks(16).enumerate() {
        let (bytes, ascii) = hex_cells(line, 16);
        out.push_str(&format!("{:04x}  {bytes} {ascii}\n", i * 16));
    }
    out
}

fn table(ui: &mut Ui, t: &mut TrafficState, gone: usize, height: f32, p: &'static Pal) {
    let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    let names = ["No.", "Time", "Source", "Destination", "Protocol", "Length", "Info"].map(tr);
    let mut h = [("", p.ink3); 7];
    for (slot, n) in h.iter_mut().zip(&names) {
        slot.0 = n;
    }
    row_texts(ui, head, h, 12.0);
    hline(ui);
    if t.shown.is_empty() {
        ui.add_space(10.0);
        muted(ui, if t.store.packets().is_empty() { "No packets yet." } else { "No packet matches the filter." });
        t.at_end = true;
        return;
    }
    let view_h = (height - ROW_H - 8.0).max(ROW_H);
    let n = t.shown.len();
    let follow = t.selected.is_none();
    // a list that followed its end would go on doing so in the file that replaces it
    let to_top = std::mem::take(&mut t.to_top);
    let mut area = ScrollArea::vertical().id_salt("packets").auto_shrink([false, false]).max_height(view_h).stick_to_bottom(follow && !to_top);
    ui.spacing_mut().item_spacing.y = 0.0;
    let kept_y = (t.scroll_y - gone as f32 * ROW_H).max(0.0);
    let reveal = std::mem::take(&mut t.reveal).then(|| t.revealed(kept_y, view_h)).flatten();
    if let Some(y) = reveal {
        t.jump = false;
        area = area.vertical_scroll_offset(y);
    } else if to_top {
        area = area.vertical_scroll_offset(0.0);
    } else if t.jump {
        t.jump = false;
        area = area.vertical_scroll_offset((n as f32 * ROW_H - view_h).max(0.0));
    } else if gone > 0 && !(follow && t.at_end) {
        // keep the rows under the pointer while old packets leave the list
        area = area.vertical_scroll_offset(kept_y);
    }
    let start = t.start_us.unwrap_or(0);
    let mut clicked = None;
    let out = area.show_rows(ui, ROW_H, n, |ui, range| {
        for i in range {
            let Some(pk) = t.shown.get(i).and_then(|&s| t.packet(s)) else { continue };
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
            let on = t.selected.as_ref().is_some_and(|s| s.packet.seq == pk.seq);
            if on || resp.hovered() {
                ui.painter().rect_filled(rect, 5.0, if on { p.selected } else { p.hover });
            } else if pk.d.problem {
                ui.painter().rect_filled(rect, 5.0, p.bad_soft);
            } else if i % 2 == 1 {
                ui.painter().rect_filled(rect, 5.0, p.hover.gamma_multiply(0.5));
            }
            let widths = columns(rect.width());
            let left = rect.left() + widths.iter().take(4).sum::<f32>();
            let color = proto_color(p, pk.d.proto);
            let pill = Rect::from_min_size(pos2(left, rect.top() + 2.0), vec2(widths[4] - 12.0, rect.height() - 4.0));
            ui.painter().rect_filled(pill, 8.0, color.gamma_multiply(0.13));
            let color_of_info = if pk.d.problem { p.bad } else if pk.d.mark.is_some() { p.warn } else { p.ink2 };
            let info = info_of(pk);
            let time = format!("{:.6}", pk.raw.ts_us.saturating_sub(start) as f64 / 1e6);
            let (no, src, dst, len) = (pk.seq.to_string(), with_port(pk.d.src(), pk.d.src_port), with_port(pk.d.dst(), pk.d.dst_port), pk.raw.orig_len.to_string());
            row_texts(ui, rect, [(&no, p.ink3), (&time, p.ink2), (&src, p.ink), (&dst, p.ink), (pk.d.proto.label(), proto_color(p, pk.d.proto)), (&len, p.ink2), (&info, color_of_info)], 12.5);
            if resp.clicked() {
                clicked = Some((on, pk.seq));
            }
        }
    });
    t.scroll_y = out.state.clamped_offset().y;
    t.at_end = out.state.clamped_offset().y + out.inner_rect.height() >= out.content_size.y - ROW_H;
    if let Some((was_on, seq)) = clicked {
        t.selected = if was_on { None } else { t.packet(seq).map(Selected::new) };
        t.mark = None;
    }
}

fn details(ui: &mut Ui, t: &mut TrafficState) {
    let p = pal(ui);
    let Some(sel) = &t.selected else { return };
    let pk = &sel.packet;
    let mut mark = t.mark;
    let mut close = false;
    let mut open_stream = false;
    let mut pick = None;
    let answered = dns_time::answer_time(t.store.packets(), pk);
    ui.horizontal(|ui| {
        ui.label(txt(trf("Packet {}", &[&pk.seq.to_string()]), 13.0, p.ink).strong());
        ui.label(txt(trf("{} bytes on the wire, {} captured", &[&pk.raw.orig_len.to_string(), &pk.raw.data.len().to_string()]), 12.0, p.ink3));
        if let Some(us) = answered {
            ui.label(txt(format!("{}: {:.1} ms", tr("Answer time"), us as f64 / 1000.0), 12.0, p.ink2));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            close = link(ui, "Close").clicked();
            ui.add_space(8.0);
            if link(ui, "Copy").clicked() {
                ui.ctx().copy_text(as_text(pk, &sel.layers));
            }
            if follow::ends(pk).is_some() {
                ui.add_space(8.0);
                open_stream = link(ui, "Follow stream").clicked();
            }
        });
    });
    let size = vec2(ui.available_width(), ui.available_height().max(90.0));
    let glyph = ui.fonts_mut(|f| f.glyph_width(&FontId::monospace(11.5), '0'));
    // offset, gap, hex, gap, ASCII
    let hex_width = |per: usize| glyph * (4 + 2 + per * 3 + 1 + per) as f32 + 14.0;
    let side = size.x >= hex_width(16) + 280.0;
    let (tree_size, hex_size) = if side {
        let hw = hex_width(16);
        (vec2(size.x - hw - 14.0, size.y), vec2(hw, size.y))
    } else {
        (vec2(size.x, size.y * 0.5 - 4.0), vec2(size.x, size.y * 0.5 - 4.0))
    };
    let per_line = if hex_size.x >= hex_width(16) { 16 } else { 8 };
    let layout = if side { Layout::left_to_right(Align::Min) } else { Layout::top_down(Align::Min) };
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.allocate_ui_with_layout(tree_size, Layout::top_down(Align::Min), |ui| {
            ui.set_min_size(tree_size);
            tree(ui, &sel.layers, &mut mark, &mut pick);
        });
        if side {
            ui.add_space(6.0);
        }
        ui.allocate_ui_with_layout(hex_size, Layout::top_down(Align::Min), |ui| {
            ui.set_min_size(hex_size);
            hex(ui, &pk.raw.data, mark, per_line);
        });
    });
    t.mark = mark;
    if let Some(term) = pick {
        t.filter_text = narrowed(&t.filter_text, &term);
    }
    if open_stream {
        t.follow_selected();
    }
    if close {
        t.selected = None;
        t.mark = None;
    }
}

fn tree(ui: &mut Ui, layers: &[Layer], mark: &mut Option<(usize, usize)>, pick: &mut Option<String>) {
    let p = pal(ui);
    ScrollArea::both().id_salt("layers").auto_shrink([false, false]).max_height(ui.available_height()).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        for (i, layer) in layers.iter().enumerate() {
            let head = egui::CollapsingHeader::new(txt(layer.name, 12.5, p.ink).strong()).id_salt(("layer", i)).default_open(true).show(ui, |ui| {
                for f in &layer.fields {
                    let on = *mark == Some(f.range);
                    let row = ui.selectable_label(on, txt(format!("{}: {}", f.name, f.value), 12.0, p.ink2));
                    if row.clicked() {
                        *mark = Some(f.range);
                    }
                    if let Some(term) = filter_fields::term(layer.name, f.name, &f.value) {
                        row.context_menu(|ui| {
                            if ui.button(tr("Filter by this")).clicked() {
                                *pick = Some(term.clone());
                                ui.close();
                            }
                            ui.label(txt(term.as_str(), 11.5, p.ink3).monospace());
                        });
                    }
                }
            });
            if head.header_response.clicked() {
                *mark = Some(layer.range);
            }
        }
        if layers.is_empty() {
            muted(ui, "Nothing in this frame could be decoded.");
        }
    });
}

/// One line of the hex view: offset, bytes, ASCII, with the marked bytes highlighted.
fn hex_line(data: &[u8], line: usize, per_line: usize, mark: Option<(usize, usize)>, p: &Pal) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let font = FontId::monospace(11.5);
    let start = line * per_line;
    let marked = |i: usize| mark.is_some_and(|(a, b)| i >= a && i < b);
    let mut add = |s: &str, color: Color32, hot: bool| {
        let background = if hot { p.blue_soft } else { Color32::TRANSPARENT };
        job.append(s, 0.0, egui::TextFormat { font_id: font.clone(), color: if hot { p.blue } else { color }, background, ..Default::default() });
    };
    add(&format!("{start:04x}  "), p.ink3, false);
    for k in 0..per_line {
        let i = start + k;
        match data.get(i) {
            Some(b) => {
                add(&format!("{b:02x}"), p.ink, marked(i));
                add(" ", p.ink, marked(i) && marked(i + 1) && k + 1 < per_line);
            }
            None => add("   ", p.ink, false),
        }
    }
    add(" ", p.ink, false);
    for (k, &b) in data.iter().skip(start).take(per_line).enumerate() {
        let c = if (0x20..0x7f).contains(&b) { b as char } else { '.' };
        add(c.encode_utf8(&mut [0; 4]), p.ink2, marked(start + k));
    }
    job
}

/// The bytes of one line as hex pairs and as printable ASCII, padded to `per_line`.
pub(super) fn hex_cells(line: &[u8], per_line: usize) -> (String, String) {
    let mut bytes: String = line.iter().map(|b| format!("{b:02x} ")).collect();
    bytes.extend(std::iter::repeat_n("   ", per_line.saturating_sub(line.len())));
    (bytes, line.iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }).collect())
}

fn hex(ui: &mut Ui, data: &[u8], mark: Option<(usize, usize)>, per_line: usize) {
    let p = pal(ui);
    ScrollArea::both().id_salt("hex").auto_shrink([false, false]).max_height(ui.available_height()).show_rows(ui, 15.0, data.len().div_ceil(per_line), |ui, range| {
        for line in range {
            ui.add(egui::Label::new(hex_line(data, line, per_line, mark, p)).extend());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selecting_a_stored_packet_reads_its_layers() {
        let mut t = TrafficState::default();
        for raw in crate::traffic::sample::packets(1_000_000_000, 1_001_000_000) {
            t.push(raw);
        }
        let selected = t.packet(1).map(Selected::new).expect("first packet");
        assert_eq!(selected.layers.first().map(|l| l.name), Some("Ethernet"));
        assert_eq!(selected.layers, crate::traffic::dissect::layers(&selected.packet.raw.data));
    }

    #[test]
    fn a_packet_copies_as_text_and_ports_read_well() {
        let mut t = TrafficState::default();
        for raw in crate::traffic::sample::packets(1_000_000_000, 1_001_000_000) {
            t.push(raw);
        }
        let s = t.packet(1).map(Selected::new).expect("first packet");
        let text = as_text(&s.packet, &s.layers);
        assert!(text.contains("Ethernet") && text.contains("0000  "), "{text}");
        assert_eq!(with_port("192.0.2.1".into(), Some(80)), "192.0.2.1:80");
        assert_eq!(with_port("2001:db8::1".into(), Some(80)), "[2001:db8::1]:80");
        assert_eq!(with_port("02:00:00:00:00:01".into(), None), "02:00:00:00:00:01");
        for (_, term) in CHIPS {
            assert!(Filter::parse(term).is_ok());
        }
        assert!(Filter::parse("problem").is_ok_and(|f| t.store.packets().iter().all(|p| f.matches(p) == p.d.problem)));
        let csv = crate::traffic::insight::packets_csv(t.store.packets().iter());
        assert_eq!(csv.lines().count(), t.store.packets().len() + 1);
    }

    #[test]
    fn every_filter_example_is_valid() {
        for (example, _) in EXAMPLES {
            assert!(Filter::parse(example).is_ok(), "{example}");
        }
    }

    #[test]
    fn help_problem_rows_and_answer_time_draw() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, false);
        let mut sim = crate::sim::Sim::new();
        let mut st = State { sample: true, ..State::default() };
        st.traffic.filter_help = true;
        for raw in crate::traffic::sample::packets(1_000_000_000, 1_300_000_000) {
            st.traffic.push(raw);
        }
        st.traffic.sample_until = Some(u64::MAX);
        for _ in 0..3 {
            sim.time += 1.0;
            let _ = crate::draw_frame(&ctx, egui::RawInput::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| packets(ui, &mut st));
            });
            let answer = st.traffic.store.packets().iter().find(|p| p.d.problem && p.d.proto == Proto::Dns).map(|p| p.seq);
            st.traffic.selected = answer.and_then(|s| st.traffic.packet(s)).map(Selected::new);
        }
        assert!(st.traffic.selected.is_some(), "the sample data has a failed name lookup");
    }

    /// Right-clicks a field and takes "Filter by this" from the menu, with real pointer events.
    #[test]
    fn a_right_click_on_a_field_offers_its_filter_term() {
        use egui::{Event, PointerButton, Pos2, RawInput};
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, false);
        let layers = [Layer { name: "UDP", range: (0, 8), fields: vec![crate::traffic::Field { name: "Destination port", value: "53".into(), range: (2, 4) }] }];
        let (mut mark, mut pick) = (None, None);
        let mut frame = |events: Vec<Event>, pick: &mut Option<String>| {
            let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))), events, ..Default::default() };
            let _ = crate::draw_frame(&ctx, input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| tree(ui, &layers, &mut mark, pick));
            });
        };
        let click = |at: Pos2, button| {
            let press = |pressed| Event::PointerButton { pos: at, button, pressed, modifiers: Modifiers::NONE };
            [vec![Event::PointerMoved(at)], vec![press(true)], vec![press(false)], vec![], vec![]]
        };
        // the rows and the menu are wherever the theme puts them: try places until one gives a term
        let places = (10..120).step_by(6).flat_map(|row| (6..60).step_by(6).map(move |down| (row as f32, down as f32)));
        for (row, down) in places {
            let field = Pos2::new(60.0, row);
            // a click far away closes what the last try left open
            for events in click(Pos2::new(390.0, 290.0), PointerButton::Primary).into_iter().chain(click(field, PointerButton::Secondary)) {
                frame(events, &mut pick);
            }
            if egui::Popup::is_any_open(&ctx) {
                for events in click(field + vec2(30.0, down), PointerButton::Primary) {
                    frame(events, &mut pick);
                }
            }
            if pick.is_some() {
                break;
            }
        }
        assert_eq!(pick.as_deref(), Some("udp.dstport == 53"));
    }

    #[test]
    fn hex_line_shows_offset_and_ascii() {
        let data: Vec<u8> = (b'a'..b'a' + 20).collect();
        let line = hex_line(&data, 1, 16, Some((16, 18)), &crate::theme::LIGHT);
        assert!(line.text.starts_with("0010  71 72 "));
        assert!(line.text.ends_with("qrst"));
    }
}
