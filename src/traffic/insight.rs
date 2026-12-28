//! Running aggregates over everything a [`super::flows::Store`] has taken in: traffic
//! per second, what each home device did, and findings worth a look.
//!
//! Fed packet by packet, so it survives the packet ring dropping old packets. Every
//! collection is bounded. Findings are observations, not accusations: each one says what
//! was seen, and there may well be a good reason for it.
use super::{Decoded, Flow, Proto, Transport};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr};

/// Seconds of traffic history kept (a capture stops by itself after as long).
pub const SERIES_SECS: u64 = 600;
/// Nothing is called "new" during the first seconds: everything is new then.
pub const BASELINE_SECS: u64 = 60;
/// Failed name lookups within [`WINDOW_SECS`] that make a finding, if they are also at
/// least half of the answers.
pub const DNS_FAILS: usize = 10;
/// Different TCP ports of one host tried within [`WINDOW_SECS`].
pub const SCAN_PORTS: usize = 20;
/// Different hosts tried on one TCP port within [`WINDOW_SECS`] (web ports not counted:
/// a browser does that all day).
pub const SCAN_HOSTS: usize = 30;
/// Bytes sent outside home within [`SERIES_SECS`] ...
pub const UPLOAD_BYTES: u64 = 50_000_000;
/// ... that are also this many times what came back.
pub const UPLOAD_RATIO: u64 = 4;
/// Two cards answering for one address within this many seconds.
pub const ARP_WINDOW_SECS: u64 = 60;
const WINDOW_SECS: u64 = 60;

const MAX_DEVICES: usize = 128;
const MAX_PEERS: usize = 256;
const MAX_LOOKUPS: usize = 128;
const MAX_FINDINGS: usize = 200;
const MAX_ARP: usize = 512;
/// Recent connection attempts and DNS answers remembered per device.
const MAX_RECENT: usize = 256;

/// Bytes per second, oldest first, only for seconds in which something was seen.
#[derive(Default)]
struct Series {
    q: VecDeque<(u64, u64, u64)>,
    up: u64,
    down: u64,
}

impl Series {
    fn add(&mut self, sec: u64, up: u64, down: u64) {
        let newest = self.q.back().map_or(sec, |x| x.0.max(sec));
        if sec.saturating_add(SERIES_SECS) <= newest {
            return;
        }
        match self.q.binary_search_by_key(&sec, |x| x.0) {
            Ok(i) => {
                if let Some(x) = self.q.get_mut(i) {
                    (x.1, x.2) = (x.1.saturating_add(up), x.2.saturating_add(down));
                }
            }
            Err(i) => self.q.insert(i, (sec, up, down)),
        }
        (self.up, self.down) = (self.up.saturating_add(up), self.down.saturating_add(down));
        while self.q.front().is_some_and(|x| x.0.saturating_add(SERIES_SECS) <= newest) {
            if let Some(old) = self.q.pop_front() {
                (self.up, self.down) = (self.up.saturating_sub(old.1), self.down.saturating_sub(old.2));
            }
        }
    }
    fn get(&self, sec: u64) -> Option<(u64, u64)> {
        let i = self.q.binary_search_by_key(&sec, |x| x.0).ok()?;
        self.q.get(i).map(|x| (x.1, x.2))
    }
}

/// One thing a device talked to: an address and the service port used.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct PeerKey {
    pub remote: IpAddr,
    pub transport: Transport,
    /// The port of the service end, 0 without ports.
    pub port: u16,
}

#[derive(Clone, Debug)]
pub struct Peer {
    pub proto: Proto,
    /// Name the device itself asked for (SNI or HTTP Host).
    pub name: Option<String>,
    pub up: u64,
    pub down: u64,
    pub packets: u64,
    pub first_us: u64,
    pub last_us: u64,
}

/// What one home device has done.
#[derive(Default)]
pub struct Device {
    pub mac: String,
    pub first_us: u64,
    pub last_us: u64,
    pub up: u64,
    pub down: u64,
    pub peers: HashMap<PeerKey, Peer>,
    /// Packets to destinations that did not fit into `peers`.
    pub unlisted: u64,
    /// Names asked for over DNS, with how often.
    pub lookups: BTreeMap<String, u64>,
    series: Series,
    /// The part of the traffic whose other end is outside home.
    outside: Series,
    syns: VecDeque<(u64, IpAddr, u16)>,
    answers: VecDeque<(u64, bool)>,
}

impl Device {
    /// Bytes per category of service, biggest first.
    pub fn categories(&self) -> Vec<(&'static str, u64)> {
        let mut sum = BTreeMap::<&'static str, u64>::new();
        for (k, p) in &self.peers {
            let s = sum.entry(category(k.transport, k.port, p.proto)).or_default();
            *s = s.saturating_add(p.up).saturating_add(p.down);
        }
        let mut out: Vec<_> = sum.into_iter().collect();
        out.sort_by_key(|x| std::cmp::Reverse(x.1));
        out
    }
    /// Destinations, most bytes first.
    pub fn top_peers(&self, n: usize) -> Vec<(&PeerKey, &Peer)> {
        let mut out: Vec<_> = self.peers.iter().collect();
        out.sort_by_key(|(k, p)| (std::cmp::Reverse(p.up.saturating_add(p.down)), **k));
        out.truncate(n);
        out
    }
    /// Names looked up, most often first.
    pub fn top_lookups(&self, n: usize) -> Vec<(&str, u64)> {
        let mut out: Vec<_> = self.lookups.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        out.truncate(n);
        out
    }
}

/// What a service is for, from its port and protocol. An English text, also a translation key.
pub fn category(transport: Transport, port: u16, proto: Proto) -> &'static str {
    match (proto, transport, port) {
        (Proto::Dns, ..) | (_, _, 53 | 853) => "Name lookups",
        (Proto::Mdns, ..) | (_, Transport::Udp, 1900 | 5353 | 5355) => "Local discovery",
        (Proto::Dhcp, ..) => "Address setup",
        (Proto::Ntp, ..) => "Time",
        (Proto::Http, ..) | (_, Transport::Tcp, 80 | 8080) => "Web without encryption",
        (Proto::Tls | Proto::Quic, ..) | (_, _, 443 | 8443) => "Encrypted web",
        (_, Transport::Tcp, 22 | 23 | 3389 | 5900) => "Remote access",
        (_, Transport::Tcp, 25 | 110 | 143 | 465 | 587 | 993 | 995) => "Mail",
        (_, _, 20 | 21 | 139 | 445 | 548 | 2049) => "File transfer",
        (_, Transport::Icmp, _) => "Ping and network messages",
        _ => "Other",
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Severity { Info, Notice, Warning }

impl Severity {
    pub fn label(self) -> &'static str {
        match self { Severity::Info => "For information", Severity::Notice => "Worth a look", Severity::Warning => "Check this" }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Kind { ArpConflict, PortScan, Cleartext, LargeUpload, DnsFailures, OutsideDns, NewDevice, NewDestinations }

#[derive(Clone, Debug)]
pub struct Finding {
    pub kind: Kind,
    pub device: IpAddr,
    /// Protocol, address or port, depending on the kind.
    pub subject: String,
    /// How many times, or how many bytes for an upload.
    pub count: u64,
    pub first_us: u64,
    pub last_us: u64,
}

impl Finding {
    pub fn severity(&self) -> Severity {
        match self.kind {
            Kind::ArpConflict | Kind::PortScan => Severity::Warning,
            // these can carry passwords in the open
            Kind::Cleartext if self.subject != "HTTP" => Severity::Warning,
            Kind::Cleartext | Kind::LargeUpload | Kind::DnsFailures | Kind::OutsideDns => Severity::Notice,
            Kind::NewDevice | Kind::NewDestinations => Severity::Info,
        }
    }
    pub fn title(&self) -> &'static str {
        match self.kind {
            Kind::ArpConflict => "Two network cards used one address",
            Kind::PortScan => "Many connection attempts",
            Kind::Cleartext => "Traffic without encryption",
            Kind::LargeUpload => "Large upload",
            Kind::DnsFailures => "Many name lookups failed",
            Kind::OutsideDns => "Name server outside your network",
            Kind::NewDevice => "New device",
            Kind::NewDestinations => "New destinations",
        }
    }
    /// The explanation as an English template (a translation key) and its values.
    pub fn explanation(&self) -> (&'static str, Vec<String>) {
        let s = self.subject.clone();
        match self.kind {
            Kind::ArpConflict => ("Cards {} both claimed this address. It can be a replaced device, a wrong fixed address, or a device posing as another.", vec![s]),
            Kind::PortScan if self.subject.parse::<u16>().is_ok() => ("Tried TCP port {} on many different hosts within a minute, as a network scan does. Some discovery tools do this too.", vec![s]),
            Kind::PortScan => ("Tried many different ports of {} within a minute, as a port scan does. Some diagnostic tools do this too.", vec![s]),
            Kind::Cleartext => ("Used {}, which is not encrypted: others on the path can read what is sent.", vec![s]),
            Kind::LargeUpload => ("Sent {} MB out of your network within ten minutes and got much less back. Backups and photo sync do this too.", vec![(self.count / 1_000_000).to_string()]),
            Kind::DnsFailures => ("{} name lookups failed within a minute. It can be a mistyped or retired service, or software looking for a server that is gone.", vec![self.count.to_string()]),
            Kind::OutsideDns => ("Asks {} for names instead of a server on your network. It may be set up that way on purpose.", vec![s]),
            Kind::NewDevice => ("First seen after the first minute of this capture.", Vec::new()),
            Kind::NewDestinations => ("Contacted addresses not seen in the first minute: {} so far, the latest {}.", vec![self.count.to_string(), s]),
        }
    }
}

#[derive(Default)]
pub struct Insight {
    start_us: Option<u64>,
    total: Series,
    devices: HashMap<IpAddr, Device>,
    /// Packets of devices that did not fit.
    pub skipped: u64,
    findings: BTreeMap<(Kind, IpAddr, String), Finding>,
    arp: HashMap<IpAddr, (String, u64)>,
}

/// Neither multicast, broadcast nor "no address": somebody in particular.
fn unicast(ip: IpAddr) -> bool {
    !ip.is_multicast() && !ip.is_unspecified() && ip != IpAddr::V4(Ipv4Addr::BROADCAST)
}

/// Keeps a finding, or counts it again. When full, a less severe one makes room.
fn report(findings: &mut BTreeMap<(Kind, IpAddr, String), Finding>, f: Finding) {
    // one entry per device for new destinations, whatever the latest one is
    let subject = if f.kind == Kind::NewDestinations { String::new() } else { f.subject.clone() };
    let key = (f.kind, f.device, subject);
    if let Some(old) = findings.get_mut(&key) {
        old.last_us = old.last_us.max(f.last_us);
        old.count = match f.kind {
            Kind::LargeUpload | Kind::DnsFailures => old.count.max(f.count),
            _ => old.count.saturating_add(f.count),
        };
        old.subject = f.subject;
        return;
    }
    if findings.len() >= MAX_FINDINGS {
        let least = findings.iter().min_by_key(|(_, x)| (x.severity(), x.last_us)).map(|(k, x)| (k.clone(), x.severity()));
        match least {
            Some((k, severity)) if severity < f.severity() => drop(findings.remove(&k)),
            _ => return,
        }
    }
    findings.insert(key, f);
}

impl Insight {
    /// Takes in one packet. `at_home` says which addresses are on the home side.
    pub fn observe(&mut self, ts_us: u64, len: u32, d: &Decoded, at_home: impl Fn(IpAddr) -> bool) {
        let sec = ts_us / 1_000_000;
        let start = *self.start_us.get_or_insert(ts_us);
        let late = ts_us >= start.saturating_add(BASELINE_SECS * 1_000_000);
        // every captured second counts as measured, whoever it belongs to
        self.total.add(sec, 0, 0);
        let (Some(src), Some(dst)) = (d.src_ip, d.dst_ip) else { return };
        let len = u64::from(len);
        if d.proto == Proto::Arp {
            self.observe_arp(ts_us, len, src, d, late, at_home);
            return;
        }
        let (sport, dport) = (d.src_port.unwrap_or(0), d.dst_port.unwrap_or(0));
        let syn = d.transport == Transport::Tcp && d.info.contains("[SYN]");
        // Which end is the device: the home one; with both at home whoever opens the
        // connection, else the one on the higher port, else the one already known.
        let sent = match (at_home(src), at_home(dst)) {
            (false, false) => return,
            (true, false) => true,
            (false, true) => false,
            (true, true) if syn => true,
            (true, true) if sport != dport => sport > dport,
            (true, true) => {
                let knows = |a: IpAddr, b: IpAddr| self.devices.get(&a).is_some_and(|x| x.peers.contains_key(&PeerKey { remote: b, transport: d.transport, port: sport }));
                knows(src, dst) || !knows(dst, src)
            }
        };
        let (local, local_port, remote, remote_port) = if sent { (src, sport, dst, dport) } else { (dst, dport, src, sport) };
        if !unicast(local) {
            return;
        }
        let serves = !(syn && sent) && local_port != 0 && local_port < remote_port && local_port < 32768;
        let port = if serves { local_port } else { remote_port };
        let outside = !at_home(remote) && unicast(remote);
        let (up, down) = if sent { (len, 0) } else { (0, len) };
        self.total.add(sec, up, down);

        let Some(dev) = device(&mut self.devices, &mut self.findings, local, ts_us, late) else {
            self.skipped += 1;
            return;
        };
        if sent {
            dev.mac.clone_from(&d.src_mac);
        }
        (dev.up, dev.down) = (dev.up.saturating_add(up), dev.down.saturating_add(down));
        dev.series.add(sec, up, down);
        if outside {
            dev.outside.add(sec, up, down);
        }

        let finding = |kind, subject: String, count| Finding { kind, device: local, subject, count, first_us: ts_us, last_us: ts_us };
        let key = PeerKey { remote, transport: d.transport, port };
        let new_remote = outside && !serves && !dev.peers.keys().any(|k| k.remote == remote);
        if !dev.peers.contains_key(&key) && dev.peers.len() >= MAX_PEERS {
            dev.unlisted += 1;
        } else {
            let p = dev.peers.entry(key).or_insert_with(|| Peer { proto: d.proto, name: None, up: 0, down: 0, packets: 0, first_us: ts_us, last_us: ts_us });
            (p.up, p.down, p.packets) = (p.up.saturating_add(up), p.down.saturating_add(down), p.packets + 1);
            p.last_us = p.last_us.max(ts_us);
            if super::flows::rank(d.proto) > super::flows::rank(p.proto) {
                p.proto = d.proto;
            }
            if sent && matches!(d.proto, Proto::Tls | Proto::Quic | Proto::Http) {
                if let Some(n) = d.server_name.as_ref().filter(|n| n.len() <= 253) {
                    p.name = Some(n.clone());
                }
            }
            // a device that is itself new has been reported already
            if new_remote && late && dev.first_us < start.saturating_add(BASELINE_SECS * 1_000_000) {
                let name = d.server_name.clone().unwrap_or_else(|| remote.to_string());
                report(&mut self.findings, finding(Kind::NewDestinations, name, 1));
            }
        }

        if d.proto == Proto::Dns {
            if sent && !serves && port == 53 {
                if let Some(name) = d.server_name.as_ref().filter(|n| n.len() <= 253) {
                    if dev.lookups.len() < MAX_LOOKUPS || dev.lookups.contains_key(name) {
                        *dev.lookups.entry(name.clone()).or_default() += 1;
                    }
                }
                if outside {
                    report(&mut self.findings, finding(Kind::OutsideDns, remote.to_string(), 1));
                }
            }
            if !sent && d.info.starts_with("Response") {
                let failed = d.info.starts_with("Response: no such name") || d.info.starts_with("Response: error");
                dev.answers.push_back((sec, failed));
                while dev.answers.len() > MAX_RECENT || dev.answers.front().is_some_and(|x| x.0.saturating_add(WINDOW_SECS) <= sec) {
                    dev.answers.pop_front();
                }
                let fails = dev.answers.iter().filter(|x| x.1).count();
                if failed && fails >= DNS_FAILS && fails * 2 >= dev.answers.len() {
                    report(&mut self.findings, finding(Kind::DnsFailures, String::new(), fails as u64));
                }
            }
        }

        // An empty TCP segment or an attempt that got nowhere is not "using" a protocol.
        let carries = !(d.transport == Transport::Tcp && d.info.ends_with("Len=0"));
        let clear = match (d.proto, d.transport, port) {
            (Proto::Http, ..) => Some("HTTP"),
            (Proto::Tls, ..) => None,
            (_, Transport::Tcp, 21) => Some("FTP"),
            (_, Transport::Tcp, 23) => Some("Telnet"),
            (_, Transport::Tcp, 25) => Some("SMTP"),
            (_, Transport::Tcp, 110) => Some("POP3"),
            (_, Transport::Tcp, 143) => Some("IMAP"),
            _ => None,
        };
        if let Some(what) = clear.filter(|_| carries) {
            report(&mut self.findings, finding(Kind::Cleartext, what.into(), 1));
        }

        if syn && sent && unicast(remote) {
            dev.syns.push_back((sec, remote, remote_port));
            while dev.syns.len() > MAX_RECENT || dev.syns.front().is_some_and(|x| x.0.saturating_add(WINDOW_SECS) <= sec) {
                dev.syns.pop_front();
            }
            let ports = distinct(dev.syns.iter().filter(|x| x.1 == remote).map(|x| x.2));
            if ports >= SCAN_PORTS {
                report(&mut self.findings, finding(Kind::PortScan, remote.to_string(), 1));
            }
            if !matches!(remote_port, 80 | 443) && distinct(dev.syns.iter().filter(|x| x.2 == remote_port).map(|x| x.1)) >= SCAN_HOSTS {
                report(&mut self.findings, finding(Kind::PortScan, remote_port.to_string(), 1));
            }
        }

        if outside && sent && dev.outside.up >= UPLOAD_BYTES && dev.outside.up >= dev.outside.down.saturating_mul(UPLOAD_RATIO) {
            report(&mut self.findings, finding(Kind::LargeUpload, String::new(), dev.outside.up));
        }
    }

    fn observe_arp(&mut self, ts_us: u64, len: u64, ip: IpAddr, d: &Decoded, late: bool, at_home: impl Fn(IpAddr) -> bool) {
        // an address probe is sent from 0.0.0.0 and claims nothing
        if !at_home(ip) || !unicast(ip) || d.src_mac.is_empty() {
            return;
        }
        let sec = ts_us / 1_000_000;
        if let Some((mac, at)) = self.arp.get(&ip) {
            if *mac != d.src_mac && sec.abs_diff(*at) <= ARP_WINDOW_SECS {
                let mut two = [mac.as_str(), d.src_mac.as_str()];
                two.sort_unstable();
                let subject = two.join(" / ");
                report(&mut self.findings, Finding { kind: Kind::ArpConflict, device: ip, subject, count: 1, first_us: ts_us, last_us: ts_us });
            }
        }
        if self.arp.len() < MAX_ARP || self.arp.contains_key(&ip) {
            self.arp.insert(ip, (d.src_mac.clone(), sec));
        }
        self.total.add(sec, len, 0);
        if let Some(dev) = device(&mut self.devices, &mut self.findings, ip, ts_us, late) {
            dev.mac.clone_from(&d.src_mac);
            dev.up = dev.up.saturating_add(len);
            dev.series.add(sec, len, 0);
        } else {
            self.skipped += 1;
        }
    }

    pub fn clear(&mut self) {
        *self = Insight::default();
    }
    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }
    pub fn device(&self, ip: IpAddr) -> Option<&Device> {
        self.devices.get(&ip)
    }
    /// All devices, most bytes first.
    pub fn devices(&self) -> Vec<(IpAddr, &Device)> {
        let mut out: Vec<_> = self.devices.iter().map(|(ip, d)| (*ip, d)).collect();
        out.sort_by_key(|(ip, d)| (std::cmp::Reverse(d.up.saturating_add(d.down)), *ip));
        out
    }
    /// Findings, most severe and then most recent first.
    pub fn findings(&self) -> Vec<&Finding> {
        let mut out: Vec<&Finding> = self.findings.values().collect();
        out.sort_by_key(|f| (std::cmp::Reverse((f.severity(), f.last_us)), f.kind, f.device));
        out
    }
    /// Time of the newest packet second, the right edge of every chart.
    pub fn newest_us(&self) -> u64 {
        self.total.q.back().map_or(0, |x| x.0.saturating_mul(1_000_000))
    }
    /// The last `n` seconds as (up, down) bytes, oldest first, for one device or all.
    /// `None` is a second in which nothing at all was captured: not measured, not zero.
    pub fn series(&self, device: Option<IpAddr>, n: usize) -> Vec<Option<(u64, u64)>> {
        let n = n.min(SERIES_SECS as usize);
        let Some(&(newest, ..)) = self.total.q.back() else { return vec![None; n] };
        let of = match device {
            Some(ip) => self.devices.get(&ip).map(|d| &d.series),
            None => Some(&self.total),
        };
        (0..n as u64)
            .rev()
            .map(|ago| {
                let sec = newest.checked_sub(ago)?;
                self.total.get(sec)?;
                Some(of?.get(sec).unwrap_or((0, 0)))
            })
            .collect()
    }
}

fn distinct<T: Ord>(items: impl Iterator<Item = T>) -> usize {
    items.collect::<std::collections::BTreeSet<T>>().len()
}

/// The device of an address, made on first sight. `None` when there are too many.
fn device<'a>(
    devices: &'a mut HashMap<IpAddr, Device>,
    findings: &mut BTreeMap<(Kind, IpAddr, String), Finding>,
    ip: IpAddr,
    ts_us: u64,
    late: bool,
) -> Option<&'a mut Device> {
    if !devices.contains_key(&ip) {
        if devices.len() >= MAX_DEVICES {
            return None;
        }
        if late {
            report(findings, Finding { kind: Kind::NewDevice, device: ip, subject: String::new(), count: 1, first_us: ts_us, last_us: ts_us });
        }
    }
    let dev = devices.entry(ip).or_insert_with(|| Device { first_us: ts_us, last_us: ts_us, ..Device::default() });
    dev.last_us = dev.last_us.max(ts_us);
    Some(dev)
}

// ---------------------------------------------------------------- CSV export

/// One CSV cell. Text that a spreadsheet would run as a formula gets a leading `'`.
fn csv_cell(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{s}") } else { s.to_string() };
    if s.contains([',', '"', '\n', '\r', ';']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

fn csv_row(out: &mut String, cells: &[&str]) {
    let row: Vec<String> = cells.iter().map(|c| csv_cell(c)).collect();
    out.push_str(&row.join(","));
    out.push_str("\r\n");
}

/// `2024-01-31T12:00:00Z`.
pub fn utc(us: u64) -> String {
    let secs = us / 1_000_000;
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    // civil date from days since 1970 (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest / 60 % 60, rest % 60)
}

/// An unmeasured number stays empty, never 0.
fn number(n: Option<u64>) -> String {
    n.map_or_else(String::new, |n| n.to_string())
}

/// The packet list: one row per packet.
pub fn packets_csv<'a>(packets: impl Iterator<Item = &'a super::Packet>) -> String {
    let mut out = String::new();
    csv_row(&mut out, &["no", "time_utc", "time_us", "source", "source_port", "destination", "destination_port", "source_mac", "destination_mac", "protocol", "length", "captured", "server_name", "info"]);
    for p in packets {
        let d = &p.d;
        let port = |n: Option<u16>| n.map_or_else(String::new, |n| n.to_string());
        csv_row(&mut out, &[
            &p.seq.to_string(), &utc(p.raw.ts_us), &(p.raw.ts_us % 1_000_000).to_string(), &d.src(), &port(d.src_port), &d.dst(), &port(d.dst_port),
            &d.src_mac, &d.dst_mac, d.proto.label(), &p.raw.orig_len.to_string(), &p.raw.data.len().to_string(),
            d.server_name.as_deref().unwrap_or(""), &d.info,
        ]);
    }
    out
}

pub fn connections_csv(flows: &[Flow]) -> String {
    let mut out = String::new();
    csv_row(&mut out, &["device", "device_port", "remote", "remote_port", "name", "transport", "protocol", "up_bytes", "down_bytes", "packets", "state"]);
    for f in flows {
        csv_row(&mut out, &[
            &f.local.to_string(), &f.local_port.to_string(), &f.remote.to_string(), &f.remote_port.to_string(),
            f.name.as_deref().unwrap_or(""), f.transport.label(), f.proto.label(), &number(f.up), &number(f.down), &number(f.packets), &f.state,
        ]);
    }
    out
}

impl Insight {
    /// One row per device. `name` gives the device's name where it is known.
    pub fn devices_csv(&self, name: impl Fn(IpAddr) -> Option<String>) -> String {
        let mut out = String::new();
        csv_row(&mut out, &["device", "name", "mac", "first_seen", "last_seen", "up_bytes", "down_bytes", "destinations"]);
        for (ip, d) in self.devices() {
            csv_row(&mut out, &[
                &ip.to_string(), &name(ip).unwrap_or_default(), &d.mac, &utc(d.first_us), &utc(d.last_us),
                &d.up.to_string(), &d.down.to_string(), &d.peers.len().to_string(),
            ]);
        }
        out
    }
    /// Findings in English, one per row.
    pub fn findings_csv(&self) -> String {
        let mut out = String::new();
        csv_row(&mut out, &["severity", "device", "finding", "explanation", "first_seen", "last_seen"]);
        for f in self.findings() {
            let (template, args) = f.explanation();
            let mut parts = template.split("{}");
            let mut text = parts.next().unwrap_or("").to_string();
            for (i, part) in parts.enumerate() {
                text.push_str(args.get(i).map_or("", String::as_str));
                text.push_str(part);
            }
            csv_row(&mut out, &[f.severity().label(), &f.device.to_string(), f.title(), &text, &utc(f.first_us), &utc(f.last_us)]);
        }
        out
    }
}

/// Writes a file that must not exist yet.
pub fn write_new(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    std::fs::OpenOptions::new().write(true).create_new(true).open(path)?.write_all(text.as_bytes())
}

#[cfg(test)]
mod tests;
