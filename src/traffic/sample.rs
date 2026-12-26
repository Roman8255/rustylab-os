//! Invented traffic for the sample home: real frame bytes, so sample mode runs through
//! the same dissectors as live capture. Devices are the 10.0.0.x ones from `sim.rs`,
//! remote ends are documentation addresses and `example.*` names.
//!
//! Every habit repeats with its own period. One cycle (a "script": look a name up, connect,
//! transfer) depends only on the habit and the cycle number, so any time window can be
//! generated on its own and neighbouring windows fit together.
use super::RawPacket;

/// The longest range that is generated; only the end of a longer one.
const MAX_SPAN: u64 = 120_000_000;
/// No script runs longer than this.
const LOOKBACK: u64 = 3_000_000;
const ROUTER: u8 = 1;
/// Largest TCP payload in an Ethernet frame.
const MSS: usize = 1448;

#[derive(Clone, Copy)]
enum Habit {
    Video,
    Git,
    Assistant,
    Docs,
    Game,
    Social,
    Backup,
    Meeting,
    News,
    Maps,
    Puzzle,
    Camera,
    Hub,
    Speaker,
    Ping,
    Clock,
    Lease,
    Neighbour,
    Discovery,
    Windows,
    Advertise,
    Shell,
    Sensor,
    Caller,
    Updater,
    Outdated,
    Trouble,
    Records,
}

/// (what, last octet of the device, period in ms, phase in ms)
const HABITS: &[(Habit, u8, u64, u64)] = &[
    (Habit::Video, 11, 5_000, 100),     // Living room TV streams all the time
    (Habit::Git, 10, 12_000, 1_300),     // workstation fetches and pushes code
    (Habit::Assistant, 20, 8_000, 700), // laptop asks an API
    (Habit::Docs, 20, 11_000, 3_900),
    (Habit::Game, 26, 1_000, 250),      // console in an online match
    (Habit::Social, 21, 10_000, 2_200),
    (Habit::Backup, 12, 8_000, 500),    // NAS uploads a backup
    (Habit::Meeting, 25, 1_000, 600),   // guest laptop in a video call
    (Habit::News, 23, 10_000, 4_400),   // tablet reads plain HTTP pages
    (Habit::Maps, 22, 13_000, 5_100),
    (Habit::Puzzle, 24, 7_000, 3_100),
    (Habit::Camera, 40, 12_000, 900),    // cameras send small clips
    (Habit::Camera, 41, 12_000, 6_900),
    (Habit::Hub, 45, 15_000, 6_500),    // fridge reports its temperature
    (Habit::Speaker, 28, 7_000, 1_800),
    (Habit::Speaker, 29, 17_000, 8_200),
    (Habit::Ping, 42, 8_000, 2_900),
    (Habit::Ping, 48, 12_000, 7_700),
    (Habit::Clock, 12, 31_000, 1_100),
    (Habit::Clock, 42, 47_000, 9_300),
    (Habit::Lease, 27, 29_000, 3_300),
    (Habit::Lease, 30, 43_000, 6_100),
    (Habit::Neighbour, ROUTER, 4_000, 3_500),
    // new habits go at the end: the position of a habit seeds its randomness
    (Habit::Discovery, 11, 23_000, 1_900),
    (Habit::Windows, 12, 37_000, 4_200),
    (Habit::Advertise, ROUTER, 19_000, 2_600),
    (Habit::Shell, 10, 41_000, 3_700),
    (Habit::Sensor, 45, 21_000, 5_300),
    (Habit::Caller, 25, 29_000, 6_400),
    (Habit::Updater, 22, 33_000, 2_100),
    (Habit::Outdated, 42, 53_000, 8_800),
    (Habit::Trouble, 21, 27_000, 7_300),
    (Habit::Records, 20, 17_000, 4_700),
];

/// Devices whose address the router checks, in turn.
const NEIGHBOURS: [u8; 8] = [10, 11, 20, 21, 26, 40, 12, 28];

fn hash(n: u64) -> u64 {
    let mut x = n.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// The address of each invented host.
fn address(name: &str) -> [u8; 4] {
    match name {
        "video.example.net" => [203, 0, 113, 10],
        "git.example.org" => [198, 51, 100, 22],
        "api.example.com" => [192, 0, 2, 33],
        "docs.example.org" => [198, 51, 100, 41],
        "play.example.net" => [203, 0, 113, 57],
        "social.example.com" => [192, 0, 2, 68],
        "backup.example.org" => [198, 51, 100, 79],
        "meet.example.com" => [192, 0, 2, 84],
        "news.example.com" => [192, 0, 2, 95],
        "maps.example.net" => [203, 0, 113, 102],
        "puzzle.example.net" => [203, 0, 113, 118],
        "cameras.example.net" => [203, 0, 113, 126],
        "hub.example.org" => [198, 51, 100, 133],
        "updates.example.net" => [203, 0, 113, 140],
        "legacy.example.org" => [198, 51, 100, 150],
        "stun.example.net" => [203, 0, 113, 150],
        _ => [198, 51, 100, 200],
    }
}

fn mac(host: u8) -> [u8; 6] {
    [0x02, 0x4c, 0xab, 0x00, 0x00, host]
}

fn home(host: u8) -> [u8; 4] {
    [10, 0, 0, host]
}

/// Internet checksum of the parts laid end to end; all but the last have even length.
fn checksum(parts: &[&[u8]]) -> u16 {
    let mut sum = 0u64;
    for part in parts {
        for pair in part.chunks(2) {
            let low = pair.get(1).copied().unwrap_or(0);
            sum += u64::from(u16::from_be_bytes([pair[0], low]));
        }
    }
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn ethernet(dst: [u8; 6], src: [u8; 6], kind: u16, body: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(14 + body.len().max(46));
    f.extend_from_slice(&dst);
    f.extend_from_slice(&src);
    f.extend_from_slice(&kind.to_be_bytes());
    f.extend_from_slice(body);
    f.resize(f.len().max(60), 0);
    f
}

/// An IPv4 packet; fills in the checksum of the TCP, UDP or ICMP header in `body`.
fn ipv4(src: [u8; 4], dst: [u8; 4], proto: u8, id: u16, mut body: Vec<u8>) -> Vec<u8> {
    let at = match proto { 6 => 16, 17 => 6, _ => 2 };
    let len = (body.len() as u16).to_be_bytes();
    let pseudo = [src[0], src[1], src[2], src[3], dst[0], dst[1], dst[2], dst[3], 0, proto, len[0], len[1]];
    let sum = if proto == 1 || proto == 2 { checksum(&[&body]) } else { checksum(&[&pseudo, &body]) };
    body[at..at + 2].copy_from_slice(&sum.to_be_bytes());
    let mut p = vec![0x45, 0];
    p.extend_from_slice(&(20 + body.len() as u16).to_be_bytes());
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&[0x40, 0, if proto == 2 { 1 } else if proto == 17 && dst[0] == 224 { 255 } else { 64 }, proto, 0, 0]);
    p.extend_from_slice(&src);
    p.extend_from_slice(&dst);
    let sum = checksum(&[&p]);
    p[10..12].copy_from_slice(&sum.to_be_bytes());
    p.extend(body);
    p
}

fn udp(sport: u16, dport: u16, payload: &[u8]) -> Vec<u8> {
    let mut u = Vec::with_capacity(8 + payload.len());
    for v in [sport, dport, 8 + payload.len() as u16, 0] {
        u.extend_from_slice(&v.to_be_bytes());
    }
    u.extend_from_slice(payload);
    u
}

fn dns_name(name: &str) -> Vec<u8> {
    let mut v = Vec::new();
    for label in name.split('.') {
        v.push(label.len() as u8);
        v.extend_from_slice(label.as_bytes());
    }
    v.push(0);
    v
}

/// `answer` is the address of an A record; `None` makes a query.
fn dns(id: u16, name: &str, kind: u16, answer: Option<[u8; 4]>) -> Vec<u8> {
    let mut m = Vec::new();
    let flags = if answer.is_some() { 0x8180 } else { 0x0100 };
    for v in [id, flags, 1, u16::from(answer.is_some()), 0, 0] {
        m.extend_from_slice(&v.to_be_bytes());
    }
    m.extend(dns_name(name));
    m.extend_from_slice(&kind.to_be_bytes());
    m.extend_from_slice(&[0, 1]);
    if let Some(ip) = answer {
        // Name as a pointer to the question, type A, class IN, TTL 300, four bytes.
        m.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 1, 44, 0, 4]);
        m.extend_from_slice(&ip);
    }
    m
}

/// One cycle of a habit being written down.
struct Script {
    out: Vec<(u64, Vec<u8>)>,
    now: u64,
    host: u8,
    random: u64,
}

/// An open TCP connection and its two sequence numbers.
struct Tcp {
    remote: [u8; 4],
    local_port: u16,
    remote_port: u16,
    up: u32,
    down: u32,
}

impl Script {
    fn next(&mut self) -> u64 {
        self.random = self.random.wrapping_add(1);
        hash(self.random)
    }
    fn between(&mut self, low: usize, high: usize) -> usize {
        low + self.next() as usize % (high - low + 1)
    }
    fn noise(&mut self, n: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(n + 8);
        while v.len() < n {
            v.extend_from_slice(&self.next().to_le_bytes());
        }
        v.truncate(n);
        v
    }
    fn port(&mut self) -> u16 {
        49_152 + (self.next() % 16_000) as u16
    }
    fn wait(&mut self, ms: u64) {
        self.now += ms * 1000 + self.next() % 900;
    }
    fn push(&mut self, frame: Vec<u8>) {
        self.out.push((self.now, frame));
        self.wait(2);
    }

    /// To or from a host behind the router: the other MAC address is the router's.
    fn ip(&mut self, up: bool, remote: [u8; 4], proto: u8, body: Vec<u8>) {
        let id = self.next() as u16;
        let (device, router) = (mac(self.host), mac(ROUTER));
        let frame = if up {
            ethernet(router, device, 0x0800, &ipv4(home(self.host), remote, proto, id, body))
        } else {
            ethernet(device, router, 0x0800, &ipv4(remote, home(self.host), proto, id, body))
        };
        self.push(frame);
    }

    fn udp(&mut self, up: bool, remote: [u8; 4], local: u16, port: u16, payload: &[u8]) {
        let (s, d) = if up { (local, port) } else { (port, local) };
        self.ip(up, remote, 17, udp(s, d, payload));
    }

    /// Asks the router for a name and gets the answer; returns the address.
    fn lookup(&mut self, name: &str) -> [u8; 4] {
        let (ip, port, id) = (address(name), self.port(), self.next() as u16);
        self.udp(true, home(ROUTER), port, 53, &dns(id, name, 1, None));
        self.wait(12);
        self.udp(false, home(ROUTER), port, 53, &dns(id, name, 1, Some(ip)));
        self.wait(3);
        ip
    }

    fn segment(&mut self, c: &mut Tcp, up: bool, flags: u8, data: &[u8]) {
        let (sport, dport, seq, ack) = if up {
            (c.local_port, c.remote_port, c.up, c.down)
        } else {
            (c.remote_port, c.local_port, c.down, c.up)
        };
        let mut t = Vec::with_capacity(20 + data.len());
        t.extend_from_slice(&sport.to_be_bytes());
        t.extend_from_slice(&dport.to_be_bytes());
        t.extend_from_slice(&seq.to_be_bytes());
        t.extend_from_slice(&(if flags & 0x10 != 0 { ack } else { 0 }).to_be_bytes());
        t.extend_from_slice(&[0x50, flags, 0xfa, 0xf0, 0, 0, 0, 0]);
        t.extend_from_slice(data);
        // SYN and FIN count as one byte of the stream.
        let used = data.len() as u32 + u32::from(flags & 0x03 != 0);
        if up {
            c.up = c.up.wrapping_add(used);
        } else {
            c.down = c.down.wrapping_add(used);
        }
        self.ip(up, c.remote, 6, t);
    }

    fn connect(&mut self, remote: [u8; 4], remote_port: u16) -> Tcp {
        let mut c = Tcp { remote, local_port: self.port(), remote_port, up: self.next() as u32, down: self.next() as u32 };
        self.segment(&mut c, true, 0x02, &[]);
        self.wait(15);
        self.segment(&mut c, false, 0x12, &[]);
        self.segment(&mut c, true, 0x10, &[]);
        c
    }

    fn send(&mut self, c: &mut Tcp, up: bool, data: &[u8]) {
        self.segment(c, up, 0x18, data);
        self.wait(4);
    }

    fn close(&mut self, c: &mut Tcp) {
        self.segment(c, true, 0x11, &[]);
        self.wait(15);
        self.segment(c, false, 0x11, &[]);
        self.segment(c, true, 0x10, &[]);
    }

    /// `count` full TLS records one way, acknowledged now and then by the other side.
    fn bulk(&mut self, c: &mut Tcp, up: bool, count: usize, size: (usize, usize)) {
        for i in 0..count {
            let n = self.between(size.0, size.1.min(MSS - 5));
            let body = self.noise(n);
            self.send(c, up, &record(23, &body));
            if i % 3 == 2 || i + 1 == count {
                self.segment(c, !up, 0x10, &[]);
            }
        }
    }

    /// DNS, TCP and the TLS handshake.
    fn tls(&mut self, name: &str) -> Tcp {
        let ip = self.lookup(name);
        let mut c = self.connect(ip, 443);
        let (random, session) = (self.noise(32), self.noise(32));
        self.send(&mut c, true, &client_hello(name, &random, &session));
        self.wait(20);
        let random = self.noise(32);
        self.send(&mut c, false, &server_hello(&random, &session));
        c
    }

    /// Request and answer in one TLS session, then goodbye.
    fn https(&mut self, name: &str, up: usize, down: usize) {
        let mut c = self.tls(name);
        self.bulk(&mut c, true, up, (120, 900));
        self.wait(30);
        self.bulk(&mut c, false, down, (700, MSS));
        self.close(&mut c);
    }

    fn http(&mut self, name: &str, method: &str, path: &str, down: usize) {
        let ip = self.lookup(name);
        let mut c = self.connect(ip, 80);
        let request = format!("{method} {path} HTTP/1.1\r\nHost: {name}\r\nUser-Agent: home-device/1.0\r\nAccept: */*\r\n\r\n");
        self.send(&mut c, true, request.as_bytes());
        self.wait(25);
        let body = "<p>invented sample page</p>\n".repeat(down.max(1) * 30);
        let answer = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        for part in answer.as_bytes().chunks(MSS) {
            self.send(&mut c, false, part);
        }
        self.segment(&mut c, true, 0x10, &[]);
        self.close(&mut c);
    }

    fn quic(&mut self, name: &str, up: usize, down: usize) {
        let ip = self.lookup(name);
        let port = self.port();
        let (server, client) = (self.noise(8), self.noise(8));
        for (from_home, kind, dcid, scid) in [(true, 0xc3, &server, &client), (false, 0xc1, &client, &server), (true, 0xe2, &server, &client)] {
            let mut p = vec![kind, 0, 0, 0, 1, 8];
            p.extend_from_slice(dcid);
            p.push(8);
            p.extend_from_slice(scid);
            // Initial packets carry a token (none here), then every long header the length.
            if kind != 0xe2 {
                p.push(0);
            }
            let n: u16 = if kind == 0xe2 { 60 } else { 1170 };
            p.extend_from_slice(&(0x4000 | n).to_be_bytes());
            p.extend(self.noise(usize::from(n)));
            self.udp(from_home, ip, port, 443, &p);
            self.wait(14);
        }
        for (from_home, count, size) in [(true, up, (40, 250)), (false, down, (600, 1250))] {
            let dcid = if from_home { &server } else { &client };
            for _ in 0..count {
                let n = self.between(size.0, size.1);
                let mut p = vec![0x41];
                p.extend_from_slice(dcid);
                p.extend(self.noise(n));
                self.udp(from_home, ip, port, 443, &p);
                self.wait(6);
            }
        }
    }

    /// A steady two-way UDP stream, as games and calls make. The port stays the same
    /// from cycle to cycle so it is one conversation.
    fn stream(&mut self, name: &str, k: u64, port: u16, pairs: usize, up: (usize, usize), down: (usize, usize)) {
        let ip = if k % 20 == 0 { self.lookup(name) } else { address(name) };
        let local = 50_000 + u16::from(self.host);
        for _ in 0..pairs {
            for (from_home, size) in [(true, up), (false, down)] {
                let n = self.between(size.0, size.1);
                let data = self.noise(n);
                self.udp(from_home, ip, local, port, &data);
                self.wait(60);
            }
        }
    }

    fn mdns(&mut self) {
        let group = [224, 0, 0, 251];
        let to = [0x01, 0x00, 0x5e, 0x00, 0x00, 0xfb];
        let name = match self.host { 28 => "smart-speaker.local", _ => "projector.local" };
        let query = dns(0, "_http._tcp.local", 12, None);
        let mut answer = dns(0, name, 1, Some(home(self.host)));
        // Authoritative response with the cache flush bit, as mDNS responders send it.
        answer[2..4].copy_from_slice(&[0x84, 0]);
        for body in [query, answer] {
            let id = self.next() as u16;
            let frame = ethernet(to, mac(self.host), 0x0800, &ipv4(home(self.host), group, 17, id, udp(5353, 5353, &body)));
            self.push(frame);
            self.wait(120);
        }
    }

    fn ping(&mut self) {
        let id = u16::from(self.host) << 8;
        for seq in 1..=3u16 {
            let data = *b"rustylab-sample-ping-0123456789!";
            for (up, kind) in [(true, 8), (false, 0)] {
                let mut p = vec![kind, 0, 0, 0];
                p.extend_from_slice(&id.to_be_bytes());
                p.extend_from_slice(&seq.to_be_bytes());
                p.extend_from_slice(&data);
                self.ip(up, home(ROUTER), 1, p);
                self.wait(4);
            }
            self.wait(400);
        }
    }

    fn ntp(&mut self) {
        let ip = self.lookup("time.example.org");
        let port = self.port();
        for (up, first, stratum) in [(true, 0x23, 0), (false, 0x24, 2)] {
            let mut p = vec![0u8; 48];
            p[0] = first;
            p[1] = stratum;
            // Seconds since 1900, as NTP counts them.
            let seconds = (self.now / 1_000_000 + 2_208_988_800) as u32;
            p[40..44].copy_from_slice(&seconds.to_be_bytes());
            self.udp(up, ip, port, 123, &p);
            self.wait(18);
        }
    }

    /// Lease renewal: a broadcast request and the router's ACK.
    fn dhcp(&mut self) {
        let hostname = match self.host { 27 => "smart-watch", _ => "visitor-phone" };
        let xid = self.next() as u32;
        for up in [true, false] {
            let mut m = vec![0u8; 240];
            m[0..3].copy_from_slice(&[if up { 1 } else { 2 }, 1, 6]);
            m[4..8].copy_from_slice(&xid.to_be_bytes());
            if !up {
                m[16..20].copy_from_slice(&home(self.host));
            }
            m[28..34].copy_from_slice(&mac(self.host));
            m[236..240].copy_from_slice(&[0x63, 0x82, 0x53, 0x63]);
            if up {
                m.extend_from_slice(&[53, 1, 3, 50, 4]);
                m.extend_from_slice(&home(self.host));
                m.extend_from_slice(&[12, hostname.len() as u8]);
                m.extend_from_slice(hostname.as_bytes());
            } else {
                m.extend_from_slice(&[53, 1, 5, 54, 4]);
                m.extend_from_slice(&home(ROUTER));
                m.extend_from_slice(&[51, 4, 0, 0, 0xa8, 0xc0]);
            }
            m.push(255);
            let id = self.next() as u16;
            let frame = if up {
                ethernet([0xff; 6], mac(self.host), 0x0800, &ipv4([0; 4], [255; 4], 17, id, udp(68, 67, &m)))
            } else {
                ethernet(mac(self.host), mac(ROUTER), 0x0800, &ipv4(home(ROUTER), home(self.host), 17, id, udp(67, 68, &m)))
            };
            self.push(frame);
            self.wait(40);
        }
    }

    /// The router asks who has an address and the device answers.
    fn arp(&mut self, device: u8) {
        for (op, from, to) in [(1u8, ROUTER, device), (2, device, ROUTER)] {
            let mut a = vec![0, 1, 8, 0, 6, 4, 0, op];
            a.extend_from_slice(&mac(from));
            a.extend_from_slice(&home(from));
            a.extend_from_slice(&if op == 1 { [0; 6] } else { mac(to) });
            a.extend_from_slice(&home(to));
            let dst = if op == 1 { [0xff; 6] } else { mac(to) };
            self.push(ethernet(dst, mac(from), 0x0806, &a));
            self.wait(2);
        }
    }

    /// A frame to a group or everybody, from the device itself.
    fn group(&mut self, mac_to: [u8; 6], to: [u8; 4], proto: u8, body: Vec<u8>) {
        let id = self.next() as u16;
        let frame = ethernet(mac_to, mac(self.host), 0x0800, &ipv4(home(self.host), to, proto, id, body));
        self.push(frame);
    }

    /// The TV looks for media devices and joins their multicast group.
    fn discovery(&mut self, k: u64) {
        let group = [239, 255, 255, 250];
        let to = [0x01, 0x00, 0x5e, 0x7f, 0xff, 0xfa];
        // IGMP version 2: join, and every fourth time leave
        let kind = if k % 4 == 3 { 0x17 } else { 0x16 };
        let mut m = vec![kind, 0, 0, 0];
        m.extend_from_slice(&group);
        self.group(to, group, 2, m);
        self.wait(20);
        let search = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: urn:schemas-upnp-org:device:MediaRenderer:1\r\n\r\n";
        let port = self.port();
        self.group(to, group, 17, udp(port, 1900, search.as_bytes()));
        self.wait(200);
        let notify = "NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nNT: upnp:rootdevice\r\nNTS: ssdp:alive\r\nSERVER: home-device/1.0 UPnP/1.1\r\nLOCATION: http://10.0.0.11:8008/description.xml\r\n\r\n";
        self.group(to, group, 17, udp(1900, 1900, notify.as_bytes()));
    }

    /// Name shouting of the NAS: LLMNR and NetBIOS.
    fn windows(&mut self) {
        let id = self.next() as u16;
        let port = self.port();
        self.group([0x01, 0x00, 0x5e, 0x00, 0x00, 0xfc], [224, 0, 0, 252], 17, udp(port, 5355, &dns(id, "wpad", 1, None)));
        self.wait(30);
        let mut name = [b' '; 16];
        name[..7].copy_from_slice(b"STORAGE");
        name[15] = 0x20;
        let mut m = Vec::new();
        for v in [id, 0x0110, 1, 0, 0, 0] {
            m.extend_from_slice(&u16::to_be_bytes(v));
        }
        m.push(32);
        for b in name {
            m.extend_from_slice(&[b'A' + (b >> 4), b'A' + (b & 0x0f)]);
        }
        m.extend_from_slice(&[0, 0, 0x20, 0, 1]);
        self.group([0xff; 6], [10, 0, 0, 255], 17, udp(137, 137, &m));
    }

    /// The router advertises itself and an IPv6 prefix.
    fn advertise(&mut self) {
        let mut src = [0u8; 16];
        src[..2].copy_from_slice(&[0xfe, 0x80]);
        src[8..].copy_from_slice(&[0, 0x4c, 0xab, 0xff, 0xfe, 0, 0, ROUTER]);
        let mut dst = [0u8; 16];
        (dst[0], dst[1], dst[15]) = (0xff, 0x02, 1);
        // hop limit 64, "other configuration", lifetime 1800 s
        let mut m = vec![134, 0, 0, 0, 64, 0x40, 0x07, 0x08, 0, 0, 0, 0, 0, 0, 0, 0];
        m.extend_from_slice(&[1, 1]);
        m.extend_from_slice(&mac(ROUTER));
        m.extend_from_slice(&[5, 1, 0, 0, 0, 0, 0x05, 0xdc]);
        m.extend_from_slice(&[3, 4, 64, 0xc0, 0, 1, 0x51, 0x80, 0, 0, 0x38, 0x40, 0, 0, 0, 0]);
        m.extend_from_slice(&[0x20, 0x01, 0x0d, 0xb8, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let length = (m.len() as u32).to_be_bytes();
        let sum = checksum(&[&src, &dst, &length, &[0, 0, 0, 58], &m]);
        m[2..4].copy_from_slice(&sum.to_be_bytes());
        let mut p = vec![0x60, 0, 0, 0];
        p.extend_from_slice(&(m.len() as u16).to_be_bytes());
        p.extend_from_slice(&[58, 255]);
        p.extend_from_slice(&src);
        p.extend_from_slice(&dst);
        p.extend(m);
        self.push(ethernet([0x33, 0x33, 0, 0, 0, 1], mac(ROUTER), 0x86dd, &p));
    }

    /// An SSH login from the workstation to the NAS (only the banners are readable).
    fn shell(&mut self) {
        let mut c = self.connect(home(12), 22);
        self.send(&mut c, true, b"SSH-2.0-OpenSSH_9.6\r\n");
        self.send(&mut c, false, b"SSH-2.0-OpenSSH_9.2p1\r\n");
        for up in [true, false, true, false] {
            let data = self.noise(200);
            self.send(&mut c, up, &data);
        }
        self.close(&mut c);
    }

    /// The fridge reports over MQTT to the hub on the NAS.
    fn sensor(&mut self) {
        let mut c = self.connect(home(12), 1883);
        let text = |s: &str| [&(s.len() as u16).to_be_bytes(), s.as_bytes()].concat();
        let packet = |first: u8, body: Vec<u8>| [vec![first, body.len() as u8], body].concat();
        let hello = [text("MQTT"), vec![4, 0xc2, 0, 60], text("fridge"), text("sensor"), text("sample-secret")].concat();
        self.send(&mut c, true, &packet(0x10, hello));
        self.send(&mut c, false, &packet(0x20, vec![0, 0]));
        let reading = [text("home/kitchen/temperature"), b"4.5".to_vec()].concat();
        self.send(&mut c, true, &packet(0x30, reading));
        self.send(&mut c, true, &packet(0xe0, Vec::new()));
        self.close(&mut c);
    }

    /// A call app asks for its public address.
    fn caller(&mut self) {
        let ip = self.lookup("stun.example.net");
        let port = self.port();
        let id = self.noise(12);
        let cookie = [0x21, 0x12, 0xa4, 0x42];
        let request = [&[0, 1, 0, 0][..], &cookie, &id].concat();
        self.udp(true, ip, port, 3478, &request);
        self.wait(18);
        // XOR-MAPPED-ADDRESS of 203.0.113.77, the address the router shows outside
        let xport = (port ^ 0x2112).to_be_bytes();
        let mut mapped = vec![0, 0x20, 0, 8, 0, 1, xport[0], xport[1]];
        mapped.extend([203, 0, 113, 77].iter().zip(cookie).map(|(a, k)| a ^ k));
        let answer = [&[1, 1, 0, 12][..], &cookie, &id, &mapped].concat();
        self.udp(false, ip, port, 3478, &answer);
    }

    /// An updater that still speaks TLS 1.2, so the certificate can be read.
    fn updater(&mut self) {
        let name = "updates.example.net";
        let ip = self.lookup(name);
        let mut c = self.connect(ip, 443);
        let random = self.noise(32);
        self.send(&mut c, true, &hello_record(name, &random, &[], false));
        self.wait(20);
        let random = self.noise(32);
        let mut answer = vec![3, 3];
        answer.extend(random);
        // no session, ECDHE-RSA with AES-128-GCM, ALPN http/1.1
        answer.extend_from_slice(&[0, 0xc0, 0x2f, 0, 0, 15, 0, 16, 0, 11, 0, 9, 8]);
        answer.extend_from_slice(b"http/1.1");
        let cert = certificate(name, "Example Test CA");
        let mut flight = handshake(2, &answer);
        flight.extend(handshake(11, &cert));
        flight.extend(handshake(14, &[]));
        self.send(&mut c, false, &flight);
        self.send(&mut c, true, &[20, 3, 3, 0, 1, 1]);
        self.bulk(&mut c, false, 3, (300, 900));
        self.close(&mut c);
    }

    /// An old device the server refuses: a fatal TLS alert.
    fn outdated(&mut self) {
        let name = "legacy.example.org";
        let ip = self.lookup(name);
        let mut c = self.connect(ip, 443);
        let random = self.noise(32);
        self.send(&mut c, true, &hello_record(name, &random, &[], false));
        self.wait(20);
        self.send(&mut c, false, &record(21, &[2, 40]));
        self.close(&mut c);
    }

    /// Things that go wrong now and then, in turn.
    fn trouble(&mut self, k: u64) {
        match k % 3 {
            // a name that does not exist
            0 => {
                let (port, id) = (self.port(), self.next() as u16);
                let name = "printer.example.com";
                self.udp(true, home(ROUTER), port, 53, &dns(id, name, 1, None));
                self.wait(12);
                let mut m = dns(id, name, 1, None);
                m[2..4].copy_from_slice(&[0x81, 0x83]);
                m[9] = 1; // one authority record: the SOA of the zone
                let soa = [dns_name("ns.example.com"), dns_name("admin.example.com"), [0, 0, 0, 7].repeat(5)].concat();
                m.extend(rr("example.com", 6, &soa));
                self.udp(false, home(ROUTER), port, 53, &m);
            }
            // nobody listens on that port
            1 => {
                let ip = self.lookup("api.example.com");
                let mut c = Tcp { remote: ip, local_port: self.port(), remote_port: 8443, up: self.next() as u32, down: 0 };
                self.segment(&mut c, true, 0x02, &[]);
                self.wait(15);
                self.segment(&mut c, false, 0x14, &[]);
            }
            _ => {
                let ip = self.lookup("news.example.com");
                let mut c = self.connect(ip, 80);
                self.send(&mut c, true, b"GET /missing HTTP/1.1\r\nHost: news.example.com\r\n\r\n");
                self.wait(25);
                self.send(&mut c, false, b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                self.close(&mut c);
            }
        }
    }

    /// The less common record types, one per cycle.
    fn records(&mut self, k: u64) {
        let (name, kind, data): (&str, u16, Vec<u8>) = match k % 6 {
            0 => ("example.com", 65, [vec![0, 1, 0, 0, 1, 0, 6, 2, b'h', b'2', 2, b'h', b'3', 0, 4, 0, 4], vec![192, 0, 2, 33]].concat()),
            1 => ("example.com", 16, b"\x0ev=spf1 mx -all".to_vec()),
            2 => ("example.com", 15, [vec![0, 10], dns_name("mail.example.com")].concat()),
            3 => ("example.com", 2, dns_name("ns.example.com")),
            4 => ("_sip._udp.example.com", 33, [vec![0, 10, 0, 5, 0x13, 0xc4], dns_name("sip.example.com")].concat()),
            _ => ("10.2.0.192.in-addr.arpa", 12, dns_name("host.example.com")),
        };
        let (port, id) = (self.port(), self.next() as u16);
        self.udp(true, home(ROUTER), port, 53, &dns(id, name, kind, None));
        self.wait(12);
        let mut m = dns(id, name, kind, None);
        m[2..4].copy_from_slice(&[0x81, 0x80]);
        m[7] = 1; // one answer
        m.extend(rr(name, kind, &data));
        self.udp(false, home(ROUTER), port, 53, &m);
    }

    fn run(&mut self, habit: Habit, k: u64) {
        match habit {
            Habit::Video => self.https("video.example.net", 1, 16),
            Habit::Git => {
                // Mostly fetching, every third time pushing.
                let (up, down) = if k % 3 == 2 { (14, 3) } else { (2, 16) };
                self.https("git.example.org", up, down);
            }
            Habit::Assistant => self.https("api.example.com", 3, 5),
            Habit::Docs => self.quic("docs.example.org", 4, 9),
            Habit::Game => self.stream("play.example.net", k, 30_100, 2, (40, 120), (90, 300)),
            Habit::Social => self.quic("social.example.com", 3, 11),
            Habit::Backup => self.https("backup.example.org", 16, 1),
            Habit::Meeting => self.stream("meet.example.com", k, 30_200, 2, (500, 1100), (600, 1200)),
            Habit::News => self.http("news.example.com", "GET", ["/", "/world", "/weather", "/sport"][(k % 4) as usize], 3),
            Habit::Maps => self.quic("maps.example.net", 3, 8),
            Habit::Puzzle => self.http("puzzle.example.net", "GET", "/level/next", 2),
            Habit::Camera => self.https("cameras.example.net", 5, 1),
            Habit::Hub => self.http("hub.example.org", "POST", "/report/temperature", 1),
            Habit::Speaker => self.mdns(),
            Habit::Ping => self.ping(),
            Habit::Clock => self.ntp(),
            Habit::Lease => self.dhcp(),
            Habit::Neighbour => self.arp(NEIGHBOURS[(k % NEIGHBOURS.len() as u64) as usize]),
            Habit::Discovery => self.discovery(k),
            Habit::Windows => self.windows(),
            Habit::Advertise => self.advertise(),
            Habit::Shell => self.shell(),
            Habit::Sensor => self.sensor(),
            Habit::Caller => self.caller(),
            Habit::Updater => self.updater(),
            Habit::Outdated => self.outdated(),
            Habit::Trouble => self.trouble(k),
            Habit::Records => self.records(k),
        }
    }
}

fn record(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut r = vec![kind, 3, 3];
    r.extend_from_slice(&(body.len() as u16).to_be_bytes());
    r.extend_from_slice(body);
    r
}

fn handshake(kind: u8, body: &[u8]) -> Vec<u8> {
    let len = (body.len() as u32).to_be_bytes();
    let mut h = vec![kind, len[1], len[2], len[3]];
    h.extend_from_slice(body);
    record(22, &h)
}

/// One resource record with a TTL of five minutes.
fn rr(name: &str, kind: u16, data: &[u8]) -> Vec<u8> {
    let mut r = dns_name(name);
    r.extend_from_slice(&kind.to_be_bytes());
    r.extend_from_slice(&[0, 1, 0, 0, 1, 44]);
    r.extend_from_slice(&(data.len() as u16).to_be_bytes());
    r.extend_from_slice(data);
    r
}

fn client_hello(name: &str, random: &[u8], session: &[u8]) -> Vec<u8> {
    hello_record(name, random, session, true)
}

/// A ClientHello; `modern` offers TLS 1.3, otherwise 1.2 is the best it can do.
fn hello_record(name: &str, random: &[u8], session: &[u8], modern: bool) -> Vec<u8> {
    let n = name.len() as u16;
    let mut ext = Vec::new();
    let mut add = |kind: u16, data: &[u8]| {
        ext.extend_from_slice(&kind.to_be_bytes());
        ext.extend_from_slice(&(data.len() as u16).to_be_bytes());
        ext.extend_from_slice(data);
    };
    add(0, &[&(n + 3).to_be_bytes()[..], &[0], &n.to_be_bytes(), name.as_bytes()].concat());
    // groups: x25519, secp256r1
    add(10, &[0, 4, 0, 29, 0, 23]);
    add(13, &[0, 6, 4, 3, 8, 4, 4, 1]);
    add(16, b"\x00\x0c\x02h2\x08http/1.1");
    if modern {
        add(43, &[4, 3, 4, 3, 3]);
    }
    let ciphers: &[u16] = if modern { &[0x1301, 0x1302, 0x1303, 0xc02b, 0xc02f] } else { &[0xc02b, 0xc02f, 0x009c, 0x002f] };
    let mut b = vec![3, 3];
    b.extend_from_slice(random);
    b.push(session.len() as u8);
    b.extend_from_slice(session);
    b.extend_from_slice(&(2 * ciphers.len() as u16).to_be_bytes());
    for c in ciphers {
        b.extend_from_slice(&c.to_be_bytes());
    }
    b.extend_from_slice(&[1, 0]);
    b.extend_from_slice(&(ext.len() as u16).to_be_bytes());
    b.extend(ext);
    handshake(1, &b)
}

/// A DER item.
fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let n = content.len();
    let mut out = vec![tag];
    match n {
        0..=127 => out.push(n as u8),
        128..=255 => out.extend_from_slice(&[0x81, n as u8]),
        _ => out.extend_from_slice(&[0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend_from_slice(content);
    out
}

/// The body of a Certificate message with one invented, unsigned certificate.
fn certificate(name: &str, issuer: &str) -> Vec<u8> {
    let common = |s: &str| der(0x30, &der(0x31, &der(0x30, &[der(0x06, &[0x55, 4, 3]), der(0x0c, s.as_bytes())].concat())));
    let algorithm = der(0x30, &der(0x06, &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 0x0b]));
    let validity = der(0x30, &[der(0x17, b"260101000000Z"), der(0x17, b"270101000000Z")].concat());
    let key = der(0x30, &[algorithm.clone(), der(0x03, &[0; 65])].concat());
    let names = der(0x30, &[der(0x82, name.as_bytes()), der(0x82, format!("www.{name}").as_bytes())].concat());
    let san = der(0x30, &[der(0x06, &[0x55, 0x1d, 0x11]), der(0x04, &names)].concat());
    let body = [der(0xa0, &der(0x02, &[2])), der(0x02, &[1]), algorithm.clone(), common(issuer), validity, common(name), key, der(0xa3, &der(0x30, &san))].concat();
    let cert = der(0x30, &[der(0x30, &body), algorithm, der(0x03, &[0; 65])].concat());
    let length = |n: usize| [0, (n >> 8) as u8, n as u8];
    [&length(cert.len() + 3)[..], &length(cert.len()), &cert].concat()
}

fn server_hello(random: &[u8], session: &[u8]) -> Vec<u8> {
    let mut b = vec![3, 3];
    b.extend_from_slice(random);
    b.push(session.len() as u8);
    b.extend_from_slice(session);
    b.extend_from_slice(&[0x13, 0x01, 0, 0, 6, 0, 43, 0, 2, 3, 4]);
    handshake(2, &b)
}

/// Packets with timestamps in `[from_us, to_us)`. A pure function of its arguments.
pub fn packets(from_us: u64, to_us: u64) -> Vec<RawPacket> {
    let from = from_us.max(to_us.saturating_sub(MAX_SPAN));
    let mut out = Vec::new();
    if from >= to_us {
        return out;
    }
    for (index, &(habit, host, period, phase)) in HABITS.iter().enumerate() {
        let (period, phase) = (period * 1000, phase * 1000);
        let mut k = from.saturating_sub(phase + LOOKBACK) / period;
        loop {
            let start = k.saturating_mul(period).saturating_add(phase);
            if start >= to_us {
                break;
            }
            let seed = hash((index as u64) << 48 ^ k);
            // A little jitter so that the habits do not look like clockwork.
            let mut script = Script { out: Vec::new(), now: start.saturating_add(seed % 300_000), host, random: seed };
            script.run(habit, k);
            out.extend(
                script
                    .out
                    .into_iter()
                    .filter(|(ts, _)| (from..to_us).contains(ts))
                    .map(|(ts_us, data)| RawPacket { ts_us, orig_len: data.len() as u32, data }),
            );
            k += 1;
        }
    }
    // Stable: packets with the same time keep the order of the habits.
    out.sort_by_key(|p| p.ts_us);
    out
}

#[cfg(test)]
mod tests {
    use super::super::dissect::tests::{check, shape, truncate};
    use super::super::{pcap, Proto};
    use super::*;
    use std::collections::{HashMap, HashSet};
    use std::net::IpAddr;

    const T: u64 = 1_700_000_000_000_000;

    #[test]
    fn windows_fit_together() {
        let whole = packets(T, T + 40_000_000);
        let mut parts = Vec::new();
        let mut at = T;
        for step in [1, 7_000, 333_333, 1_000_000, 4_321_000, 12_000_000, 40_000_000] {
            let end = (at + step).min(T + 40_000_000);
            parts.extend(packets(at, end));
            at = end;
        }
        assert_eq!(at, T + 40_000_000);
        assert_eq!(whole, parts);
    }

    #[test]
    fn huge_and_empty_ranges() {
        assert!(packets(T, T).is_empty());
        assert!(packets(T + 1, T).is_empty());
        assert_eq!(packets(0, T), packets(T - MAX_SPAN, T));
        assert!(!packets(0, 1_000_000).is_empty());
    }

    #[test]
    fn rate_is_lively_but_small() {
        for start in [T, T + 3_600_000_000, T + 86_400_000_000] {
            let rate = packets(start, start + 60_000_000).len() / 60;
            assert!((20..=45).contains(&rate), "{rate} packets per second");
        }
    }

    #[test]
    fn scripts_fit_in_the_lookback() {
        for &(habit, host, ..) in HABITS {
            for k in 0..40 {
                let mut s = Script { out: Vec::new(), now: 0, host, random: k };
                s.run(habit, k);
                assert!(s.now + 300_000 < LOOKBACK, "{}", s.now);
            }
        }
    }

    #[test]
    fn every_frame_is_understood_and_valid() {
        let list = packets(T, T + 100_000_000);
        let mut seen = HashSet::new();
        for p in &list {
            let d = check(&p.data);
            assert_ne!(d.proto, Proto::Other, "{}", d.info);
            assert!(!d.info.contains("Truncated") && !d.info.contains("Malformed"), "{}", d.info);
            assert!(p.data.len() <= 1514 && p.orig_len as usize == p.data.len());
            seen.insert(d.proto.label());
            if p.data[12..14] == [8, 0] {
                assert_eq!(checksum(&[&p.data[14..34]]), 0);
            }
        }
        for want in ["ARP", "ICMP", "TCP", "UDP", "DNS", "mDNS", "DHCP", "NTP", "TLS", "QUIC", "HTTP"] {
            assert!(seen.contains(want), "{want} is missing");
        }
    }

    #[test]
    fn names_are_looked_up_before_they_are_used() {
        let mut names: HashMap<IpAddr, String> = HashMap::new();
        let mut asked = 0;
        // Streams only look their host up now and then, so give them time to do it.
        for p in packets(T, T + 110_000_000) {
            let d = check(&p.data);
            names.extend(d.names.clone());
            if matches!(d.proto, Proto::Tls | Proto::Http) && d.server_name.is_some() && p.ts_us > T + LOOKBACK {
                let name = d.server_name.clone().unwrap();
                assert_eq!(names.get(&d.dst_ip.unwrap()), Some(&name), "{}", d.info);
                assert!(name.contains(".example."));
                asked += 1;
            }
        }
        assert!(asked > 30);
    }

    #[test]
    fn survives_pcap_and_truncation() {
        let list = packets(T, T + 60_000_000);
        assert_eq!(pcap::from_bytes(&pcap::to_bytes(&list), usize::MAX).unwrap(), list);
        let mut kinds = HashSet::new();
        for p in &list {
            check(&p.data);
            if kinds.insert(shape(&p.data)) {
                truncate(&p.data);
            }
        }
        assert!(kinds.iter().any(|k| k.1.contains(&"Server name (SNI)")));
    }

    /// Writes a capture to look at with other tools:
    /// `SAMPLE_PCAP=/path/x.pcap cargo test sample::tests::export -- --ignored`
    #[test]
    #[ignore]
    fn export() {
        if let Ok(path) = std::env::var("SAMPLE_PCAP") {
            std::fs::write(path, pcap::to_bytes(&packets(T, T + 60_000_000))).unwrap();
        }
    }

    #[cfg(feature = "gui")]
    #[test]
    fn devices_are_the_ones_of_the_sample_home() {
        let sim = crate::sim::Sim::new();
        let hosts = HABITS.iter().map(|h| h.1).chain(NEIGHBOURS).filter(|&h| h != ROUTER);
        for h in hosts {
            let ip = format!("10.0.0.{h}");
            let d = sim.devices.iter().find(|d| d.ip == ip).expect("device in sim.rs");
            let m = mac(h).map(|b| format!("{b:02X}")).join(":");
            assert_eq!(d.mac, m);
        }
    }
}
