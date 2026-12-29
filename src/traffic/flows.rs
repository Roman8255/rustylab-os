//! Bounded packet memory plus the statistics built from it.
use super::dissect::dissect;
#[cfg(any(feature = "gui", test))]
use super::insight::Insight;
use super::tcp_marks::Marks;
use super::streams::Heads;
use super::{is_local, Decoded, Flow, Packet, Proto, RawPacket, Transport};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::net::{IpAddr, Ipv6Addr};

const MAX_NAMES: usize = 4096;
const MAX_NAME_LEN: usize = 253;
const MAX_DEVICE_NAMES: usize = 8;

/// What one device has been doing.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceActivity {
    pub ip: IpAddr,
    pub up: Option<u64>,
    pub down: Option<u64>,
    pub flows: usize,
    /// Host names it talked to with bytes, biggest first. When the device's `up` and
    /// `down` are `None` the byte counts were not measured either: do not show them.
    pub names: Vec<(String, u64)>,
}

/// Names by key; the key learnt first is forgotten first when full.
struct Names<K> {
    map: HashMap<K, String>,
    order: VecDeque<K>,
}

impl<K: Hash + Eq + Copy> Names<K> {
    fn new() -> Self {
        Names { map: HashMap::new(), order: VecDeque::new() }
    }
    fn learn(&mut self, key: K, name: &str) {
        // 253 is the longest DNS name; an HTTP Host could be as long as a packet.
        if name.is_empty() || name.len() > MAX_NAME_LEN {
            return;
        }
        if self.map.insert(key, name.to_string()).is_none() {
            self.order.push_back(key);
            if self.order.len() > MAX_NAMES {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                }
            }
        }
    }
    fn get(&self, key: &K) -> Option<&str> {
        self.map.get(key).map(String::as_str)
    }
    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

type End = (IpAddr, u16);
/// The two ends in a fixed order, so both directions of a conversation share one key.
type Key = (Transport, End, End);

/// The /64 an IPv6 address belongs to.
type Prefix = [u8; 8];
const MAX_PREFIXES: usize = 16;

fn prefix(ip: IpAddr) -> Option<Prefix> {
    let IpAddr::V6(a) = ip else { return None };
    let o = a.octets();
    // global unicast only (2000::/3)
    (o[0] & 0xe0 == 0x20).then(|| [o[0], o[1], o[2], o[3], o[4], o[5], o[6], o[7]])
}

/// Whether an address is on the home side, knowing the LAN's public prefixes (`lan6`, one
/// address out of each /64, as the router reports them).
pub fn is_home(ip: IpAddr, lan6: &[Ipv6Addr]) -> bool {
    is_local(ip) || prefix(ip).is_some_and(|p| lan6.iter().any(|a| prefix(IpAddr::V6(*a)) == Some(p)))
}

/// The flow a frame belongs to, and its sender and receiver. `None` without IP or a home end.
fn ends(d: &Decoded, at_home: impl Fn(IpAddr) -> bool) -> Option<(Key, End, End)> {
    let from = (d.src_ip?, d.src_port.unwrap_or(0));
    let to = (d.dst_ip?, d.dst_port.unwrap_or(0));
    if !at_home(from.0) && !at_home(to.0) {
        return None;
    }
    let key = if from <= to { (d.transport, from, to) } else { (d.transport, to, from) };
    Some((key, from, to))
}

/// How much a protocol says about a flow; a bare ACK must not hide an earlier TLS handshake.
pub(super) fn rank(p: Proto) -> u8 {
    match p {
        Proto::Other => 0,
        Proto::Tcp | Proto::Udp | Proto::Icmp | Proto::Icmpv6 => 1,
        _ => 2,
    }
}

/// Memory of a packet that the limit counts: its bytes and the text decoded from them.
fn cost(raw: &RawPacket, d: &Decoded) -> usize {
    let name = d.server_name.as_ref().map_or(0, String::capacity);
    [d.src_mac.capacity(), d.dst_mac.capacity(), d.info.capacity(), name].into_iter().fold(raw.data.capacity(), usize::saturating_add)
}

/// When the oldest packets make room for new ones; `MAX` means never.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub packets: usize,
    /// Memory of the kept packets, see [`Store::memory`].
    pub memory: usize,
    /// Against the time of the newest packet.
    pub age_us: u64,
}

impl Limits {
    pub const NONE: Limits = Limits { packets: usize::MAX, memory: usize::MAX, age_us: u64::MAX };
}

pub struct Store {
    packets: VecDeque<Packet>,
    next_seq: u64,
    max_packets: usize,
    max_bytes: usize,
    max_memory: usize,
    max_age_us: u64,
    /// Bytes on the wire of the kept packets.
    wire: u64,
    /// The sum of [`cost`] over the kept packets.
    bytes: usize,
    dropped: u64,
    /// Learnt from DNS answers.
    names: Names<IpAddr>,
    /// Learnt from TLS, QUIC and HTTP requests; outlives the packet that carried it.
    flow_names: Names<Key>,
    /// Starts of TCP streams whose server name is split over several segments.
    heads: Heads,
    /// What each TCP direction sent so far.
    marks: Marks,
    /// The same for QUIC handshakes split over several packets.
    quic: Heads,
    /// Public IPv6 /64s seen to be on the home link.
    home: HashSet<Prefix>,
    /// Aggregates over every packet taken in, kept or dropped. The agent serves none of it,
    /// so it is not part of that build.
    #[cfg(any(feature = "gui", test))]
    insight: Insight,
    /// The LAN's public prefixes as the router reports them; `clear` keeps them.
    lan6: Vec<Ipv6Addr>,
}

impl Default for Store {
    fn default() -> Self { Store::new(5000, 8 << 20) }
}

impl Store {
    pub fn new(max_packets: usize, max_bytes: usize) -> Store {
        Store {
            packets: VecDeque::new(),
            next_seq: 1,
            max_packets,
            max_bytes,
            max_memory: usize::MAX,
            max_age_us: u64::MAX,
            wire: 0,
            bytes: 0,
            dropped: 0,
            names: Names::new(),
            flow_names: Names::new(),
            heads: Heads::default(),
            marks: Marks::default(),
            quic: Heads::default(),
            home: HashSet::new(),
            #[cfg(any(feature = "gui", test))]
            insight: Insight::default(),
            lan6: Vec::new(),
        }
    }
    /// Dissects and keeps a packet; the oldest ones go when a limit is reached.
    pub fn push(&mut self, raw: RawPacket) -> u64 {
        let d = dissect(&raw.data);
        self.insert(raw, d)
    }
    /// Keeps a packet that is already dissected.
    pub(crate) fn insert(&mut self, raw: RawPacket, mut d: Decoded) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        // Neighbor discovery never crosses a router, so its global addresses are at home.
        if d.proto == Proto::Icmpv6 && d.info.starts_with("Neighbor ") {
            for p in [d.src_ip, d.dst_ip].into_iter().flatten().filter_map(prefix) {
                if self.home.len() < MAX_PREFIXES {
                    self.home.insert(p);
                }
            }
        }
        // Taken out: a DNS answer can hold many, and nobody reads them from a kept packet.
        for (ip, name) in std::mem::take(&mut d.names) {
            self.names.learn(ip, &name);
        }
        // A DNS question also has a `server_name`, but it does not name the resolver.
        if matches!(d.proto, Proto::Tls | Proto::Quic | Proto::Http) {
            if let (Some(name), Some((key, _, _))) = (&d.server_name, ends(&d, |ip| self.at_home(ip))) {
                self.flow_names.learn(key, name);
            }
        }
        // Before the statistics, so that they count the name too.
        if let (Some(crypto), Some((key, from, to))) = (d.quic.take(), ends(&d, |ip| self.at_home(ip))) {
            if let Some(name) = self.quic.push_crypto(from, to, &crypto) {
                self.flow_names.learn(key, &name);
                d.server_name = Some(name);
            }
        }
        #[cfg(any(feature = "gui", test))]
        {
            let (home, lan6) = (&self.home, &self.lan6);
            self.insight.observe(raw.ts_us, raw.orig_len, &d, |ip| is_home(ip, lan6) || prefix(ip).is_some_and(|p| home.contains(&p)));
        }
        if let (Some(seg), Some(a), Some(ap), Some(b), Some(bp)) = (d.tcp, d.src_ip, d.src_port, d.dst_ip, d.dst_port) {
            d.mark = self.marks.push((a, ap), (b, bp), &seg);
        }
        if let (Some(seg), Some((key, from, to))) = (d.tcp, ends(&d, |ip| self.at_home(ip))) {
            let payload = raw.data.get(seg.data.0..seg.data.1).unwrap_or_default();
            if let Some(name) = self.heads.push(from, to, &seg, payload) {
                self.flow_names.learn(key, &name);
            }
        }
        self.bytes = self.bytes.saturating_add(cost(&raw, &d));
        self.wire = self.wire.saturating_add(u64::from(raw.orig_len));
        self.packets.push_back(Packet { seq, raw, d });
        self.trim();
        seq
    }
    fn trim(&mut self) {
        let newest = self.packets.back().map_or(0, |p| p.raw.ts_us);
        while let Some(first) = self.packets.front() {
            let over = self.packets.len() > self.max_packets
                || self.bytes > self.max_bytes
                || self.memory() > self.max_memory
                || newest.saturating_sub(first.raw.ts_us) > self.max_age_us;
            if !over {
                break;
            }
            let Some(old) = self.packets.pop_front() else { break };
            self.bytes = self.bytes.saturating_sub(cost(&old.raw, &old.d));
            self.wire = self.wire.saturating_sub(u64::from(old.raw.orig_len));
            self.dropped += 1;
        }
    }
    /// Replaces the limits; what is over them goes at once. `clear` keeps them.
    pub fn set_limits(&mut self, l: Limits) {
        let now = (self.max_packets, self.max_bytes, self.max_memory, self.max_age_us);
        if now != (l.packets, usize::MAX, l.memory, l.age_us) {
            (self.max_packets, self.max_bytes, self.max_memory, self.max_age_us) = (l.packets, usize::MAX, l.memory, l.age_us);
            self.trim();
        }
    }
    /// What the kept packets take: their bytes, decoded text and records.
    pub fn memory(&self) -> usize {
        self.bytes.saturating_add(self.packets.len().saturating_mul(std::mem::size_of::<Packet>()))
    }
    /// Bytes on the wire of the kept packets.
    pub fn wire_bytes(&self) -> u64 { self.wire }
    fn at_home(&self, ip: IpAddr) -> bool {
        is_home(ip, &self.lan6) || prefix(ip).is_some_and(|p| self.home.contains(&p))
    }
    /// Replaces the public prefixes learnt from the router.
    pub fn set_home_prefixes(&mut self, lan6: &[Ipv6Addr]) {
        self.lan6 = lan6.iter().take(MAX_PREFIXES).copied().collect();
    }
    pub fn home_prefixes(&self) -> &[Ipv6Addr] { &self.lan6 }
    /// Forgets packets and statistics; sequence numbers keep counting.
    pub fn clear(&mut self) {
        self.packets.clear();
        self.bytes = 0;
        self.wire = 0;
        self.dropped = 0;
        self.names.clear();
        self.flow_names.clear();
        self.heads.clear();
        self.marks.clear();
        self.quic.clear();
        self.home.clear();
        #[cfg(any(feature = "gui", test))]
        self.insight.clear();
    }
    #[cfg(any(feature = "gui", test))]
    pub fn insight(&self) -> &Insight { &self.insight }
    pub fn packets(&self) -> &VecDeque<Packet> { &self.packets }
    pub fn get(&self, seq: u64) -> Option<&Packet> {
        // Kept sequence numbers are consecutive.
        let at = seq.checked_sub(self.packets.front()?.seq)?;
        self.packets.get(usize::try_from(at).ok()?)
    }
    /// Sequence number the next packet will get.
    pub fn next_seq(&self) -> u64 { self.next_seq }
    /// Packets pushed out by the limits since the last `clear`.
    pub fn dropped(&self) -> u64 { self.dropped }
    /// Name learnt for an address.
    pub fn name_of(&self, ip: IpAddr) -> Option<&str> { self.names.get(&ip) }

    /// Conversations among the kept packets, biggest first.
    pub fn flows(&self) -> Vec<Flow> {
        let mut found: HashMap<Key, Flow> = HashMap::new();
        for p in &self.packets {
            let Some((key, from, to)) = ends(&p.d, |ip| self.at_home(ip)) else { continue };
            let f = found.entry(key).or_insert_with(|| {
                // The home end is the device. With both at home, the lower port is the
                // server; with equal ports, whoever was heard first is the device.
                let sender_is_local = match (self.at_home(from.0), self.at_home(to.0)) {
                    (true, true) => from.1 >= to.1,
                    (sender, _) => sender,
                };
                let (local, remote) = if sender_is_local { (from, to) } else { (to, from) };
                Flow {
                    local: local.0,
                    local_port: local.1,
                    remote: remote.0,
                    remote_port: remote.1,
                    transport: p.d.transport,
                    proto: p.d.proto,
                    name: None,
                    up: Some(0),
                    down: Some(0),
                    packets: Some(0),
                    state: String::new(),
                }
            });
            if rank(p.d.proto) > rank(f.proto) {
                f.proto = p.d.proto;
            }
            let side = if from == (f.local, f.local_port) { &mut f.up } else { &mut f.down };
            *side = side.map(|n| n.saturating_add(u64::from(p.raw.orig_len)));
            f.packets = f.packets.map(|n| n.saturating_add(1));
        }
        let mut out: Vec<Flow> = found
            .into_iter()
            .map(|(key, mut f)| {
                // The flow's own name first: one CDN address serves many names.
                f.name = self.flow_names.get(&key).or_else(|| self.name_of(f.remote)).map(str::to_string);
                f
            })
            .collect();
        out.sort_by_cached_key(|f| {
            let total = f.up.unwrap_or(0).saturating_add(f.down.unwrap_or(0));
            (std::cmp::Reverse((total, f.packets)), f.local, f.local_port, f.remote, f.remote_port, f.transport)
        });
        out
    }

    /// (protocol, packets, bytes) of the kept packets, most bytes first.
    pub fn protocols(&self) -> Vec<(Proto, u64, u64)> {
        let mut out: Vec<(Proto, u64, u64)> = Proto::ALL.iter().map(|p| (*p, 0, 0)).collect();
        for p in &self.packets {
            if let Some(row) = out.iter_mut().find(|row| row.0 == p.d.proto) {
                row.1 += 1;
                row.2 = row.2.saturating_add(u64::from(p.raw.orig_len));
            }
        }
        out.retain(|row| row.1 > 0);
        // Stable, so equal rows stay in the order of `Proto::ALL`.
        out.sort_by_key(|row| std::cmp::Reverse((row.2, row.1)));
        out
    }
}

/// Sum of the measured values; unknown stays unknown.
fn add(total: Option<u64>, more: Option<u64>) -> Option<u64> {
    match (total, more) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (a, b) => a.or(b),
    }
}

/// Groups flows (captured or from the kernel table) by device, most bytes first.
pub fn by_device(flows: &[Flow]) -> Vec<DeviceActivity> {
    let mut devices: HashMap<IpAddr, (DeviceActivity, HashMap<&str, u64>)> = HashMap::new();
    for f in flows {
        let (dev, names) = devices.entry(f.local).or_insert_with(|| {
            (DeviceActivity { ip: f.local, up: None, down: None, flows: 0, names: Vec::new() }, HashMap::new())
        });
        dev.up = add(dev.up, f.up);
        dev.down = add(dev.down, f.down);
        dev.flows += 1;
        if let Some(name) = &f.name {
            let n = names.entry(name.as_str()).or_insert(0);
            *n = n.saturating_add(f.up.unwrap_or(0)).saturating_add(f.down.unwrap_or(0));
        }
    }
    let mut out: Vec<DeviceActivity> = devices
        .into_values()
        .map(|(mut dev, names)| {
            let mut names: Vec<(String, u64)> = names.into_iter().map(|(n, b)| (n.to_string(), b)).collect();
            names.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            names.truncate(MAX_DEVICE_NAMES);
            dev.names = names;
            dev
        })
        .collect();
    out.sort_by_key(|d| {
        let total = d.up.unwrap_or(0).saturating_add(d.down.unwrap_or(0));
        (std::cmp::Reverse((total, d.flows)), d.ip)
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn frame(src: &str, sport: u16, dst: &str, dport: u16, proto: Proto) -> Decoded {
        let transport = match proto {
            Proto::Udp | Proto::Dns | Proto::Quic => Transport::Udp,
            _ => Transport::Tcp,
        };
        Decoded {
            src_ip: Some(ip(src)),
            dst_ip: Some(ip(dst)),
            src_port: Some(sport),
            dst_port: Some(dport),
            transport,
            proto,
            ..Decoded::default()
        }
    }

    fn raw(len: u32) -> RawPacket {
        RawPacket { ts_us: 0, orig_len: len, data: vec![0; 10] }
    }

    #[test]
    fn limits_drop_the_oldest_and_keep_numbering() {
        let mut s = Store::new(3, 1000);
        for _ in 0..5 {
            s.insert(raw(60), Decoded::default());
        }
        assert_eq!((s.packets().len(), s.dropped(), s.next_seq()), (3, 2, 6));
        assert!(s.get(2).is_none() && s.get(6).is_none() && s.get(0).is_none() && s.get(u64::MAX).is_none());
        assert_eq!(s.get(3).map(|p| p.seq), Some(3));
        assert_eq!(s.get(5).map(|p| p.seq), Some(5));
        s.clear();
        assert_eq!((s.packets().len(), s.dropped()), (0, 0));
        assert!(s.get(5).is_none());
        assert_eq!(s.insert(raw(60), Decoded::default()), 6);
        assert_eq!(s.get(6).map(|p| p.seq), Some(6));

        let mut by_bytes = Store::new(100, 25);
        for _ in 0..4 {
            by_bytes.insert(raw(60), Decoded::default());
        }
        assert_eq!((by_bytes.packets().len(), by_bytes.dropped()), (2, 2));

        let mut tiny = Store::new(100, 5);
        tiny.insert(raw(60), Decoded::default());
        assert_eq!((tiny.packets().len(), tiny.dropped()), (0, 1));
        let mut none = Store::new(0, 0);
        none.insert(raw(60), Decoded::default());
        assert!(none.packets().is_empty() && none.get(1).is_none());
    }

    #[test]
    fn chosen_limits_trim_at_once_and_none_keeps_everything() {
        let mut s = Store::new(2, 1000);
        s.set_limits(Limits::NONE);
        for i in 0..6000u64 {
            s.insert(RawPacket { ts_us: i * 1_000_000, orig_len: 100, data: vec![0; 10] }, Decoded::default());
        }
        assert_eq!((s.packets().len(), s.dropped(), s.wire_bytes()), (6000, 0, 600_000));
        s.set_limits(Limits { age_us: 100_000_000, ..Limits::NONE });
        assert_eq!((s.packets().len(), s.dropped()), (101, 5899));
        s.set_limits(Limits { packets: 10, ..Limits::NONE });
        assert_eq!((s.packets().len(), s.wire_bytes()), (10, 1000));
        let room = s.memory() / 2;
        s.set_limits(Limits { memory: room, ..Limits::NONE });
        assert_eq!(s.packets().len(), 5);
        s.clear();
        for _ in 0..50 {
            s.insert(raw(60), Decoded::default());
        }
        assert!(s.memory() <= room, "clear keeps the limits");
    }

    #[test]
    fn decoded_text_counts_and_learnt_names_are_not_kept() {
        let mut s = Store::new(100, 1000);
        let talkative = || Decoded {
            info: "i".repeat(300),
            server_name: Some("n".repeat(90)),
            names: vec![(ip("198.51.100.9"), "shop.example.org".into()); 500],
            ..Decoded::default()
        };
        for _ in 0..5 {
            s.insert(raw(60), talkative());
        }
        // 10 bytes of frame and 390 of text each: two fit into 1000
        assert_eq!((s.packets().len(), s.dropped(), s.bytes), (2, 3, 800));
        assert!(s.packets().iter().all(|p| p.d.names.is_empty() && p.d.names.capacity() == 0));
        assert_eq!(s.name_of(ip("198.51.100.9")), Some("shop.example.org"));
        // what leaves is given back in full
        for _ in 0..200 {
            s.insert(raw(60), Decoded::default());
        }
        assert_eq!((s.packets().len(), s.bytes), (100, 1000));
    }

    #[test]
    fn both_directions_make_one_flow_seen_from_home() {
        let mut s = Store::default();
        // The reply is heard first.
        s.insert(raw(1000), frame("203.0.113.7", 443, "192.168.1.20", 51000, Proto::Tls));
        let mut hello = frame("192.168.1.20", 51000, "203.0.113.7", 443, Proto::Tls);
        hello.server_name = Some("media.example.net".into());
        s.insert(raw(200), hello);
        s.insert(raw(60), frame("192.168.1.20", 51000, "203.0.113.7", 443, Proto::Tcp));
        let flows = s.flows();
        assert_eq!(flows.len(), 1);
        let f = &flows[0];
        assert_eq!((f.local, f.local_port, f.remote_port), (ip("192.168.1.20"), 51000, 443));
        assert_eq!((f.up, f.down, f.packets), (Some(260), Some(1000), Some(3)));
        assert_eq!(f.proto, Proto::Tls);
        assert_eq!(f.name.as_deref(), Some("media.example.net"));
    }

    #[test]
    fn name_survives_the_hello_being_dropped() {
        let mut s = Store::new(1, 1000);
        let mut hello = frame("192.168.1.20", 51000, "203.0.113.7", 443, Proto::Tls);
        hello.server_name = Some("media.example.net".into());
        s.insert(raw(200), hello);
        s.insert(raw(60), frame("192.168.1.20", 51000, "203.0.113.7", 443, Proto::Tcp));
        assert_eq!(s.flows()[0].name.as_deref(), Some("media.example.net"));
    }

    #[test]
    fn dns_answers_name_flows_but_questions_do_not_name_the_resolver() {
        let mut s = Store::default();
        let mut question = frame("192.168.1.20", 40000, "192.168.1.1", 53, Proto::Dns);
        question.server_name = Some("shop.example.org".into());
        s.insert(raw(80), question);
        assert_eq!(s.flows()[0].name, None);
        let mut answer = frame("192.168.1.1", 53, "192.168.1.20", 40000, Proto::Dns);
        answer.server_name = Some("shop.example.org".into());
        answer.names = vec![(ip("198.51.100.9"), "shop.example.org".into())];
        s.insert(raw(90), answer);
        s.insert(raw(300), frame("192.168.1.20", 52000, "198.51.100.9", 443, Proto::Tcp));
        assert_eq!(s.name_of(ip("198.51.100.9")), Some("shop.example.org"));
        let flows = s.flows();
        assert_eq!(flows[0].name.as_deref(), Some("shop.example.org"));
        assert_eq!((flows[1].local, flows[1].remote_port, flows[1].name.clone()), (ip("192.168.1.20"), 53, None));
    }

    #[test]
    fn public_ipv6_of_a_home_device_is_learnt_from_neighbor_discovery() {
        let mut s = Store::default();
        let talk = || frame("2001:db8:1:2::10", 50000, "2001:db8:ffff::1", 443, Proto::Tls);
        s.insert(raw(100), talk());
        assert!(s.flows().is_empty());
        let mut nd = frame("2001:db8:1:2::10", 0, "ff02::1:ff00:1", 0, Proto::Icmpv6);
        nd.info = "Neighbor solicitation for fd00::1".into();
        s.insert(raw(80), nd);
        let f = s.flows();
        let home: IpAddr = "2001:db8:1:2::10".parse().unwrap();
        assert!(f.iter().any(|x| x.local == home && x.remote_port == 443), "{f:?}");
    }

    #[test]
    fn prefixes_from_the_router_make_public_ipv6_local_and_survive_clear() {
        let mut s = Store::default();
        s.set_home_prefixes(&["2001:db8:1:2::1".parse().unwrap()]);
        s.clear();
        s.insert(raw(100), frame("2001:db8:1:2::10", 50000, "2001:db8:ffff::1", 443, Proto::Tls));
        s.insert(raw(100), frame("2001:db8:1:3::10", 50000, "2001:db8:ffff::1", 443, Proto::Tls));
        let f = s.flows();
        assert_eq!((f.len(), f[0].local), (1, ip("2001:db8:1:2::10")));
        let known: Vec<IpAddr> = s.insight().devices().iter().map(|d| d.0).collect();
        assert_eq!(known, [ip("2001:db8:1:2::10")], "the statistics use the same home");
        s.set_home_prefixes(&[]);
        assert!(s.flows().is_empty());
    }

    #[test]
    fn two_home_ends_and_frames_without_a_flow() {
        let mut s = Store::default();
        s.insert(raw(100), frame("192.168.1.1", 80, "192.168.1.20", 50000, Proto::Http));
        s.insert(raw(100), frame("192.168.1.30", 5000, "192.168.1.40", 5000, Proto::Udp));
        s.insert(raw(100), frame("192.168.1.40", 5000, "192.168.1.30", 5000, Proto::Udp));
        s.insert(raw(100), frame("203.0.113.1", 1, "198.51.100.1", 2, Proto::Tcp));
        s.insert(raw(42), Decoded { proto: Proto::Arp, ..Decoded::default() });
        let flows = s.flows();
        assert_eq!(flows.len(), 2);
        assert_eq!(flows[0].local, ip("192.168.1.30"));
        assert_eq!((flows[1].local, flows[1].remote_port), (ip("192.168.1.20"), 80));
        let protocols = s.protocols();
        assert_eq!(protocols.iter().map(|r| r.1).sum::<u64>(), 5);
        assert_eq!(protocols[0], (Proto::Udp, 2, 200));
        assert!(protocols.contains(&(Proto::Arp, 1, 42)));
    }

    #[test]
    fn name_map_is_bounded() {
        let mut s = Store::new(1, 1000);
        for i in 0..(MAX_NAMES as u32 + 10) {
            let names = vec![(IpAddr::from(std::net::Ipv4Addr::from(0x0a00_0000 + i)), "a.example".to_string())];
            s.insert(raw(60), Decoded { names, ..Decoded::default() });
        }
        assert_eq!((s.names.map.len(), s.names.order.len()), (MAX_NAMES, MAX_NAMES));
        assert_eq!(s.name_of(ip("10.0.0.0")), None);
        let names = vec![(ip("198.51.100.1"), "a".repeat(MAX_NAME_LEN + 1))];
        s.insert(raw(60), Decoded { names, ..Decoded::default() });
        assert_eq!(s.name_of(ip("198.51.100.1")), None);
    }

    #[test]
    fn devices_keep_unknown_apart_from_zero() {
        let flow = |local: &str, name: Option<&str>, up: Option<u64>| Flow {
            local: ip(local),
            local_port: 1,
            remote: ip("203.0.113.7"),
            remote_port: 443,
            transport: Transport::Tcp,
            proto: Proto::Tls,
            name: name.map(str::to_string),
            up,
            down: up.map(|n| n * 2),
            packets: None,
            state: String::new(),
        };
        let mut flows = vec![
            flow("192.168.1.2", Some("a.example"), None),
            flow("192.168.1.3", Some("b.example"), Some(10)),
            flow("192.168.1.3", Some("c.example"), Some(50)),
            flow("192.168.1.3", Some("b.example"), None),
        ];
        let devices = by_device(&flows);
        assert_eq!((devices[0].ip, devices[0].up, devices[0].down, devices[0].flows), (ip("192.168.1.3"), Some(60), Some(120), 3));
        assert_eq!(devices[0].names, vec![("c.example".to_string(), 150), ("b.example".to_string(), 30)]);
        assert_eq!((devices[1].up, devices[1].down), (None, None));
        for i in 0..20 {
            flows.push(flow("192.168.1.3", Some(&format!("n{i}.example")), Some(1)));
        }
        assert_eq!(by_device(&flows)[0].names.len(), MAX_DEVICE_NAMES);
    }
}
