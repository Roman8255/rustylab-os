//! Traffic inspector page: tabs "Packets", "Connections", "Statistics".
//! This file holds the state, the data sources and what the tabs share.
mod connections;
mod follow;
mod packets;
mod stats;

use super::body;
use crate::i18n::{tr, trf};
use crate::sim::Sim;
use crate::theme::{pal, CTRL_H};
use crate::traffic::capture::Preset;
use crate::traffic::filter::Filter;
use crate::traffic::flows::{self, DeviceActivity, Limits, Store};
use crate::traffic::remote::{Remote, RemoteCmd, RemoteMsg};
use crate::traffic::{conntrack, dissect, pcap, sample, Flow, Layer, Packet, Proto, RawPacket};
use crate::widgets::*;
use crate::State;
use connections::connections;
use egui::{vec2, Align, Color32, Layout, RichText, TextEdit, Ui};
use packets::packets;
use stats::statistics;
use std::collections::{HashSet, VecDeque};
use std::net::{IpAddr, Ipv6Addr};
use std::sync::mpsc;
native! {
    use std::io::{Read, Write};
}

/// How much sample traffic is already there when the page is first opened.
const SAMPLE_BACKLOG_US: u64 = 30_000_000;
/// Larger files are refused: the whole file is read into memory.
const FILE_BYTES: u64 = 64 << 20;
const ROW_H: f32 = 22.0;
/// Memory the kept and waiting packets may take before the page takes no more. Nothing is
/// removed to get under it; a browser tab has far less room than a program.
const CEILING: usize = if cfg!(target_arch = "wasm32") { 768 << 20 } else { 2 << 30 };
/// Above this many packets the connections are worked out at most once a second.
const BIG_STORE: usize = 20_000;
/// What "when to drop old packets" offers; the names are saved in the settings.
pub(crate) const KEEP: [(&str, &str); 4] = [("never", "Never"), ("packets", "After a number of packets"), ("mb", "Above a size in MB"), ("minutes", "After a number of minutes")];
/// The name a browser saves the packets under, as the agent's own download is called.
#[cfg(target_arch = "wasm32")]
const DOWNLOAD: &str = "rustylab.pcap";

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
    /// Why the last command was not carried out.
    refused: Option<String>,
    /// What the agent's capture is narrowed to.
    preset: Preset,
    /// The agent's router has flow offloading on.
    offload: bool,
}

/// How long a capture may run: minutes and what the control calls it.
pub(crate) const CAPTURE_TIMES: [(u32, &str); 4] = [(10, "10 min"), (30, "30 min"), (60, "1 h"), (240, "4 h")];

/// Choice and value in the preset controls; the value is what was typed.
const PRESETS: [(&str, &str); 4] = [("all", "Everything"), ("device", "One device"), ("dns", "DNS only"), ("port", "One port")];

/// Everything the page remembers between frames.
#[derive(Default)]
pub struct TrafficState {
    store: Store,
    source: Source,
    /// Sample traffic has been generated up to here.
    sample_until: Option<u64>,
    /// Time of the first packet since the store was cleared; the "Time" column counts from it.
    start_us: Option<u64>,
    /// Agent address typed by the user; `None` follows the router address.
    url: Option<String>,
    password: String,
    link: Link,
    /// The agent's packets that arrived while paused, oldest first.
    held: VecDeque<RawPacket>,
    held_bytes: usize,
    /// When to drop old packets: index into `KEEP` and its number.
    pub(crate) keep_kind: usize,
    pub(crate) keep_value: u64,
    /// The number as it is being typed; applied with Enter or when the field is left.
    keep_text: Option<String>,
    /// Packets not taken in because the memory limit was reached.
    refused: u64,
    /// Lower than `CEILING` in tests only; 0 means `CEILING`.
    ceiling: usize,
    /// Agent packets that are gone: dropped there or here before they could be shown.
    lost: u64,
    /// Index into `PRESETS`.
    preset_kind: usize,
    preset_value: String,
    /// Index into `CAPTURE_TIMES`.
    pub(crate) capture_time: usize,
    open_path: String,
    save_path: String,
    /// A file the browser is reading: its name and bytes.
    picked: Option<mpsc::Receiver<(String, Result<Vec<u8>, String>)>>,
    note: Option<Note>,
    filter_text: String,
    applied_text: String,
    /// What was last seen in the field of a long list, and when it changed.
    typed: Option<(String, crate::clock::Instant)>,
    filter: Filter,
    filter_error: Option<String>,
    /// The filter examples are shown.
    filter_help: bool,
    /// Sequence numbers of the kept packets that match the filter.
    shown: Vec<u64>,
    /// First sequence number not yet checked against the filter.
    scanned: u64,
    /// A copy, so the details stay when the store drops the packet.
    selected: Option<Selected>,
    /// Highlighted bytes of the selected packet.
    mark: Option<(usize, usize)>,
    scroll_y: f32,
    at_end: bool,
    jump: bool,
    /// Scroll the list to its beginning: a file has just been opened.
    to_top: bool,
    /// Scroll the list to the selected packet.
    reveal: bool,
    /// The connection shown as a stream, in place of one of the tabs.
    follow: Option<follow::Follow>,
    /// Devices whose flow list is shown in full.
    expanded: HashSet<IpAddr>,
    flow_cache: Option<FlowCache>,
    insight_ui: stats::InsightUi,
}

/// The packet shown in detail. Stored packets have no layers, so they are read once here.
struct Selected {
    packet: Packet,
    layers: Vec<Layer>,
}

impl Selected {
    fn new(packet: &Packet) -> Selected {
        Selected { layers: dissect::layers(&packet.raw.data), packet: packet.clone() }
    }
}

struct FlowCache {
    key: (u64, usize, u64, Vec<Ipv6Addr>),
    flows: Vec<Flow>,
    devices: Vec<DeviceActivity>,
    protocols: Vec<(Proto, u64, u64)>,
    at: crate::clock::Instant,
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

/// The packets of a capture file, or the reason why there are none, already translated.
fn parse_file(data: &[u8]) -> Result<Vec<RawPacket>, String> {
    if data.len() as u64 > FILE_BYTES {
        return Err(tr("The file is larger than 64 MB."));
    }
    pcap::from_bytes(data, usize::MAX).map_err(|e| tr(&e))
}

native! {
fn expand_home(path: &str) -> std::path::PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => std::path::Path::new(&home).join(rest),
        _ => path.into(),
    }
}

/// The packets of a capture file, or the reason why there are none, already translated.
fn read_file(path: &std::path::Path) -> Result<Vec<RawPacket>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err(tr("Not a regular file."));
    }
    let mut data = Vec::new();
    std::fs::File::open(path).map_err(|e| e.to_string())?.take(FILE_BYTES + 1).read_to_end(&mut data).map_err(|e| e.to_string())?;
    parse_file(&data)
}
} // native

impl TrafficState {
    /// Forget all packets and everything derived from them.
    fn reset(&mut self) {
        self.store.clear();
        self.sample_until = None;
        self.start_us = None;
        self.held.clear();
        self.held_bytes = 0;
        self.lost = 0;
        self.refused = 0;
        self.shown.clear();
        self.scanned = 0;
        self.selected = None;
        self.mark = None;
        self.follow = None;
        self.flow_cache = None;
        self.expanded.clear();
        self.jump = true;
        // a file still being read must not arrive on top of what comes next
        self.picked = None;
    }

    fn set_source(&mut self, s: Source) {
        if self.source != s {
            self.source = s;
            self.link = Link::default();
            self.note = None;
            self.store.set_home_prefixes(&[]);
            self.reset();
        }
    }

    /// Another router, or none: what the old one's agent captured does not belong to it.
    /// An address the user typed stays connected, and so does an opened file.
    pub fn router_changed(&mut self) {
        if self.source == Source::Agent && self.url.is_none() {
            self.link = Link::default();
            self.store.set_home_prefixes(&[]);
            self.reset();
        }
    }

    /// When old packets go. An opened file is always kept whole.
    fn limits(&self) -> Limits {
        let n = usize::try_from(self.keep_value).unwrap_or(usize::MAX);
        match KEEP.get(self.keep_kind).map(|k| k.0) {
            _ if self.source == Source::File || n == 0 => Limits::NONE,
            Some("packets") => Limits { packets: n, ..Limits::NONE },
            Some("mb") => Limits { memory: n.saturating_mul(1 << 20), ..Limits::NONE },
            Some("minutes") => Limits { age_us: self.keep_value.saturating_mul(60_000_000), ..Limits::NONE },
            _ => Limits::NONE,
        }
    }

    /// A starting number for a newly chosen kind of limit: the usual one, but never less than
    /// what is there now, so that choosing alone removes nothing.
    fn fitting_keep(&self, kind: usize) -> u64 {
        let packets = self.store.packets();
        match KEEP.get(kind).map(|k| k.0) {
            Some("packets") => 100_000.max(packets.len() as u64),
            Some("mb") => 500.max((self.store.memory() as u64).div_ceil(1 << 20)),
            Some("minutes") => {
                let oldest = packets.iter().map(|p| p.raw.ts_us).min().unwrap_or(0);
                let newest = packets.iter().map(|p| p.raw.ts_us).max().unwrap_or(0);
                30.max((newest - oldest).div_ceil(60_000_000))
            }
            _ => 0,
        }
    }

    fn held_memory(&self) -> usize {
        self.held_bytes + self.held.len() * std::mem::size_of::<RawPacket>()
    }

    fn ceiling(&self) -> usize {
        if self.ceiling == 0 { CEILING } else { self.ceiling }
    }

    /// No room for more packets.
    pub(crate) fn full(&self) -> bool {
        self.store.memory().saturating_add(self.held_memory()) >= self.ceiling()
    }

    fn push(&mut self, raw: RawPacket) {
        self.store.set_limits(self.limits());
        if self.full() {
            self.refused += 1;
            return;
        }
        self.start_us.get_or_insert(raw.ts_us);
        self.store.push(raw);
    }

    /// Keeps a packet for later. Under a chosen limit the oldest ones make room and are
    /// counted as lost.
    fn hold(&mut self, raw: RawPacket) {
        if self.full() {
            self.refused += 1;
            return;
        }
        self.held_bytes += raw.data.len();
        self.held.push_back(raw);
        let l = self.limits();
        while self.held.len() > l.packets || self.held_memory() > l.memory {
            let Some(old) = self.held.pop_front() else { break };
            self.held_bytes -= old.data.len();
            self.lost += 1;
        }
    }

    /// Takes in new packets from the current source. Cheap; safe to call every frame.
    /// `sample`: the made-up home is switched on.
    pub fn poll(&mut self, sim: &Sim, live: bool, sample: bool) {
        // made-up and real traffic never show in the same home
        match self.source {
            Source::Sample if !sample => self.set_source(Source::Agent),
            Source::Agent if sample => self.set_source(Source::Sample),
            _ => {}
        }
        if let Some((name, data)) = self.picked.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.picked = None;
            let result = data.map_err(|e| tr(&e)).and_then(|d| parse_file(&d));
            self.opened(name, result);
        }
        self.store.set_limits(self.limits());
        if self.source == Source::Sample && !self.full() {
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
        if live {
            self.held_bytes = 0;
            for raw in std::mem::take(&mut self.held) {
                self.push(raw);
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
                    for raw in list {
                        if live {
                            self.push(raw);
                        } else {
                            self.hold(raw);
                        }
                    }
                }
                RemoteMsg::Missed(n) => self.lost = self.lost.saturating_add(n),
                RemoteMsg::Status { running, error, preset, home6, offload } => {
                    self.link.offload = offload;
                    self.store.set_home_prefixes(&home6);
                    self.link.preset = preset.unwrap_or_default();
                    self.link.answered = true;
                    self.link.running = running;
                    self.link.error = error;
                }
                RemoteMsg::Refused(e) => self.link.refused = Some(e),
                RemoteMsg::Error(e) => {
                    self.link.answered = false;
                    self.link.running = false;
                    self.link.error = Some(e);
                }
            }
        }
        // Better to stop than to throw away what was asked to be kept.
        if self.full() && self.link.running {
            self.link.running = false;
            self.command(RemoteCmd::Stop);
        }
    }

    /// A file handed over by a drop or the browser's dialog. What is shown stays when it
    /// cannot be read.
    fn opened(&mut self, name: String, result: Result<Vec<RawPacket>, String>) {
        if result.is_ok() {
            self.set_source(Source::File);
            self.open_path = name;
        }
        self.load(result);
    }

    /// Where the browser is to put a file the user handed over.
    #[cfg(target_arch = "wasm32")]
    fn reader(&mut self, ctx: egui::Context) -> impl FnOnce(web_sys::File) + 'static {
        let (tx, rx) = mpsc::channel();
        self.picked = Some(rx);
        move |file| {
            crate::webapp::files::read(file, FILE_BYTES, move |name, data| {
                let _ = tx.send((name, data));
                ctx.request_repaint();
            });
        }
    }

    native! {
    fn open_file(&mut self, path: &str) {
        let path = path.trim();
        if path.is_empty() {
            self.note = Some(Note { text: tr("Type the path of a .pcap file first."), bad: true });
            return;
        }
        let result = read_file(&expand_home(path));
        self.load(result);
    }

    /// A file dropped on the window.
    fn drop_file(&mut self, path: &std::path::Path) {
        let result = read_file(path);
        self.opened(path.display().to_string(), result);
    }
    } // native

    fn load(&mut self, result: Result<Vec<RawPacket>, String>) {
        match result {
            Ok(list) => {
                self.reset();
                let n = list.len();
                for raw in list {
                    self.push(raw);
                }
                let kept = self.store.packets().len();
                let text = if kept < n {
                    trf("Only {} packets of the file are kept.", &[&kept.to_string()])
                } else {
                    trf("Opened {} packets.", &[&n.to_string()])
                };
                self.note = Some(Note { text, bad: false });
                // a file is read from its beginning
                self.jump = false;
                self.to_top = true;
                self.scroll_y = 0.0;
                self.at_end = false;
            }
            Err(e) => self.note = Some(Note { text: trf("Could not open: {}", &[&e]), bad: true }),
        }
    }

    /// All kept packets, or those the filter shows.
    fn to_save(&self, shown: bool) -> Vec<&Packet> {
        if shown {
            self.shown.iter().filter_map(|&seq| self.packet(seq)).collect()
        } else {
            self.store.packets().iter().collect()
        }
    }

    /// The shown packets as a table. A computer writes it beside the typed path, as `.csv`.
    fn export_packets(&mut self) {
        let list = self.to_save(true);
        if list.is_empty() {
            self.note = Some(Note { text: tr("There are no packets to save."), bad: true });
            return;
        }
        let csv = crate::traffic::insight::packets_csv(list.into_iter());
        #[cfg(target_arch = "wasm32")]
        let note = match crate::webapp::files::download("packets.csv", "text/csv;charset=utf-8", csv.as_bytes()) {
            Ok(()) => Note { text: trf("Exported to {}", &["packets.csv"]), bad: false },
            Err(e) => Note { text: trf("Could not save: {}", &[&tr(&e)]), bad: true },
        };
        #[cfg(not(target_arch = "wasm32"))]
        let note = if self.save_path.trim().is_empty() {
            Note { text: tr("Type where to save the file first."), bad: true }
        } else {
            let path = expand_home(self.save_path.trim()).with_extension("csv");
            let shown = path.display().to_string();
            match crate::traffic::insight::write_new(&path, &csv) {
                Ok(()) => Note { text: trf("Exported to {}", &[&shown]), bad: false },
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Note { text: tr("That file already exists. Choose another name."), bad: true },
                Err(e) => Note { text: trf("Could not save: {}", &[&e.to_string()]), bad: true },
            }
        };
        self.note = Some(note);
    }

    /// Downloads the kept packets.
    #[cfg(target_arch = "wasm32")]
    fn save_file(&mut self, shown: bool) {
        let n = self.to_save(shown).len();
        self.note = Some(if n == 0 {
            Note { text: tr("There are no packets to save."), bad: true }
        } else {
            let bytes = pcap::to_bytes(self.to_save(shown).into_iter().map(|p| &p.raw));
            match crate::webapp::files::download(DOWNLOAD, "application/vnd.tcpdump.pcap", &bytes) {
                Ok(()) => Note { text: trf("Downloading {} packets as {}", &[&n.to_string(), DOWNLOAD]), bad: false },
                Err(e) => Note { text: trf("Could not save: {}", &[&tr(&e)]), bad: true },
            }
        });
    }

    /// Writes the kept packets; an existing file is never overwritten.
    #[cfg(not(target_arch = "wasm32"))]
    fn save_file(&mut self, shown: bool) {
        let path = self.save_path.trim().to_string();
        let n = self.to_save(shown).len();
        self.note = Some(if path.is_empty() {
            Note { text: tr("Type where to save the file first."), bad: true }
        } else if n == 0 {
            Note { text: tr("There are no packets to save."), bad: true }
        } else {
            let bytes = pcap::to_bytes(self.to_save(shown).into_iter().map(|p| &p.raw));
            let written = std::fs::OpenOptions::new().write(true).create_new(true).open(expand_home(&path)).and_then(|mut f| f.write_all(&bytes));
            match written {
                Ok(()) => Note { text: trf("Saved {} packets to {}", &[&n.to_string(), &path]), bad: false },
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Note { text: tr("That file already exists. Choose another name."), bad: true },
                Err(e) => Note { text: trf("Could not save: {}", &[&e.to_string()]), bad: true },
            }
        });
    }

    /// Whether the router behind the shown data moves traffic past the capture.
    fn offloading(&self, sim: &Sim) -> bool {
        let router = sim.real.as_ref().is_some_and(|r| r.snap.offload == Some(true));
        matches!(self.source, Source::Agent) && (router || self.link.offload)
    }

    /// Starts listening to the agent; in a browser the address and password are not used.
    fn connect(&mut self, ctx: egui::Context, url: String) {
        let remote = Remote::start(url, self.password.clone(), move || ctx.request_repaint());
        self.link = Link { remote: Some(remote), ..Link::default() };
    }

    /// The table the tabs need was asked for and did not come. `web`: captured packets take its
    /// place, so then nobody waits for it.
    fn table_unread(&self, sim: &Sim, web: bool) -> bool {
        self.source != Source::File
            && !(web && !self.store.packets().is_empty())
            && sim.real.as_ref().is_some_and(|r| r.snap.conntrack.is_none())
    }

    /// Sends a command to the connected agent; an earlier refusal is forgotten.
    fn command(&mut self, c: RemoteCmd) {
        self.link.refused = None;
        if let Some(r) = &self.link.remote {
            r.send(c);
        }
    }

    /// Starts the agent's capture with what the preset controls say, if that is valid.
    fn start_capture(&mut self) {
        let kind = PRESETS.get(self.preset_kind).map_or("all", |p| p.0);
        let value = if matches!(kind, "device" | "port") { self.preset_value.trim() } else { "" };
        match Preset::parse(kind, value) {
            Ok(p) => {
                let minutes = CAPTURE_TIMES.get(self.capture_time).map_or(10, |t| t.0);
                self.command(RemoteCmd::Start(p, minutes));
            }
            Err(e) => self.link.refused = Some(e),
        }
    }


    /// Conversations to show on the Connections and Statistics tabs, and where they come from.
    fn update_flows(&mut self, sim: &Sim) -> bool {
        // Packets captured by the agent carry host names, so they win over the kernel table.
        let captured = self.source == Source::Agent && !self.store.packets().is_empty();
        let wanted = self.source != Source::File && !captured;
        let table = if wanted { kernel_table(sim) } else { None };
        let lan6 = match table {
            Some(_) => sim.real.as_ref().map(|r| r.snap.lan6.clone()).unwrap_or_default(),
            None => self.store.home_prefixes().to_vec(),
        };
        let key = match table {
            // the table is replaced with each router snapshot
            Some(t) => (sim.real.as_ref().map_or(0, |r| r.snap.uptime_s), t.len(), u64::MAX, lan6.clone()),
            None => (self.store.next_seq(), self.store.packets().len(), self.store.packets().front().map_or(0, |p| p.seq), lan6.clone()),
        };
        // going through a very long list with every new packet would stall the window
        let big = self.store.packets().len() > BIG_STORE;
        if self.flow_cache.as_ref().is_none_or(|c| c.key != key && (!big || c.at.elapsed().as_secs() >= 1)) {
            let flows = match table {
                Some(t) => conntrack::parse_with(t, &|ip| flows::is_home(ip, &lan6)),
                None => self.store.flows(),
            };
            let devices = flows::by_device(&flows);
            let protocols = self.store.protocols();
            self.flow_cache = Some(FlowCache { key, flows, devices, protocols, at: crate::clock::Instant::now() });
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

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State, mut tab: usize) {
    let dropped = ui.ctx().input(|i| i.raw.dropped_files.first().cloned());
    if let Some(file) = dropped {
        #[cfg(not(target_arch = "wasm32"))]
        st.traffic.drop_file(file.path());
        #[cfg(target_arch = "wasm32")]
        if let Some(f) = file.web_file() {
            st.traffic.reader(ui.ctx().clone())(f.clone());
        }
        // the outcome is told there
        tab = 0;
        st.tab[st.module.idx()] = tab;
    }
    st.traffic.poll(sim, st.live, st.sample);
    if st.web {
        // the agent is the one this page came from: nothing has to be filled in
        if st.traffic.source == Source::Agent && st.traffic.link.remote.is_none() {
            st.traffic.connect(ui.ctx().clone(), String::new());
        }
        if tab != 0 {
        }
    }
    if st.traffic.offloading(sim) {
        let p = pal(ui);
        egui::Panel::top("traffic offload").frame(egui::Frame::new().inner_margin(egui::Margin { left: 28, right: 34, top: 10, bottom: 0 })).show_separator_line(false).show(ui, |ui| {
            ui.label(txt(tr("Flow offloading is on: the router passes much traffic around the capture, so packets and byte counts are missing."), 12.5, p.warn));
        });
    }
    if follow::show(ui, st, tab) {
        return;
    }
    match tab {
        1 => connections(ui, sim, st),
        2 => statistics(ui, sim, st),
        _ => packets(ui, st),
    }
}

/// One card for where the packets come from and how they are taken.
fn source_bar(ui: &mut Ui, st: &mut State) {
    let router_url = default_agent_url(&st.ow_url);
    let (live, sample, web) = (st.live, st.sample, st.web);
    let t = &mut st.traffic;
    card(ui, |ui| {
        let p = pal(ui);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().interact_size.y = CTRL_H;
            let all = [(Source::Sample, "Sample"), (Source::Agent, "Router agent"), (Source::File, "pcap file")];
            let offered: Vec<_> = all.iter().filter(|(s, _)| *s != if sample { Source::Agent } else { Source::Sample }).collect();
            let labels: Vec<&str> = offered.iter().map(|x| x.1).collect();
            let mut sel = offered.iter().position(|x| x.0 == t.source).unwrap_or(0);
            if seg(ui, &mut sel, &labels, false) {
                if let Some(x) = offered.get(sel) {
                    t.set_source(x.0);
                }
            }
            ui.add_space(8.0);
            if t.source == Source::Sample {
                badge(ui, "Sample data", p.warn, p.warn_soft);
            }
            if !live {
                badge(ui, "Paused", p.warn, p.warn_soft);
            }
            if t.source == Source::Agent {
                agent_status(ui, t);
            }
        });
        ui.add_space(8.0);
        hline(ui);
        ui.add_space(8.0);
        match t.source {
            Source::Sample => {
                muted(ui, "Invented traffic of the sample home. Nothing here comes from your network.");
                ui.add_space(4.0);
                keep_bar(ui, t);
                ui.add_space(4.0);
                if button(ui, "Clear", false).clicked() {
                    t.reset();
                    // continue from now, do not bring the backlog back
                    t.sample_until = Some(u64::MAX);
                    t.note = None;
                }
            }
            Source::Agent => agent_bar(ui, t, &router_url, web),
            Source::File => {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().interact_size.y = CTRL_H;
                    file_row(ui, t, web);
                    if button(ui, "Clear", false).clicked() {
                        t.reset();
                        t.note = None;
                    }
                });
            }
        }
    });
}

/// Opening a capture file.
fn file_row(ui: &mut Ui, t: &mut TrafficState, web: bool) {
    if web {
        if button(ui, "Choose a .pcap file", true).clicked() {
            choose_file(ui, t);
        }
        muted(ui, "Or drop it anywhere on this page.");
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let field = ui.add(TextEdit::singleline(&mut t.open_path).hint_text(tr("Path of a .pcap file, or drop it here")).desired_width(360.0).align(egui::Align2::LEFT_CENTER));
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if button(ui, "Open", true).clicked() || enter {
            let path = t.open_path.clone();
            t.open_file(&path);
        }
    }
}

/// The browser's file dialog.
#[allow(unused_variables)]
fn choose_file(ui: &Ui, t: &mut TrafficState) {
    #[cfg(target_arch = "wasm32")]
    {
        let done = t.reader(ui.ctx().clone());
        if let Err(e) = crate::webapp::files::pick(".pcap,.pcapng,.cap", done) {
            t.note = Some(Note { text: trf("Could not open: {}", &[&tr(&e)]), bad: true });
        }
    }
}

/// Whether the agent is there and what it is doing, beside the choice of source.
fn agent_status(ui: &mut Ui, t: &TrafficState) {
    let p = pal(ui);
    let (color, text) = match (&t.link.remote, &t.link.error) {
        (None, _) => (p.offline, tr("Not connected to the agent.")),
        (_, Some(e)) => (p.bad, trf("Agent problem: {}", &[&tr(e)])),
        (_, None) if !t.link.answered => (p.offline, tr("Connecting…")),
        (_, None) if t.link.running => (p.ok, tr("Capturing on the router")),
        _ => (p.offline, tr("Connected, capture is stopped")),
    };
    dot(ui, color);
    ui.label(txt(text, 12.5, p.ink2));
    let value = t.link.preset.value();
    let narrowed = match t.link.preset {
        Preset::All => None,
        Preset::Dns => Some(tr("DNS only")),
        Preset::Port(_) => Some(trf("port {}", &[&value])),
        Preset::Ip(_) | Preset::Mac(_) => Some(trf("device {}", &[&value])),
    };
    if let Some(text) = narrowed.filter(|_| t.link.answered) {
        badge(ui, &text, p.warn, p.warn_soft);
    }
}

fn agent_bar(ui: &mut Ui, t: &mut TrafficState, router_url: &str, web: bool) {
    let p = pal(ui);
    if !web {
        setting(ui, "Router agent", |ui| {
            let mut url = t.url.clone().unwrap_or_else(|| router_url.to_string());
            if ui.add(TextEdit::singleline(&mut url).hint_text(tr("Agent address")).desired_width(210.0).align(egui::Align2::LEFT_CENTER)).changed() {
                t.url = Some(url.clone());
            }
            ui.add(TextEdit::singleline(&mut t.password).password(true).hint_text(tr("Agent password")).desired_width(130.0).align(egui::Align2::LEFT_CENTER));
            if button(ui, "Connect", t.link.remote.is_none()).clicked() {
                t.reset();
                t.connect(ui.ctx().clone(), url.trim().to_string());
            }
        });
    }
    preset_bar(ui, t);
    keep_bar(ui, t);
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        let on = t.link.remote.is_some();
        if t.link.running {
            if button(ui, "Stop", false).clicked() {
                t.command(RemoteCmd::Stop);
            }
        } else if ui.add_enabled_ui(on && !t.full(), |ui| button(ui, "Start", on)).inner.clicked() {
            t.start_capture();
        }
        if button(ui, "Clear", false).clicked() {
            t.command(RemoteCmd::Clear);
            t.reset();
        }
        ui.add_space(8.0);
        muted(ui, "Captures contain other people's traffic. Tell the people who use your network.");
    });
    if let Some(e) = &t.link.refused {
        ui.label(txt(tr(e), 12.5, p.bad));
    }
    if !t.held.is_empty() {
        ui.label(txt(trf("Packets waiting until you resume: {}", &[&t.held.len().to_string()]), 12.5, p.ink2));
    }
    if t.lost > 0 {
        ui.label(txt(trf("Packets missing because the buffer was full: {}", &[&t.lost.to_string()]), 12.5, p.warn));
    }
}

/// Width of the names in front of the capture settings, so that the controls stand in one column.
const NAME_W: f32 = 140.0;

/// One capture setting: its name and the controls, which go on a further line when the window
/// is narrow.
fn setting(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().interact_size.y = CTRL_H;
        ui.allocate_ui_with_layout(vec2(NAME_W, CTRL_H), Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_size(vec2(NAME_W, CTRL_H));
            let p = pal(ui);
            ui.add(egui::Label::new(rt(name, 12.5, p.ink2)).truncate());
        });
        add(ui);
    });
}

/// "When to drop old packets": a choice and its number.
fn keep_bar(ui: &mut Ui, t: &mut TrafficState) {
    let p = pal(ui);
    setting(ui, "Drop old packets", |ui| {
        let before = t.keep_kind;
        seg(ui, &mut t.keep_kind, &KEEP.map(|k| k.1), false);
        if t.keep_kind != before {
            t.keep_value = t.fitting_keep(t.keep_kind);
            t.keep_text = None;
        }
        if t.keep_kind != 0 {
            let mut text = t.keep_text.clone().unwrap_or_else(|| t.keep_value.to_string());
            let field = ui.add(TextEdit::singleline(&mut text).char_limit(9).desired_width(90.0).align(egui::Align2::LEFT_CENTER));
            if field.has_focus() {
                t.keep_text = Some(text.clone());
            }
            // only a finished number: "5" on the way to "50000" must not throw packets away
            if field.lost_focus() {
                if let Some(n) = text.trim().parse::<u64>().ok().filter(|n| *n > 0) {
                    t.keep_value = n;
                }
                t.keep_text = None;
            }
        }
    });
    if t.full() {
        let mb = (t.ceiling() >> 20).to_string();
        ui.label(txt(trf("The memory limit of {} MB is reached: nothing more is taken in and nothing was removed. Save the packets and press Clear, or choose when to drop old ones.", &[&mb]), 12.5, p.bad));
    }
}

fn preset_bar(ui: &mut Ui, t: &mut TrafficState) {
    ui.add_enabled_ui(!t.link.running, |ui| {
        setting(ui, "What to capture", |ui| {
            seg(ui, &mut t.preset_kind, &PRESETS.map(|p| p.1), false);
            let hint = match PRESETS.get(t.preset_kind).map(|p| p.0) {
                Some("device") => "IP or MAC address",
                Some("port") => "Port number",
                _ => return,
            };
            ui.add(TextEdit::singleline(&mut t.preset_value).hint_text(tr(hint)).char_limit(45).desired_width(190.0).align(egui::Align2::LEFT_CENTER));
        });
        setting(ui, "Stop after", |ui| {
            seg(ui, &mut t.capture_time, &CAPTURE_TIMES.map(|c| c.1), false);
        });
    });
}

/// Says why a flow based tab is empty, with a way to the source bar.
fn empty_flows(ui: &mut Ui, st: &mut State) {
    card(ui, |ui| {
        let why = match st.traffic.source {
            Source::Sample => "No packets yet.",
            Source::Agent => "Nothing captured yet. Connect to the router agent and start capturing.",
            Source::File => "No connections. Open a .pcap file on the Packets tab.",
        };
        if crate::widgets_controls::empty_state(ui, crate::icons::Icon::Traffic, why, Some("Choose the data source")) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Module;
    use egui::Rect;

    /// Ethernet and IPv4 from 10.0.0.10, so the tree has something to show.
    fn some_packet() -> Selected {
        let mut data = vec![2; 12];
        data.extend([8, 0, 0x45, 0, 0, 46, 0, 1, 0, 0, 64, 99, 0, 0, 10, 0, 0, 10, 192, 0, 2, 7]);
        data.resize(60, 0);
        let d = dissect::dissect(&data);
        Selected::new(&Packet { seq: 7, raw: RawPacket { ts_us: 5, orig_len: 90, data }, d })
    }

    /// Draws one frame and returns every text on it, field hints included.
    fn draw(ctx: &egui::Context, sim: &mut Sim, st: &mut State, size: egui::Vec2) -> String {
        fn walk(shape: &egui::Shape, out: &mut String) {
            match shape {
                egui::Shape::Text(t) => {
                    out.push_str(t.galley.text());
                    out.push('\n');
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() };
        let full = crate::draw_frame(&ctx, input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| crate::pages::show(ui, sim, st));
        });
        let mut out = String::new();
        full.shapes.iter().for_each(|c| walk(&c.shape, &mut out));
        out
    }

    #[test]
    fn traffic_tabs_draw_with_selection_and_bad_filter() {
        let ctx = egui::Context::default();
        let mut sim = Sim::new();
        let mut st = State::default();
        // large and the smallest window (less the top bar and the menu)
        st.sample = true;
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
            st.sample = source == Source::Sample;
            st.traffic.set_source(source);
            for tab in 0..3 {
                st.go(Module::Traffic, tab);
                draw(&ctx, &mut sim, &mut st, vec2(920.0, 580.0));
            }
            assert_eq!(st.traffic.source, source);
        }
    }

    /// In a browser there is nothing to fill in: no address, password or file path.
    #[test]
    fn the_browser_page_connects_by_itself_and_asks_for_no_paths() {
        let ctx = egui::Context::default();
        let mut sim = Sim::new();
        let mut st = State { web: true, ..State::default() };
        for source in [Source::Agent, Source::File] {
            st.traffic.set_source(source);
            for tab in 0..3 {
                st.go(Module::Traffic, tab);
                st.traffic.push(some_packet().packet.raw);
                let text = draw(&ctx, &mut sim, &mut st, vec2(920.0, 580.0));
                // a window app would show these, in one source or the other
                for field in ["Agent address", "Agent password", "Save to file", "Export to file", "Path of a .pcap"] {
                    assert!(!text.contains(field), "{field}: {text}");
                }
                assert!(tab != 0 || text.contains("Save as .pcap"), "{text}");
                st.traffic.reset();
                draw(&ctx, &mut sim, &mut st, vec2(920.0, 580.0));
            }
            assert_eq!(st.traffic.link.remote.is_some(), source == Source::Agent);
        }
    }

    #[test]
    fn a_handed_over_file_is_checked_before_it_replaces_anything() {
        let sim = Sim::new();
        let mut t = TrafficState::default();
        t.set_source(Source::Agent);
        t.push(some_packet().packet.raw);
        let good = pcap::to_bytes([&some_packet().packet.raw, &some_packet().packet.raw]);
        for bad in [Ok(b"not a capture".to_vec()), Ok(vec![0; FILE_BYTES as usize + 1]), Err("The file is larger than 64 MB.".to_string())] {
            let (tx, rx) = mpsc::channel();
            t.picked = Some(rx);
            tx.send(("x.pcap".to_string(), bad)).unwrap();
            t.note = None;
            t.poll(&sim, true, false);
            assert!(t.note.as_ref().is_some_and(|n| n.bad));
            assert_eq!((t.source, t.store.packets().len()), (Source::Agent, 1));
        }
        let (tx, rx) = mpsc::channel();
        t.picked = Some(rx);
        tx.send(("x.pcap".to_string(), Ok(good.clone()))).unwrap();
        t.poll(&sim, true, false);
        assert_eq!((t.source, t.store.packets().len(), t.open_path.as_str()), (Source::File, 2, "x.pcap"));
        // Clear: what is still being read must not come back
        let (tx, rx) = mpsc::channel();
        t.picked = Some(rx);
        t.reset();
        assert!(tx.send(("x.pcap".to_string(), Ok(good))).is_err());
    }

    #[test]
    fn a_file_is_shown_from_its_beginning_also_after_a_list_that_followed_its_end() {
        let ctx = egui::Context::default();
        let mut sim = Sim::new();
        let mut st = State { web: true, ..State::default() };
        st.go(Module::Traffic, 0);
        st.traffic.set_source(Source::File);
        let one = some_packet().packet.raw;
        for n in [3, 500] {
            st.traffic.opened("x.pcap".into(), Ok(vec![one.clone(); n]));
            for _ in 0..4 {
                draw(&ctx, &mut sim, &mut st, vec2(920.0, 580.0));
            }
            assert_eq!(st.traffic.scroll_y, 0.0, "{n} packets");
        }
    }

    #[test]
    fn made_up_traffic_only_shows_when_sample_data_is_on() {
        let sim = Sim::new();
        let mut t = TrafficState::default();
        t.poll(&sim, true, false);
        assert!(t.source == Source::Agent && t.store.packets().is_empty());
        t.poll(&sim, true, true);
        assert!(t.source == Source::Sample && !t.store.packets().is_empty());
        t.poll(&sim, true, false);
        assert!(t.source == Source::Agent && t.store.packets().is_empty());
        t.set_source(Source::File);
        t.poll(&sim, true, true);
        assert_eq!(t.source, Source::File, "an opened file stays");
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
    fn a_router_switch_drops_its_agent_and_packets() {
        for (source, url, kept) in [(Source::Agent, None, 0), (Source::Agent, Some("http://192.0.2.7:4180"), 1), (Source::File, None, 1)] {
            let mut t = TrafficState { source, url: url.map(String::from), ..Default::default() };
            t.link.answered = true;
            t.push(some_packet().packet.raw);
            t.router_changed();
            assert_eq!((t.store.packets().len(), t.link.answered), (kept, kept == 1), "{source:?} {url:?}");
        }
    }

    #[test]
    fn saving_never_overwrites_and_bad_paths_are_reported() {
        let mut t = TrafficState::default();
        t.open_file("/nonexistent/x.pcap");
        assert!(t.note.as_ref().is_some_and(|n| n.bad));
        t.note = None;
        t.save_file(false);
        assert!(t.note.as_ref().is_some_and(|n| n.bad));
    }

    #[test]
    fn a_bad_preset_is_refused_before_it_is_sent() {
        let mut t = TrafficState::default();
        t.preset_kind = 3;
        t.preset_value = "http".into();
        t.start_capture();
        assert_eq!(t.link.refused.as_deref(), Some("type a port number from 1 to 65535"));
        // what was typed for another choice does not matter
        t.preset_kind = 0;
        t.start_capture();
        assert_eq!(t.link.refused, None);
    }

    #[test]
    fn packets_wait_while_paused_and_none_are_dropped_unless_asked() {
        let sim = Sim::new();
        let mut t = TrafficState::default();
        t.set_source(Source::Agent);
        let raw = |i: u64| RawPacket { ts_us: i, orig_len: 60, data: vec![0; 60] };
        for i in 0..6000 {
            t.hold(raw(i));
        }
        t.poll(&sim, false, false);
        assert_eq!((t.held.len(), t.lost, t.store.packets().len()), (6000, 0, 0));
        t.poll(&sim, true, false);
        assert_eq!((t.held.len(), t.held_bytes, t.store.packets().len(), t.store.dropped()), (0, 0, 6000, 0));
        // a chosen limit trims what is kept and what waits
        (t.keep_kind, t.keep_value) = (1, 100);
        t.poll(&sim, true, false);
        assert_eq!((t.store.packets().len(), t.store.dropped()), (100, 5900));
        for i in 0..103 {
            t.hold(raw(i));
        }
        assert_eq!((t.held.len(), t.lost), (100, 3));
        t.reset();
        assert_eq!((t.held.len(), t.lost), (0, 0));
    }

    #[test]
    fn at_the_memory_limit_nothing_is_removed_and_nothing_more_taken() {
        let mut t = TrafficState { ceiling: 40_000, ..Default::default() };
        for raw in sample::packets(1_000_000_000, 1_060_000_000) {
            t.push(raw);
        }
        assert!(t.full() && t.refused > 0 && t.store.dropped() == 0);
        assert_eq!(t.store.packets().front().map(|p| p.seq), Some(1));
        t.reset();
        assert!(!t.full() && t.refused == 0);
    }

    #[test]
    fn choosing_a_kind_of_limit_removes_nothing() {
        let mut t = TrafficState::default();
        for i in 0..150_000u64 {
            // two hours of small frames
            t.push(RawPacket { ts_us: i * 48_000, orig_len: 60, data: vec![0; 60] });
        }
        for kind in 0..KEEP.len() {
            (t.keep_kind, t.keep_value) = (kind, t.fitting_keep(kind));
            t.store.set_limits(t.limits());
            assert_eq!((t.store.packets().len(), t.store.dropped()), (150_000, 0), "{}", KEEP[kind].0);
        }
    }

    #[test]
    fn an_opened_file_is_kept_whole_whatever_the_limit() {
        let mut t = TrafficState { keep_kind: 1, keep_value: 10, ..Default::default() };
        t.opened("x.pcap".into(), Ok(vec![some_packet().packet.raw; 6000]));
        assert_eq!(t.store.packets().len(), 6000);
    }

    #[test]
    fn flow_offloading_is_warned_about() {
        let mut sim = Sim::new();
        let mut t = TrafficState::default();
        t.link.offload = true;
        assert!(!t.offloading(&sim), "sample data has no router");
        t.set_source(Source::Agent);
        t.link.offload = true;
        assert!(t.offloading(&sim));
        t.link.offload = false;
        assert!(!t.offloading(&sim));
        sim.real = Some(crate::openwrt::Real::new(crate::openwrt::Snapshot { offload: Some(true), ..Default::default() }));
        assert!(t.offloading(&sim));
        let ctx = egui::Context::default();
        let mut st = State::default();
        st.traffic = t;
        for tab in 0..3 {
            st.go(Module::Traffic, tab);
            draw(&ctx, &mut sim, &mut st, vec2(920.0, 580.0));
        }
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

}
