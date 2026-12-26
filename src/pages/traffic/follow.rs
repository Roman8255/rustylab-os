//! "Follow stream": one TCP connection put back together, in place of the tab it was
//! opened from. The bytes come from strangers, so they are escaped and never translated.
use super::packets::hex_cells;
use super::{cell, fmt_bytes, fmt_opt, label_cell, txt, Selected, TrafficState, ROW_H};
use crate::i18n::{current, tr, trf};
use crate::theme::{pal, Pal};
use crate::traffic::exchanges::{exchanges, Exchange, MAX_EXCHANGES};
use crate::traffic::flows::Store;
use crate::traffic::follow::{follow, is_between, Conversation, FOLLOW_BYTES, MAX_MARKS};
use crate::traffic::streams::End;
use crate::traffic::{Packet, Transport};
use crate::widgets::*;
use crate::State;
use egui::{vec2, Align, Color32, FontId, Frame, Label, Layout, Margin, Rect, RichText, ScrollArea, Sense, Ui};
use std::net::SocketAddr;

/// What one view keeps of its connection: as much as the packet store.
const KEPT_PACKETS: usize = 5000;
const KEPT_BYTES: usize = 8 << 20;
/// A fast download brings packets on every frame; it is put together again this often.
const REBUILD_S: f64 = 0.25;
const LINE_H: f32 = 16.0;
const FONT: f32 = 11.5;
/// Space for the coloured bar left of each line.
const INDENT: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Starts a piece of one direction: who, how much, when.
    Head,
    Data,
    /// Goes on with the line above, which did not fit into the width.
    More,
    /// A TLS record.
    Record,
    /// Missing bytes or a marked packet.
    Note,
}

/// One line of the stream as it is shown and copied.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    kind: Kind,
    /// Sent by the device (blue); otherwise received (green).
    sent: bool,
    text: String,
    /// The packet a note is about.
    packet: Option<u64>,
}

/// What the rows depend on besides the stream itself.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    hex: bool,
    /// 0: both directions, 1: sent, 2: received.
    side: usize,
    /// Characters that fit into one line.
    columns: usize,
    language: usize,
}

pub(super) struct Follow {
    /// The tab the view stands in for.
    pub(super) tab: usize,
    ends: (End, End),
    /// A packet of the connection: the same ports can be used again.
    around: u64,
    /// The end that belongs to the device, when known.
    device: Option<End>,
    name: Option<String>,
    /// Copies, so the view stays whole when the store drops the packets.
    packets: Vec<Packet>,
    bytes: usize,
    /// `packets` reached its limit.
    full: bool,
    /// First sequence number of the store not yet looked at.
    checked: u64,
    /// Packets came that `talk` does not know yet.
    stale: bool,
    built_at: f64,
    builds: usize,
    talk: Conversation,
    http: Vec<Exchange>,
    tls: bool,
    tls_name: Option<String>,
    hex: bool,
    side: usize,
    rows: Vec<Row>,
    look: Option<Look>,
}

impl Follow {
    /// The connection between `a` and `b` that packet `around` belongs to. `extra` is a
    /// packet of it that the store may have dropped already.
    fn new(store: &Store, (a, b): (End, End), around: u64, extra: Option<&Packet>, tab: usize) -> Option<Follow> {
        let first = store.packets().front().map_or(u64::MAX, |p| p.seq);
        let packets: Vec<Packet> = extra.filter(|p| p.seq < first && is_between(p, a, b)).cloned().into_iter().collect();
        let flow = store.flows().into_iter().find(|f| {
            let ends = ((f.local, f.local_port), (f.remote, f.remote_port));
            f.transport == Transport::Tcp && (ends == (a, b) || ends == (b, a))
        });
        let bytes = packets.iter().map(|p| p.raw.data.len()).sum();
        let mut packets = Kept { packets, bytes, full: false };
        for p in store.packets().iter().filter(|p| is_between(p, a, b)) {
            packets.add(p);
        }
        let talk = follow(packets.packets.iter(), a, b, around)?;
        let mut f = Follow {
            tab,
            ends: (a, b),
            around,
            device: flow.as_ref().map(|f| (f.local, f.local_port)),
            name: flow.and_then(|f| f.name),
            packets: packets.packets,
            bytes: packets.bytes,
            full: packets.full,
            checked: store.next_seq(),
            stale: false,
            built_at: 0.0,
            builds: 0,
            talk,
            http: Vec::new(),
            tls: false,
            tls_name: None,
            hex: false,
            side: 0,
            rows: Vec::new(),
            look: None,
        };
        f.read();
        Some(f)
    }

    /// Takes in the new packets of this connection; without any nothing is done.
    fn update(&mut self, store: &Store, now: f64) {
        let start = store.packets().partition_point(|p| p.seq < self.checked);
        let (a, b) = self.ends;
        let mut kept = Kept { packets: std::mem::take(&mut self.packets), bytes: self.bytes, full: self.full };
        for p in store.packets().iter().skip(start).filter(|p| is_between(p, a, b)) {
            self.stale |= kept.add(p);
        }
        (self.packets, self.bytes, self.full) = (kept.packets, kept.bytes, kept.full);
        self.checked = store.next_seq();
        if self.stale && (now - self.built_at).abs() >= REBUILD_S {
            self.stale = false;
            self.built_at = now;
            if let Some(talk) = follow(self.packets.iter(), a, b, self.around) {
                self.talk = talk;
                self.read();
            }
        }
    }

    /// Everything that follows from a newly put together stream.
    fn read(&mut self) {
        self.builds += 1;
        self.look = None;
        self.http = exchanges(&self.talk);
        self.tls = self.talk.chunks.iter().any(|c| c.tls);
        if self.tls {
            self.tls_name = self.talk.tls_name();
        }
    }

    /// Whether what the client says is what the device sends.
    fn client_is_device(&self) -> bool {
        self.device.is_none_or(|d| d == self.talk.client)
    }

    fn lay_out(&mut self, look: Look) {
        if self.look != Some(look) {
            self.look = Some(look);
            self.rows = rows(&self.talk, self.client_is_device(), look);
        }
    }

    /// The shown lines; what was only broken to fit the width is whole again.
    fn text(&self) -> String {
        let mut out = String::new();
        for (i, r) in self.rows.iter().enumerate() {
            if i > 0 && r.kind != Kind::More {
                out.push('\n');
            }
            out.push_str(&r.text);
        }
        out
    }

    /// The display filter that leaves only this connection.
    fn filter(&self) -> String {
        let (a, b) = self.ends;
        format!("tcp and ip {} and port {} and ip {} and port {}", a.0, a.1, b.0, b.1)
    }
}

/// Packets up to the limits. Later ones are left out, so the beginning stays.
struct Kept {
    packets: Vec<Packet>,
    bytes: usize,
    full: bool,
}

impl Kept {
    fn add(&mut self, p: &Packet) -> bool {
        self.full |= self.packets.len() >= KEPT_PACKETS || self.bytes.saturating_add(p.raw.data.len()) > KEPT_BYTES;
        if !self.full {
            self.bytes += p.raw.data.len();
            self.packets.push(p.clone());
        }
        !self.full
    }
}

/// `c` as itself if it can be seen, otherwise as an escape: control characters, invisible
/// ones and those that turn the direction of the text around.
fn push_visible(out: &mut String, c: char) {
    match c {
        '"' | '\'' | '\\' => out.push(c),
        _ => out.extend(c.escape_debug()),
    }
}

/// The lines of some bytes, at most `columns` characters each; `true` for the rest of a
/// line that was too long. Bytes that are not UTF-8 become `\xNN`.
fn text_lines(data: &[u8], columns: usize) -> Vec<(bool, String)> {
    let columns = columns.max(8);
    let mut out = Vec::new();
    let mut lines: Vec<&[u8]> = data.split(|&b| b == b'\n').collect();
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    for line in lines {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let (mut text, mut width, mut more) = (String::new(), 0, false);
        let mut piece = String::new();
        let mut put = |piece: &mut String| {
            let n = piece.chars().count();
            if width + n > columns && width > 0 {
                out.push((more, std::mem::take(&mut text)));
                (width, more) = (0, true);
            }
            width += n;
            text.push_str(piece);
            piece.clear();
        };
        for part in line.utf8_chunks() {
            for c in part.valid().chars() {
                push_visible(&mut piece, c);
                put(&mut piece);
            }
            for b in part.invalid() {
                piece.push_str(&format!("\\x{b:02x}"));
                put(&mut piece);
            }
        }
        out.push((more, text));
    }
    out
}

fn rows(c: &Conversation, client_is_device: bool, look: Look) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::new();
    let wanted = |sent: bool| look.side == 0 || (look.side == 1) == sent;
    let per_line = if look.columns >= hex_columns(16) { 16 } else { 8 };
    let marks = |out: &mut Vec<Row>, at: usize| {
        // many of one kind at one place make one line
        let mut here: Vec<(crate::traffic::follow::Mark, bool, u64, usize)> = Vec::new();
        let start = c.marks.partition_point(|m| m.at < at);
        for m in c.marks.iter().skip(start).take_while(|m| m.at == at) {
            match here.iter_mut().find(|h| (h.0, h.1) == (m.mark, m.client)) {
                Some(h) => h.3 += 1,
                None => here.push((m.mark, m.client, m.seq, 1)),
            }
        }
        for (mark, client, seq, n) in here {
            let sent = client == client_is_device;
            let label = tr(mark.label());
            let text = match n {
                1 => trf("{}: packet {}", &[&label, &seq.to_string()]),
                _ => trf("{}: {} packets, the first is {}", &[&label, &n.to_string(), &seq.to_string()]),
            };
            if wanted(sent) {
                out.push(Row { kind: Kind::Note, sent, text, packet: Some(seq) });
            }
        }
    };
    marks(&mut out, 0);
    // position in the stream of each direction
    let mut position = [0u64; 2];
    for (i, chunk) in c.chunks.iter().enumerate() {
        let sent = chunk.client == client_is_device;
        let [a, b] = &mut position;
        let at = if chunk.client { a } else { b };
        *at = at.saturating_add(chunk.gap);
        let start = *at;
        *at = at.saturating_add(chunk.data.len() as u64);
        if wanted(sent) {
            let mut add = |kind, text| out.push(Row { kind, sent, text, packet: None });
            if chunk.gap > 0 {
                add(Kind::Note, trf("{} bytes are missing here", &[&chunk.gap.to_string()]));
            }
            let time = chunk.ts_us.saturating_sub(c.start_us) as f64 / 1e6;
            add(Kind::Head, format!("{} · {} · {time:.6} s", tr(if sent { "Sent" } else { "Received" }), fmt_bytes(chunk.data.len() as u64)));
            if chunk.tls {
                for r in &chunk.records {
                    add(Kind::Record, format!("TLS {} · {}", r.label(), fmt_bytes(u64::from(r.len))));
                }
                if chunk.records.is_empty() {
                    add(Kind::Record, tr("Encrypted, no record begins here"));
                }
            } else if look.hex {
                for (n, line) in chunk.data.chunks(per_line).enumerate() {
                    let (bytes, ascii) = hex_cells(line, per_line);
                    add(Kind::Data, format!("{:08x}  {bytes} {ascii}", start.saturating_add((n * per_line) as u64)));
                }
            } else {
                for (more, text) in text_lines(&chunk.data, look.columns) {
                    add(if more { Kind::More } else { Kind::Data }, text);
                }
            }
        }
        marks(&mut out, i + 1);
    }
    for (client, missing) in [true, false].into_iter().zip(c.missing_end) {
        let sent = client == client_is_device;
        if missing > 0 && wanted(sent) {
            let text = trf("{} bytes are missing at the end", &[&missing.to_string()]);
            out.push(Row { kind: Kind::Note, sent, text, packet: None });
        }
    }
    out
}

/// Width of a hex line: offset, gap, bytes, gap, ASCII.
fn hex_columns(per_line: usize) -> usize {
    8 + 2 + per_line * 3 + 1 + per_line
}

fn millis(us: Option<u64>) -> String {
    us.map_or_else(|| "—".into(), |us| format!("{:.1} ms", us as f64 / 1e3))
}

fn address(e: End) -> String {
    SocketAddr::from(e).to_string()
}

impl TrafficState {
    /// Opens the view for the connection between two ends in place of tab `tab`. Without
    /// `packet` it is the connection they had last.
    pub(super) fn follow_stream(&mut self, a: End, b: End, packet: Option<&Packet>, tab: usize) {
        let last = || self.store.packets().iter().rev().find(|p| is_between(p, a, b)).map(|p| p.seq);
        let Some(around) = packet.map(|p| p.seq).or_else(last) else { return };
        self.follow = Follow::new(&self.store, (a, b), around, packet, tab);
    }

    /// Opens the view for the selected packet.
    pub(super) fn follow_selected(&mut self) {
        let Some(packet) = self.selected.as_ref().map(|s| s.packet.clone()) else { return };
        if let Some((a, b)) = ends(&packet) {
            self.follow_stream(a, b, Some(&packet), 0);
        }
    }

    /// Leaves the view with only its connection in the packet list.
    fn show_only(&mut self, f: &Follow) {
        self.filter_text = f.filter();
        self.reveal = true;
    }

    /// Selects a packet of the view; the store may not have it any more.
    fn show_packet(&mut self, f: &Follow, seq: u64) {
        self.selected = f.packets.iter().find(|p| p.seq == seq).map(Selected::new);
        self.mark = None;
        self.reveal = true;
    }
}

/// The two ends of a TCP packet, which is what can be followed.
pub(super) fn ends(p: &Packet) -> Option<(End, End)> {
    p.d.tcp?;
    Some(((p.d.src_ip?, p.d.src_port?), (p.d.dst_ip?, p.d.dst_port?)))
}

enum Action {
    Back,
    Only,
    Packet(u64),
}

/// Draws the view if one is open in this tab; `false` when the tab itself is to be drawn.
pub(super) fn show(ui: &mut Ui, st: &mut State, tab: usize) -> bool {
    let t = &mut st.traffic;
    let Some(mut f) = t.follow.take_if(|f| f.tab == tab) else { return false };
    f.update(&t.store, ui.input(|i| i.time));
    if f.stale {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(REBUILD_S));
    }
    let failed = t.note.as_ref().filter(|n| n.bad).map(|n| n.text.clone());
    let mut action = None;
    let view_h = ui.available_height() - 14.0;
    ScrollArea::vertical().id_salt("follow").auto_shrink([false, false]).show(ui, |ui| {
        let top = ui.cursor().top();
        Frame::new().inner_margin(Margin { left: 28, right: 28, top: 14, bottom: 12 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(text) = failed {
                ui.label(txt(text, 12.0, pal(ui).bad));
            }
            head(ui, &f, &mut action);
            facts(ui, &f);
            requests(ui, &f);
            ui.add_space(8.0);
            controls(ui, &mut f);
            // as if not scrolled, so that the height does not depend on the position
            let above = ui.cursor().top() - top;
            stream(ui, &mut f, (view_h - above).max(200.0), &mut action);
        });
    });
    match action {
        None => {
            t.follow = Some(f);
            return true;
        }
        Some(Action::Back) => t.reveal = true,
        Some(Action::Only) => t.show_only(&f),
        Some(Action::Packet(seq)) => t.show_packet(&f, seq),
    }
    if !matches!(action, Some(Action::Back)) {
        st.tab[st.module.idx()] = 0;
    }
    ui.ctx().request_repaint();
    true
}

fn head(ui: &mut Ui, f: &Follow, action: &mut Option<Action>) {
    let p = pal(ui);
    ui.horizontal_wrapped(|ui| {
        if button(ui, if f.tab == 0 { "Back to packets" } else { "Back to connections" }, false).clicked() {
            *action = Some(Action::Back);
        }
        if button(ui, "Show only this connection", false).clicked() {
            *action = Some(Action::Only);
        }
        if button(ui, "Copy", false).on_hover_text(tr("Copies the stream as it is shown")).clicked() {
            ui.ctx().copy_text(f.text());
        }
    });
    ui.add_space(6.0);
    let title = f.name.clone().unwrap_or_else(|| address(f.talk.server));
    ui.add(Label::new(txt(title, 16.0, p.ink).strong()).truncate());
    let (client, server) = (f.talk.client, f.talk.server);
    let [up, down] = f.talk.wire;
    let ((from, sent), (to, received)) = if f.client_is_device() { ((client, up), (server, down)) } else { ((server, down), (client, up)) };
    ui.horizontal_wrapped(|ui| {
        dot(ui, p.up);
        ui.label(txt(trf("Sent by {} ({})", &[&address(from), &fmt_bytes(sent)]), 12.5, p.up));
        ui.add_space(8.0);
        dot(ui, p.down);
        ui.label(txt(trf("Received from {} ({})", &[&address(to), &fmt_bytes(received)]), 12.5, p.down));
    });
}

fn facts(ui: &mut Ui, f: &Follow) {
    let p = pal(ui);
    let c = &f.talk;
    ui.horizontal_wrapped(|ui| {
        let say = |ui: &mut Ui, text: String, color: Color32| {
            ui.label(txt(text, 12.0, color));
            ui.add_space(6.0);
        };
        say(ui, trf("{} packets", &[&c.packets.to_string()]), p.ink2);
        let handshake = trf("Handshake: {} (server {}, client {})", &[&millis(c.rtt.total_us()), &millis(c.rtt.server_us), &millis(c.rtt.device_us)]);
        say(ui, handshake, p.ink2);
        say(ui, trf("First answer after {}", &[&millis(c.first_answer_us())]), p.ink2);
        let counts = [
            (c.retransmissions, "Retransmissions: {}"),
            (c.out_of_order, "Out of order: {}"),
            (c.duplicate_acks, "Duplicate ACKs: {}"),
            (c.resets, "Resets: {}"),
        ];
        for (n, label) in counts.into_iter().filter(|x| x.0 > 0) {
            say(ui, trf(label, &[&n.to_string()]), p.warn);
        }
    });
    let warn = |ui: &mut Ui, text: String| {
        ui.label(txt(text, 12.0, p.warn));
    };
    if c.start_missing {
        warn(ui, tr("The beginning of the connection was not captured or is no longer kept, so requests cannot be matched with answers."));
    }
    if c.cut {
        warn(ui, trf("The stream is longer: only its first {} KB are shown.", &[&(FOLLOW_BYTES / 1024).to_string()]));
    }
    if f.full {
        warn(ui, trf("The connection has more packets: only the first {} are used.", &[&f.packets.len().to_string()]));
    }
    if c.retransmissions + c.out_of_order + c.duplicate_acks + c.resets > c.marks.len() {
        warn(ui, trf("Only the first {} marked packets are shown in the stream.", &[&MAX_MARKS.to_string()]));
    }
    if f.tls {
        ui.add_space(6.0);
        card(ui, |ui| {
            ui.label(rt("The content is encrypted. Only the sizes and the start of the handshake can be read.", 13.0, p.ink));
            ui.horizontal_wrapped(|ui| {
                let unknown = || tr("not seen");
                ui.label(txt(trf("Server name: {}", &[&f.tls_name.clone().unwrap_or_else(unknown)]), 12.5, p.ink2));
                ui.add_space(8.0);
                ui.label(txt(trf("TLS version: {}", &[&c.tls_version.clone().unwrap_or_else(unknown)]), 12.5, p.ink2));
                ui.add_space(8.0);
                let records: usize = c.chunks.iter().map(|x| x.records.len()).sum();
                ui.label(txt(trf("TLS records: {}", &[&records.to_string()]), 12.5, p.ink2));
            });
        });
    }
}

/// The HTTP requests, each with its answer.
fn requests(ui: &mut Ui, f: &Follow) {
    if f.http.is_empty() {
        return;
    }
    let p = pal(ui);
    ui.add_space(8.0);
    let gap = 4.0 * ui.spacing().item_spacing.x;
    let fixed = [70.0, 170.0, 90.0, 90.0];
    let path = (ui.available_width() - gap - fixed.iter().sum::<f32>() - 10.0).max(120.0);
    let line = |ui: &mut Ui, texts: [RichText; 5]| {
        ui.horizontal(|ui| {
            let [method, target, status, time, size] = texts;
            let [w0, w2, w3, w4] = fixed;
            for (w, text) in [(w0, method), (path, target), (w2, status), (w3, time), (w4, size)] {
                label_cell(ui, w, text);
            }
        });
    };
    ui.spacing_mut().item_spacing.y = 0.0;
    line(ui, ["Method", "Path", "Status", "Answer time", "Size"].map(|s| rt(s, 12.0, p.ink3)));
    hline(ui);
    let height = (f.http.len() as f32 * ROW_H).min(ROW_H * 5.0);
    ScrollArea::vertical().id_salt("requests").auto_shrink([false, false]).max_height(height).min_scrolled_height(height).show_rows(ui, ROW_H, f.http.len(), |ui, range| {
        for x in f.http.iter().skip(range.start).take(range.len()) {
            let (status, color) = match x.status {
                None => (tr("no answer seen"), p.ink3),
                Some(s) => (format!("{s} {}", x.reason), if s >= 400 { p.bad } else { p.ok }),
            };
            // a proxy request has the host in its target already
            let target = if x.target.starts_with('/') { format!("{}{}", x.host, x.target) } else { x.target.clone() };
            line(ui, [txt(x.method.clone(), 12.5, p.ink), txt(target, 12.5, p.ink), txt(status, 12.5, color), txt(millis(x.time_us), 12.5, p.ink2), txt(fmt_opt(x.bytes), 12.5, p.ink2)]);
        }
    });
    if f.http.len() >= MAX_EXCHANGES {
        ui.label(txt(trf("At most {} requests are listed.", &[&MAX_EXCHANGES.to_string()]), 12.0, p.warn));
    }
}

fn controls(ui: &mut Ui, f: &mut Follow) {
    ui.spacing_mut().item_spacing.y = 6.0;
    ui.horizontal_wrapped(|ui| {
        // encrypted bytes are shown in neither way
        if f.talk.chunks.iter().any(|c| !c.tls) {
            let mut mode = usize::from(f.hex);
            ui.push_id("mode", |ui| seg(ui, &mut mode, &["Text", "Hex"], false));
            f.hex = mode == 1;
        }
        ui.push_id("side", |ui| seg(ui, &mut f.side, &["Both directions", "Sent", "Received"], false));
    });
}

fn row_color(p: &Pal, r: &Row) -> Color32 {
    match r.kind {
        Kind::Head => p.ink3,
        Kind::Note => p.warn,
        Kind::Data | Kind::More | Kind::Record if r.sent => p.up,
        Kind::Data | Kind::More | Kind::Record => p.down,
    }
}

fn stream(ui: &mut Ui, f: &mut Follow, height: f32, action: &mut Option<Action>) {
    let p = pal(ui);
    let font = FontId::monospace(FONT);
    let glyph = ui.fonts_mut(|x| x.glyph_width(&font, '0')).max(1.0);
    let columns = ((ui.available_width() - INDENT - 14.0) / glyph).clamp(20.0, 220.0) as usize;
    f.lay_out(Look { hex: f.hex, side: f.side, columns, language: current() });
    if f.rows.is_empty() {
        cell(ui, ui.available_width(), |ui| muted(ui, "No data was sent in this connection yet."));
        return;
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    ScrollArea::both().id_salt(("stream", f.hex, f.side)).auto_shrink([false, false]).max_height(height).min_scrolled_height(height).show_rows(ui, LINE_H, f.rows.len(), |ui, range| {
        for r in f.rows.iter().skip(range.start).take(range.len()) {
            ui.allocate_ui_with_layout(vec2(ui.available_width(), LINE_H), Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_height(LINE_H);
                ui.spacing_mut().item_spacing.x = 0.0;
                let (bar, _) = ui.allocate_exact_size(vec2(INDENT, LINE_H), Sense::hover());
                ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(3.0, LINE_H)), 0.0, if r.sent { p.up } else { p.down });
                let text = RichText::new(r.text.as_str()).font(font.clone()).color(row_color(p, r));
                let Some(seq) = r.packet else {
                    ui.add(Label::new(text).extend());
                    return;
                };
                let note = ui.add(Label::new(text.underline()).extend().sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                if note.on_hover_text(tr("Show this packet")).clicked() {
                    *action = Some(Action::Packet(seq));
                }
            });
        }
    });
}

#[cfg(test)]
#[path = "follow_tests.rs"]
mod tests;
