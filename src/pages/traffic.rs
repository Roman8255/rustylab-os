//! Traffic inspector page: tabs "Packets", "Connections", "Statistics".
use super::body;
use crate::i18n::{tr, trf};
use crate::icons;
use crate::sim::Sim;
use crate::theme::{pal, Pal};
use crate::traffic::filter::Filter;
use crate::traffic::flows::{self, DeviceActivity, Store};
use crate::traffic::remote::{Remote, RemoteCmd, RemoteMsg};
use crate::traffic::{conntrack, pcap, sample, Flow, Packet, Proto};
use crate::widgets::*;
use crate::State;
use egui::{pos2, vec2, Align, Align2, Color32, FontId, Frame, Layout, Margin, Rect, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::IpAddr;

/// How much sample traffic is already there when the page is first opened.
const SAMPLE_BACKLOG_US: u64 = 30_000_000;
/// Most packets taken from one pcap file (the store keeps no more than this).
const FILE_PACKETS: usize = 5000;
/// Larger files are refused: the whole file is read into memory.
const FILE_BYTES: u64 = 64 << 20;
const ROW_H: f32 = 22.0;
/// Flows listed per device before "Show all".
const FLOWS_SHOWN: usize = 6;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Source {
    #[default]
    Sample,
    Agent,
    File,
}

/// Outcome of the last open or save, already translated.
struct Note {
    text: String,
    bad: bool,
}

#[derive(Default)]
struct Link {
    remote: Option<Remote>,
    /// A status has arrived since "Connect".
    answered: bool,
    running: bool,
    error: Option<String>,
}

/// Everything the page remembers between frames.
#[derive(Default)]
pub struct TrafficState {
    store: Store,
    source: Source,
    /// The user picked the source; otherwise it follows the router connection.
    chosen: bool,
    /// Sample traffic has been generated up to here.
    sample_until: Option<u64>,
    /// Time of the first packet since the store was cleared; the "Time" column counts from it.
    start_us: Option<u64>,
    /// Agent address typed by the user; `None` follows the router address.
    url: Option<String>,
    password: String,
    link: Link,
    open_path: String,
    save_path: String,
    note: Option<Note>,
    filter_text: String,
    applied_text: String,
    filter: Filter,
    filter_error: Option<String>,
    /// Sequence numbers of the kept packets that match the filter.
    shown: Vec<u64>,
    /// First sequence number not yet checked against the filter.
    scanned: u64,
    /// A copy, so the details stay when the store drops the packet.
    selected: Option<Packet>,
    /// Highlighted bytes of the selected packet.
    mark: Option<(usize, usize)>,
    scroll_y: f32,
    at_end: bool,
    jump: bool,
    /// Devices whose flow list is shown in full.
    expanded: HashSet<IpAddr>,
    flow_cache: Option<FlowCache>,
}

struct FlowCache {
    key: (u64, usize, u64),
    flows: Vec<Flow>,
    devices: Vec<DeviceActivity>,
}

/// The kernel's connection table of the connected router, if it sends one.
fn kernel_table(sim: &Sim) -> Option<&str> {
    sim.real.as_ref()?.snap.conntrack.as_deref()
}

/// Agent address next to the router address: same host, port 4180.
fn default_agent_url(router: &str) -> String {
    let rest = router.trim();
    let rest = rest.split_once("://").map_or(rest, |x| x.1);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |x| x.1);
    let host = if host.starts_with('[') {
        host.find(']').map_or(host, |i| &host[..=i])
    } else if host.matches(':').count() > 1 {
        return format!("http://[{host}]:4180"); // bare IPv6 address
    } else {
        host.split(':').next().unwrap_or("")
    };
    format!("http://{}:4180", if host.is_empty() { "192.168.1.1" } else { host })
}

fn expand_home(path: &str) -> std::path::PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => std::path::Path::new(&home).join(rest),
        _ => path.into(),
    }
}

impl TrafficState {
    /// Forget all packets and everything derived from them.
    fn reset(&mut self) {
        self.store.clear();
        self.sample_until = None;
        self.start_us = None;
        self.shown.clear();
        self.scanned = 0;
        self.selected = None;
        self.mark = None;
        self.flow_cache = None;
        self.expanded.clear();
        self.jump = true;
    }

    fn set_source(&mut self, s: Source) {
        if self.source != s {
            self.source = s;
            self.link = Link::default();
            self.note = None;
            self.reset();
        }
    }

    fn push(&mut self, raw: crate::traffic::RawPacket) {
        self.start_us.get_or_insert(raw.ts_us);
        self.store.push(raw);
    }

    /// Takes in new packets from the current source. Cheap; safe to call every frame.
    pub fn poll(&mut self, sim: &Sim, live: bool) {
        // sample data must never pass for a real router's traffic
        if sim.real.is_some() && self.source == Source::Sample {
            self.set_source(Source::Agent);
            self.chosen = false;
        } else if sim.real.is_none() && !self.chosen && self.source == Source::Agent && self.link.remote.is_none() {
            self.set_source(Source::Sample);
        }
        if self.source == Source::Sample {
            let now = (sim.time.max(0.0) * 1e6) as u64;
            let oldest = now.saturating_sub(SAMPLE_BACKLOG_US);
            let from = match self.sample_until {
                None => Some(oldest),
                Some(t) if live => Some(t.clamp(oldest, now)),
                Some(_) => None,
            };
            if let Some(from) = from {
                for raw in sample::packets(from, now) {
                    self.push(raw);
                }
                self.sample_until = Some(now);
            }
        }
        let mut got = Vec::new();
        if let Some(r) = &self.link.remote {
            while let Ok(m) = r.rx.try_recv() {
                got.push(m);
            }
        }
        for m in got {
            match m {
                RemoteMsg::Packets(list) => {
                    if live {
                        for raw in list {
                            self.push(raw);
                        }
                    }
                }
                RemoteMsg::Status { running, error } => {
                    self.link.answered = true;
                    self.link.running = running;
                    self.link.error = error;
                }
                RemoteMsg::Error(e) => {
                    self.link.answered = false;
                    self.link.running = false;
                    self.link.error = Some(e);
                }
            }
        }
    }

    fn open_file(&mut self, path: &str) {
        let path = path.trim();
        if path.is_empty() {
            self.note = Some(Note { text: tr("Type the path of a .pcap file first."), bad: true });
            return;
        }
        let read = || -> Result<Vec<u8>, String> {
            let p = expand_home(path);
            let meta = std::fs::metadata(&p).map_err(|e| e.to_string())?;
            if !meta.is_file() {
                return Err(tr("Not a regular file."));
            }
            let mut data = Vec::new();
            std::fs::File::open(&p).map_err(|e| e.to_string())?.take(FILE_BYTES + 1).read_to_end(&mut data).map_err(|e| e.to_string())?;
            if data.len() as u64 > FILE_BYTES {
                return Err(tr("The file is larger than 64 MB."));
            }
            Ok(data)
        };
        let result = read().and_then(|d| pcap::from_bytes(&d, FILE_PACKETS).map_err(|e| tr(&e)));
        self.load(result);
    }

    fn load(&mut self, result: Result<Vec<crate::traffic::RawPacket>, String>) {
        match result {
            Ok(list) => {
                self.reset();
                let n = list.len();
                for raw in list {
                    self.push(raw);
                }
                let kept = self.store.packets().len();
                let text = if n >= FILE_PACKETS || kept < n {
                    trf("Only {} packets of the file are kept.", &[&kept.to_string()])
                } else {
                    trf("Opened {} packets.", &[&n.to_string()])
                };
                self.note = Some(Note { text, bad: false });
                // a file is read from its beginning
                self.jump = false;
                self.scroll_y = 0.0;
                self.at_end = false;
            }
            Err(e) => self.note = Some(Note { text: trf("Could not open: {}", &[&e]), bad: true }),
        }
    }

    /// Writes the kept packets; an existing file is never overwritten.
    fn save_file(&mut self) {
        let path = self.save_path.trim().to_string();
        let n = self.store.packets().len();
        self.note = Some(if path.is_empty() {
            Note { text: tr("Type where to save the file first."), bad: true }
        } else if n == 0 {
            Note { text: tr("There are no packets to save."), bad: true }
        } else {
            let bytes = pcap::to_bytes(self.store.packets().iter().map(|p| &p.raw));
            let written = std::fs::OpenOptions::new().write(true).create_new(true).open(expand_home(&path)).and_then(|mut f| f.write_all(&bytes));
            match written {
                Ok(()) => Note { text: trf("Saved {} packets to {}", &[&n.to_string(), &path]), bad: false },
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Note { text: tr("That file already exists. Choose another name."), bad: true },
                Err(e) => Note { text: trf("Could not save: {}", &[&e.to_string()]), bad: true },
            }
        });
    }

    /// Re-reads the filter text and brings `shown` up to date. Returns how many
    /// rows left the top of the list because the store dropped their packets.
    fn refresh_shown(&mut self) -> usize {
        if self.filter_text != self.applied_text {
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

    fn packet(&self, seq: u64) -> Option<&Packet> {
        let packets = self.store.packets();
        packets.get(packets.partition_point(|p| p.seq < seq)).filter(|p| p.seq == seq)
    }

    /// Conversations to show on the Connections and Statistics tabs, and where they come from.
    fn update_flows(&mut self, sim: &Sim) -> bool {
        // Packets captured by the agent carry host names, so they win over the kernel table.
        let captured = self.source == Source::Agent && !self.store.packets().is_empty();
        let table = if self.source == Source::File || captured { None } else { kernel_table(sim) };
        let key = match table {
            // the table is replaced with each router snapshot
            Some(t) => (sim.real.as_ref().map_or(0, |r| r.snap.uptime_s), t.len(), u64::MAX),
            None => (self.store.next_seq(), self.store.packets().len(), self.store.packets().front().map_or(0, |p| p.seq)),
        };
        if self.flow_cache.as_ref().is_none_or(|c| c.key != key) {
            let flows = match table {
                Some(t) => conntrack::parse(t),
                None => self.store.flows(),
            };
            let devices = flows::by_device(&flows);
            self.flow_cache = Some(FlowCache { key, flows, devices });
        }
        table.is_some()
    }
}

/// Text that is data (names, addresses, values): never looked up in the translations.
fn txt(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s.into()).size(size).color(color)
}

fn fmt_bytes(b: u64) -> String {
    let f = b as f64;
    if f >= 1e9 {
        format!("{:.2} GB", f / 1e9)
    } else if f >= 1e6 {
        format!("{:.1} MB", f / 1e6)
    } else if f >= 1e3 {
        format!("{:.1} kB", f / 1e3)
    } else {
        format!("{b} B")
    }
}

/// `None` means not measured, which is not the same as zero.
fn fmt_opt(b: Option<u64>) -> String {
    b.map_or_else(|| "—".into(), fmt_bytes)
}

fn up_down(ui: &mut Ui, up: Option<u64>, down: Option<u64>, width: f32) {
    let p = pal(ui);
    cell(ui, width, |ui| {
        rl(ui, format!("↑ {}", fmt_opt(up)), 12.5, p.up);
    });
    cell(ui, width, |ui| {
        rl(ui, format!("↓ {}", fmt_opt(down)), 12.5, p.down);
    });
}

fn cell(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(vec2(width, ROW_H), Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(vec2(width, ROW_H));
        add(ui);
    });
}

fn label_cell(ui: &mut Ui, width: f32, text: RichText) {
    cell(ui, width, |ui| {
        ui.add(egui::Label::new(text).truncate());
    });
}

/// Name of a home device, only when the device list belongs to the same network as the data.
fn device_of(sim: &Sim, source: Source, ip: IpAddr) -> Option<&crate::sim::Device> {
    let same_network = match source {
        Source::Sample => sim.real.is_none(),
        Source::Agent | Source::File => sim.real.is_some(),
    };
    if !same_network {
        return None;
    }
    let ip = ip.to_string();
    sim.devices.iter().find(|d| d.ip == ip)
}

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State, tab: usize) {
    let dropped = ui.ctx().input(|i| i.raw.dropped_files.first().cloned());
    if let Some(file) = dropped {
        st.traffic.set_source(Source::File);
        st.traffic.chosen = true;
        if let Some(path) = &file.path {
            st.traffic.open_path = path.display().to_string();
            let path = st.traffic.open_path.clone();
            st.traffic.open_file(&path);
        } else if let Some(bytes) = &file.bytes {
            st.traffic.load(pcap::from_bytes(bytes, FILE_PACKETS).map_err(|e| tr(&e)));
        }
    }
    st.traffic.poll(sim, st.live);
    match tab {
        1 => connections(ui, sim, st),
        2 => statistics(ui, sim, st),
        _ => packets(ui, st, sim.real.is_some()),
    }
}

fn source_bar(ui: &mut Ui, st: &mut State, real: bool) {
    let p = pal(ui);
    let router_url = default_agent_url(&st.ow_url);
    let live = st.live;
    let t = &mut st.traffic;
    ui.horizontal_wrapped(|ui| {
        let all = [(Source::Sample, "Sample"), (Source::Agent, "Router agent"), (Source::File, "pcap file")];
        let offered: Vec<_> = all.iter().filter(|(s, _)| !(real && *s == Source::Sample)).collect();
        let labels: Vec<&str> = offered.iter().map(|x| x.1).collect();
        let mut sel = offered.iter().position(|x| x.0 == t.source).unwrap_or(0);
        if seg(ui, &mut sel, &labels, false) {
            if let Some(x) = offered.get(sel) {
                t.set_source(x.0);
                t.chosen = true;
            }
        }
        if t.source == Source::Sample {
            badge(ui, "Sample data", p.warn, p.warn_soft);
        }
        if !live {
            badge(ui, "Paused", p.warn, p.warn_soft);
        }
        if t.source != Source::Agent && button(ui, "Clear", false).clicked() {
            t.reset();
            if t.source == Source::Sample {
                // continue from now, do not bring the backlog back
                t.sample_until = Some(u64::MAX);
            }
            t.note = None;
        }
    });
    ui.add_space(6.0);
    match t.source {
        Source::Sample => muted(ui, "Invented traffic of the sample home. Nothing here comes from your network."),
        Source::Agent => agent_bar(ui, t, &router_url),
        Source::File => {
            ui.horizontal_wrapped(|ui| {
                let field = ui.add(TextEdit::singleline(&mut t.open_path).hint_text(tr("Path of a .pcap file, or drop it here")).desired_width(360.0).min_size(vec2(0.0, 32.0)).vertical_align(egui::Align::Center));
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if button(ui, "Open", true).clicked() || enter {
                    let path = t.open_path.clone();
                    t.open_file(&path);
                }
            });
        }
    }
}

fn agent_bar(ui: &mut Ui, t: &mut TrafficState, router_url: &str) {
    let p = pal(ui);
    ui.horizontal_wrapped(|ui| {
        let mut url = t.url.clone().unwrap_or_else(|| router_url.to_string());
        if ui.add(TextEdit::singleline(&mut url).hint_text(tr("Agent address")).desired_width(210.0).min_size(vec2(0.0, 32.0)).vertical_align(egui::Align::Center)).changed() {
            t.url = Some(url.clone());
        }
        ui.add(TextEdit::singleline(&mut t.password).password(true).hint_text(tr("Agent password")).desired_width(130.0).min_size(vec2(0.0, 32.0)).vertical_align(egui::Align::Center));
        if button(ui, "Connect", t.link.remote.is_none()).clicked() {
            t.reset();
            let ctx = ui.ctx().clone();
            t.link = Link { remote: Some(Remote::start(url.trim().to_string(), t.password.clone(), move || ctx.request_repaint())), ..Link::default() };
        }
        let on = t.link.remote.is_some();
        let running = t.link.running;
        let send = |t: &TrafficState, c: RemoteCmd| {
            if let Some(r) = &t.link.remote {
                r.send(c);
            }
        };
        if ui.add_enabled_ui(on && !running, |ui| button(ui, "Start", on && !running)).inner.clicked() {
            send(t, RemoteCmd::Start);
        }
        if ui.add_enabled_ui(on && running, |ui| button(ui, "Stop", false)).inner.clicked() {
            send(t, RemoteCmd::Stop);
        }
        if button(ui, "Clear", false).clicked() {
            send(t, RemoteCmd::Clear);
            t.reset();
        }
    });
    ui.horizontal_wrapped(|ui| {
        let (color, text) = match (&t.link.remote, &t.link.error) {
            (None, _) => (p.offline, tr("Not connected to the agent.")),
            (_, Some(e)) => (p.bad, trf("Agent problem: {}", &[&tr(e)])),
            (_, None) if !t.link.answered => (p.offline, tr("Connecting…")),
            (_, None) if t.link.running => (p.ok, tr("Capturing on the router")),
            _ => (p.offline, tr("Connected, capture is stopped")),
        };
        dot(ui, color);
        ui.label(txt(text, 12.5, p.ink2));
    });
    muted(ui, "Captures contain other people's traffic. Tell the people who use your network.");
}

fn packets(ui: &mut Ui, st: &mut State, real: bool) {
    Frame::new().inner_margin(Margin { left: 28, right: 28, top: 14, bottom: 12 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let p = pal(ui);
        source_bar(ui, st, real);
        let t = &mut st.traffic;
        let gone = t.refresh_shown();
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            // fields as tall as the button beside them
            ui.spacing_mut().interact_size.y = 32.0;
            ui.add(TextEdit::singleline(&mut t.filter_text).hint_text(tr("Display filter, e.g. dns or port 443")).desired_width((ui.available_width() - 420.0).clamp(220.0, 460.0)).min_size(vec2(0.0, 32.0)).vertical_align(egui::Align::Center));
            ui.add(TextEdit::singleline(&mut t.save_path).hint_text(tr("Save to file, e.g. ~/capture.pcap")).desired_width(220.0).min_size(vec2(0.0, 32.0)).vertical_align(egui::Align::Center));
            if button(ui, "Save as .pcap", false).clicked() {
                t.save_file();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(txt(trf("{} of {} packets", &[&t.shown.len().to_string(), &t.store.packets().len().to_string()]), 12.0, p.ink3));
            if t.store.dropped() > 0 {
                ui.label(txt(trf("{} older packets dropped", &[&t.store.dropped().to_string()]), 12.0, p.ink3));
            }
            if let Some(e) = &t.filter_error {
                ui.label(txt(trf("Filter not applied: {}", &[&tr(e)]), 12.0, p.bad));
            }
            if let Some(n) = &t.note {
                ui.label(txt(n.text.clone(), 12.0, if n.bad { p.bad } else { p.ok }));
            }
            if (t.selected.is_some() || !t.at_end) && !t.shown.is_empty() && link(ui, "Jump to newest").clicked() {
                t.selected = None;
                t.mark = None;
                t.jump = true;
            }
        });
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
    let mut area = ScrollArea::vertical().id_salt("packets").auto_shrink([false, false]).max_height(view_h).stick_to_bottom(follow);
    ui.spacing_mut().item_spacing.y = 0.0;
    if t.jump {
        t.jump = false;
        area = area.vertical_scroll_offset((n as f32 * ROW_H - view_h).max(0.0));
    } else if gone > 0 && !(follow && t.at_end) {
        // keep the rows under the pointer while old packets leave the list
        area = area.vertical_scroll_offset((t.scroll_y - gone as f32 * ROW_H).max(0.0));
    }
    let start = t.start_us.unwrap_or(0);
    let mut clicked = None;
    let out = area.show_rows(ui, ROW_H, n, |ui, range| {
        for i in range {
            let Some(pk) = t.shown.get(i).and_then(|&s| t.packet(s)) else { continue };
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
            let on = t.selected.as_ref().is_some_and(|s| s.seq == pk.seq);
            if on || resp.hovered() {
                ui.painter().rect_filled(rect, 5.0, if on { p.selected } else { p.hover });
            }
            let time = format!("{:.6}", pk.raw.ts_us.saturating_sub(start) as f64 / 1e6);
            let (no, src, dst, len) = (pk.seq.to_string(), pk.d.src(), pk.d.dst(), pk.raw.orig_len.to_string());
            row_texts(ui, rect, [(&no, p.ink3), (&time, p.ink2), (&src, p.ink), (&dst, p.ink), (pk.d.proto.label(), proto_color(p, pk.d.proto)), (&len, p.ink2), (&pk.d.info, p.ink2)], 12.5);
            if resp.clicked() {
                clicked = Some((on, pk.seq));
            }
        }
    });
    t.scroll_y = out.state.offset.y;
    t.at_end = out.state.offset.y + out.inner_rect.height() >= out.content_size.y - ROW_H;
    if let Some((was_on, seq)) = clicked {
        t.selected = if was_on { None } else { t.packet(seq).cloned() };
        t.mark = None;
    }
}

fn details(ui: &mut Ui, t: &mut TrafficState) {
    let p = pal(ui);
    let Some(pk) = &t.selected else { return };
    let mut mark = t.mark;
    let mut close = false;
    ui.horizontal(|ui| {
        ui.label(txt(trf("Packet {}", &[&pk.seq.to_string()]), 13.0, p.ink).strong());
        ui.label(txt(trf("{} bytes on the wire, {} captured", &[&pk.raw.orig_len.to_string(), &pk.raw.data.len().to_string()]), 12.0, p.ink3));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            close = link(ui, "Close").clicked();
        });
    });
    let size = vec2(ui.available_width(), ui.available_height().max(90.0));
    let glyph = ui.fonts(|f| f.glyph_width(&FontId::monospace(11.5), '0'));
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
            tree(ui, pk, &mut mark);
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
    if close {
        t.selected = None;
        t.mark = None;
    }
}

fn tree(ui: &mut Ui, pk: &Packet, mark: &mut Option<(usize, usize)>) {
    let p = pal(ui);
    ScrollArea::both().id_salt("layers").auto_shrink([false, false]).max_height(ui.available_height()).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        for (i, layer) in pk.d.layers.iter().enumerate() {
            let head = egui::CollapsingHeader::new(txt(layer.name, 12.5, p.ink).strong()).id_salt(("layer", i)).default_open(true).show(ui, |ui| {
                for f in &layer.fields {
                    let on = *mark == Some(f.range);
                    if ui.selectable_label(on, txt(format!("{}: {}", f.name, f.value), 12.0, p.ink2)).clicked() {
                        *mark = Some(f.range);
                    }
                }
            });
            if head.header_response.clicked() {
                *mark = Some(layer.range);
            }
        }
        if pk.d.layers.is_empty() {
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

fn hex(ui: &mut Ui, data: &[u8], mark: Option<(usize, usize)>, per_line: usize) {
    let p = pal(ui);
    ScrollArea::both().id_salt("hex").auto_shrink([false, false]).max_height(ui.available_height()).show_rows(ui, 15.0, data.len().div_ceil(per_line), |ui, range| {
        for line in range {
            ui.add(egui::Label::new(hex_line(data, line, per_line, mark, p)).extend());
        }
    });
}

/// Says why a flow based tab is empty, with a way to the source bar.
fn empty_flows(ui: &mut Ui, st: &mut State) {
    card(ui, |ui| {
        muted(ui, match st.traffic.source {
            Source::Sample => "No packets yet.",
            Source::Agent => "Nothing captured yet. Connect to the router agent and start capturing.",
            Source::File => "No connections. Open a .pcap file on the Packets tab.",
        });
        if link(ui, "Choose the data source").clicked() {
            st.tab[st.module.idx()] = 0;
        }
    });
}

fn origin(ui: &mut Ui, source: Source, kernel: bool) {
    let p = pal(ui);
    if kernel {
        muted(ui, "From the router's connection table.");
    } else {
        match source {
            Source::Sample => badge(ui, "Sample data", p.warn, p.warn_soft),
            Source::Agent => muted(ui, "From packets captured on the router."),
            Source::File => muted(ui, "From the packets of the pcap file."),
        }
    }
}

fn connections(ui: &mut Ui, sim: &Sim, st: &mut State) {
    let p = pal(ui);
    let kernel = st.traffic.update_flows(sim);
    body(ui, |ui| {
        ui.label(rt("Who talks to whom", 18.0, p.ink).strong());
        origin(ui, st.traffic.source, kernel);
        if st.traffic.source != Source::File && sim.real.as_ref().is_some_and(|r| r.snap.conntrack.is_none()) {
            muted(ui, "The router's connection table could not be read.");
        }
        ui.add_space(10.0);
        let t = &mut st.traffic;
        let Some(cache) = t.flow_cache.as_ref().filter(|c| !c.devices.is_empty()) else {
            return empty_flows(ui, st);
        };
        let mut toggle = None;
        for d in &cache.devices {
            let dev = device_of(sim, t.source, d.ip);
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(dev) = dev {
                        let (r, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
                        icons::device_glyph(ui.painter(), r, dev.kind, ui.visuals().dark_mode);
                        ui.label(txt(dev.name, 14.0, p.ink).strong());
                        ui.label(txt(d.ip.to_string(), 12.0, p.ink3));
                    } else {
                        ui.label(txt(d.ip.to_string(), 14.0, p.ink).strong());
                    }
                    ui.label(txt(trf("{} connections", &[&d.flows.to_string()]), 12.0, p.ink3));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        rl(ui, format!("↓ {}", fmt_opt(d.down)), 13.0, p.down);
                        rl(ui, format!("↑ {}", fmt_opt(d.up)), 13.0, p.up);
                    });
                });
                hline(ui);
                let all = t.expanded.contains(&d.ip);
                let mine: Vec<&Flow> = cache.flows.iter().filter(|f| f.local == d.ip).collect();
                let w = ui.available_width() - 4.0 * ui.spacing().item_spacing.x;
                let num = 96.0;
                let service = 110.0;
                let state = 110.0;
                let host = (w - service - state - 2.0 * num).max(160.0);
                for f in mine.iter().take(if all { usize::MAX } else { FLOWS_SHOWN }) {
                    ui.horizontal(|ui| {
                        label_cell(ui, host, txt(f.name.clone().unwrap_or_else(|| f.remote.to_string()), 12.5, p.ink));
                        let port = if f.remote_port == 0 { String::new() } else { format!(" {}", f.remote_port) };
                        let proto = if f.proto == Proto::Other { f.transport.label() } else { f.proto.label() };
                        label_cell(ui, service, txt(format!("{proto}{port}"), 12.0, p.ink2));
                        label_cell(ui, state, txt(f.state.clone(), 12.0, p.ink3));
                        up_down(ui, f.up, f.down, num);
                    });
                }
                if mine.len() > FLOWS_SHOWN {
                    let label = if all { tr("Show fewer") } else { trf("Show all {}", &[&mine.len().to_string()]) };
                    if ui.add(egui::Label::new(txt(label, 12.5, p.blue)).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        toggle = Some(d.ip);
                    }
                }
            });
            ui.add_space(10.0);
        }
        if let Some(ip) = toggle {
            if !t.expanded.remove(&ip) {
                t.expanded.insert(ip);
            }
        }
    });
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

fn statistics(ui: &mut Ui, sim: &Sim, st: &mut State) {
    let p = pal(ui);
    let kernel = st.traffic.update_flows(sim);
    let protocols = st.traffic.store.protocols();
    body(ui, |ui| {
        ui.label(rt("What the traffic is made of", 18.0, p.ink).strong());
        origin(ui, st.traffic.source, kernel);
        ui.add_space(10.0);
        let t = &st.traffic;
        let devices = t.flow_cache.as_ref().map_or(&[][..], |c| &c.devices);
        if protocols.is_empty() && devices.is_empty() {
            return empty_flows(ui, st);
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
        card(ui, |ui| {
            title(ui, "Top devices");
            ui.add_space(4.0);
            for d in devices.iter().take(8) {
                let name = device_of(sim, t.source, d.ip).map_or_else(|| d.ip.to_string(), |x| x.name.to_string());
                ui.horizontal(|ui| {
                    let w = (ui.available_width() - 250.0).max(160.0);
                    label_cell(ui, w, txt(name, 13.0, p.ink));
                    up_down(ui, d.up, d.down, 110.0);
                });
            }
        });
        ui.add_space(10.0);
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
    use crate::traffic::{Decoded, Field, Layer, RawPacket};
    use crate::Module;

    fn some_packet() -> Packet {
        let fields = vec![Field { name: "Source", value: "10.0.0.10".into(), range: (26, 30) }];
        let layers = vec![Layer { name: "IPv4", range: (14, 34), fields }];
        Packet { seq: 7, raw: RawPacket { ts_us: 5, orig_len: 90, data: (0..60).collect() }, d: Decoded { info: "test".into(), layers, ..Default::default() } }
    }

    fn draw(ctx: &egui::Context, sim: &mut Sim, st: &mut State, size: egui::Vec2) {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| crate::pages::show(ui, sim, st));
        });
    }

    #[test]
    fn traffic_tabs_draw_with_selection_and_bad_filter() {
        let ctx = egui::Context::default();
        let mut sim = Sim::new();
        let mut st = State::default();
        // large and the smallest window (less the top bar and the menu)
        for size in [vec2(1280.0, 760.0), vec2(920.0, 580.0), vec2(600.0, 500.0)] {
            for dark in [false, true] {
                crate::theme::apply(&ctx, dark);
                for tab in 0..3 {
                    st.go(Module::Traffic, tab);
                    st.traffic.selected = Some(some_packet());
                    st.traffic.mark = Some((26, 30));
                    st.traffic.filter_text = "((( not a filter".into();
                    for _ in 0..3 {
                        sim.time += 1.0;
                        draw(&ctx, &mut sim, &mut st, size);
                    }
                }
            }
        }
    }

    #[test]
    fn captured_packets_win_over_the_kernel_table() {
        let mut sim = Sim::new();
        let line = "ipv4 2 tcp 6 100 ESTABLISHED src=192.168.1.10 dst=198.51.100.20 sport=5000 dport=443 src=198.51.100.20 dst=203.0.113.77 sport=443 dport=5000\n";
        sim.real = Some(crate::openwrt::Real::new(crate::openwrt::Snapshot { conntrack: Some(line.into()), ..Default::default() }));
        let mut t = TrafficState::default();
        t.set_source(Source::Agent);
        assert!(t.update_flows(&sim), "with nothing captured the kernel table is shown");
        for raw in crate::traffic::sample::packets(1_000_000_000, 1_002_000_000) {
            t.push(raw);
        }
        assert!(!t.update_flows(&sim), "captured packets carry names");
        assert!(t.flow_cache.as_ref().is_some_and(|c| c.flows.iter().any(|f| f.name.is_some())));
    }

    #[test]
    fn every_source_draws() {
        let ctx = egui::Context::default();
        let mut sim = Sim::new();
        let mut st = State::default();
        for source in [Source::Sample, Source::Agent, Source::File] {
            st.traffic.set_source(source);
            st.traffic.chosen = true;
            for tab in 0..3 {
                st.go(Module::Traffic, tab);
                draw(&ctx, &mut sim, &mut st, vec2(920.0, 580.0));
            }
            assert_eq!(st.traffic.source, source);
        }
    }

    #[test]
    fn switching_the_source_forgets_the_packets() {
        let mut t = TrafficState::default();
        t.selected = Some(some_packet());
        t.shown = vec![1, 2];
        t.set_source(Source::File);
        assert!(t.selected.is_none() && t.shown.is_empty() && t.store.packets().is_empty());
    }

    #[test]
    fn saving_never_overwrites_and_bad_paths_are_reported() {
        let mut t = TrafficState::default();
        t.open_file("/nonexistent/x.pcap");
        assert!(t.note.as_ref().is_some_and(|n| n.bad));
        t.note = None;
        t.save_file();
        assert!(t.note.as_ref().is_some_and(|n| n.bad));
    }

    #[test]
    fn agent_url_follows_the_router() {
        assert_eq!(default_agent_url("http://192.168.1.1"), "http://192.168.1.1:4180");
        assert_eq!(default_agent_url("https://router.example:8443/ubus"), "http://router.example:4180");
        assert_eq!(default_agent_url("[fd00::1]:80"), "http://[fd00::1]:4180");
        assert_eq!(default_agent_url("fd00::1"), "http://[fd00::1]:4180");
        assert_eq!(default_agent_url(""), "http://192.168.1.1:4180");
    }

    #[test]
    fn unmeasured_is_not_zero() {
        assert_eq!(fmt_opt(None), "—");
        assert_eq!(fmt_opt(Some(0)), "0 B");
        assert_eq!(fmt_opt(Some(1_500_000)), "1.5 MB");
    }

    #[test]
    fn hex_line_shows_offset_and_ascii() {
        let data: Vec<u8> = (b'a'..b'a' + 20).collect();
        let line = hex_line(&data, 1, 16, Some((16, 18)), &crate::theme::LIGHT);
        assert!(line.text.starts_with("0010  71 72 "));
        assert!(line.text.ends_with("qrst"));
    }
}
