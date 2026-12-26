//! A made-up home network. Everything here is invented sample data: names, addresses
//! and traffic belong to nobody. Traffic curves are pure functions of time, so the live
//! chart and its history always agree.
use crate::icons::Kind;

pub fn hash(n: u64) -> f32 {
    let mut x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(0x1234_5678_9ABC_DEF1);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x >> 40) as f32 / (1u64 << 24) as f32
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Band { Wired, G5, G24, Iot }

impl Band {
    pub fn label(self) -> &'static str {
        match self { Band::Wired => "Wired", Band::G5 => "5 GHz", Band::G24 => "2.4 GHz", Band::Iot => "IoT" }
    }
}

pub struct Device {
    pub name: &'static str,
    pub model: &'static str,
    pub ip: &'static str,
    pub mac: String,
    pub kind: Kind,
    pub band: Band,
    pub up: f32,
    pub down: f32,
    pub ap: usize,
    pub dbm: i32,
    pub port: u8,
    pub paused: bool,
    pub limit: Option<u32>,
    pub gb24: f32,
    pub seed: u64,
}

pub struct AccessPt { pub name: &'static str, pub room: &'static str, pub ch5: u32, pub ch24: u32, pub clients: u32 }

pub struct Container { pub live: bool, pub name: &'static str, pub image: &'static str, pub port: &'static str, pub running: bool, pub cpu: f32, pub mem: u32, pub uptime: &'static str }

pub struct Group { pub name: &'static str, pub kind: &'static str, pub nodes: Vec<&'static str>, pub sel: usize, pub latency: Vec<u32> }

pub struct Conn { pub host: &'static str, pub app: &'static str, pub rule: &'static str, pub chain: &'static str, pub up: f32, pub down: f32, pub device: &'static str }

pub struct Event { pub at: u32, pub text: &'static str, pub tone: u8 }

/// Time origin: keeps every "seconds ago" lookup positive.
pub const T0: f64 = 100_000.0;

pub struct Sim {
    pub time: f64,
    pub devices: Vec<Device>,
    pub aps: Vec<AccessPt>,
    pub containers: Vec<Container>,
    pub groups: Vec<Group>,
    pub conns: Vec<Conn>,
    pub events: Vec<Event>,
    pub proxy_mode: usize,
    pub start_clock: u32,
    /// Present while connected to a real OpenWrt router.
    pub real: Option<crate::openwrt::Real>,
}

fn dev(i: u32, name: &'static str, model: &'static str, kind: Kind, band: Band, up: f32, down: f32, ap: usize, dbm: i32, port: u8, gb: f32) -> Device {
    let ip: &'static str = Box::leak(format!("10.0.0.{i}").into_boxed_str());
    Device { name, model, ip, mac: format!("02:4C:AB:00:00:{i:02X}"), kind, band, up, down, ap, dbm, port, paused: false, limit: None, gb24: gb, seed: i as u64 * 7919 }
}

impl Sim {
    pub fn new() -> Self {
        use Band::*;
        use Kind::*;
        let devices = vec![
            dev(10, "Studio Mac Studio", "Desktop workstation", Desktop, Wired, 9.0, 118.0, 0, 0, 3, 45.7),
            dev(20, "MacBook Pro 14", "Laptop", Laptop, G5, 4.2, 56.0, 1, -44, 0, 13.3),
            dev(11, "Living Room TV", "Streaming box", Tv, Wired, 0.4, 34.0, 0, 0, 4, 8.9),
            dev(26, "PlayStation 5", "Game console", Console, G5, 1.4, 31.0, 1, -47, 0, 6.1),
            dev(21, "Phone Pro 17", "Phone", Phone, G5, 1.8, 22.0, 1, -51, 0, 4.5),
            dev(12, "NAS Backup", "Storage server", Nas, Wired, 11.0, 7.0, 0, 0, 5, 4.1),
            dev(23, "Tablet Pro 11", "Tablet", Tablet, G5, 0.9, 18.0, 2, -53, 0, 3.3),
            dev(22, "Pixel 11", "Phone", Phone, G5, 1.1, 12.0, 2, -48, 0, 2.8),
            dev(24, "Kids Tablet", "Tablet", Tablet, G5, 0.5, 15.0, 2, -61, 0, 2.4),
            dev(25, "Guest Laptop", "Laptop", Laptop, G5, 1.4, 8.0, 1, -59, 0, 1.9),
            dev(29, "Living Room Projector", "Projector", Tv, G5, 0.3, 14.0, 1, -52, 0, 1.7),
            dev(28, "Smart Speaker mini", "Speaker", Speaker, G5, 0.1, 0.8, 1, -50, 0, 0.4),
            dev(40, "Hallway Camera", "Camera", Camera, Iot, 2.1, 0.1, 1, -57, 0, 1.2),
            dev(41, "Balcony Camera", "Camera", Camera, Iot, 1.8, 0.1, 2, -63, 0, 1.0),
            dev(42, "Robot Vacuum", "Vacuum", Appliance, Iot, 0.02, 0.01, 1, -60, 0, 0.1),
            dev(43, "Living Room AC", "Air conditioner", Appliance, Iot, 0.01, 0.01, 1, -55, 0, 0.0),
            dev(44, "Bedroom AC", "Air conditioner", Appliance, Iot, 0.01, 0.01, 2, -49, 0, 0.0),
            dev(45, "Fridge", "Appliance", Appliance, Iot, 0.01, 0.01, 1, -64, 0, 0.0),
            dev(46, "Washer", "Appliance", Appliance, Iot, 0.01, 0.01, 2, -66, 0, 0.0),
            dev(47, "Study Air Purifier", "Appliance", Appliance, Iot, 0.01, 0.01, 1, -62, 0, 0.0),
            dev(48, "Dining Ceiling Light", "Smart light", Light, G24, 0.01, 0.01, 1, -54, 0, 0.0),
            dev(49, "Study Curtain", "Smart curtain", Light, G24, 0.01, 0.01, 2, -56, 0, 0.0),
            dev(27, "Smart Watch", "Watch", Watch, G24, 0.02, 0.1, 1, -58, 0, 0.0),
            dev(30, "Visitor Phone", "Phone", Phone, G5, 0.4, 5.0, 1, -62, 0, 0.6),
            dev(31, "Desk Lamp", "Smart light", Light, G24, 0.01, 0.01, 2, -61, 0, 0.0),
            dev(32, "Doorbell", "Camera", Camera, Iot, 0.9, 0.1, 1, -65, 0, 0.5),
        ];
        let aps = vec![
            AccessPt { name: "Living Room AP", room: "Living room", ch5: 149, ch24: 6, clients: 14 },
            AccessPt { name: "Bedroom AP", room: "Bedroom", ch5: 44, ch24: 11, clients: 7 },
        ];
        let containers = vec![
            Container { live: false, name: "home-assistant", image: "ghcr.io/home-assistant/home-assistant", port: "8123", running: true, cpu: 2.4, mem: 612, uptime: "12d 4h" },
            Container { live: false, name: "jellyfin", image: "jellyfin/jellyfin", port: "8096", running: true, cpu: 1.1, mem: 842, uptime: "12d 4h" },
            Container { live: false, name: "adguard", image: "adguard/adguardhome", port: "3000", running: true, cpu: 0.6, mem: 148, uptime: "42d 1h" },
            Container { live: false, name: "caddy-tls", image: "caddy", port: "443", running: true, cpu: 0.1, mem: 36, uptime: "42d 1h" },
            Container { live: false, name: "samba", image: "dperson/samba", port: "445", running: true, cpu: 0.3, mem: 62, uptime: "42d 1h" },
            Container { live: false, name: "mihomo", image: "metacubex/mihomo", port: "9090", running: true, cpu: 3.2, mem: 214, uptime: "6d 9h" },
            Container { live: false, name: "grafana", image: "grafana/grafana", port: "3001", running: true, cpu: 0.8, mem: 256, uptime: "21d 2h" },
            Container { live: false, name: "photoprism", image: "photoprism/photoprism", port: "2342", running: true, cpu: 0.4, mem: 1210, uptime: "3d 7h" },
        ];
        let groups = vec![
            Group { name: "Main", kind: "Selector", nodes: vec!["Auto", "Fast nodes", "Home relay", "DIRECT"], sel: 0, latency: vec![38, 41, 22, 3] },
            Group { name: "Auto", kind: "URLTest", nodes: vec!["Frankfurt 01", "Vienna 02", "Amsterdam 03"], sel: 1, latency: vec![44, 37, 52] },
            Group { name: "Streaming", kind: "Selector", nodes: vec!["Main", "Amsterdam 03", "Vienna 02"], sel: 0, latency: vec![38, 52, 37] },
            Group { name: "Work", kind: "Selector", nodes: vec!["DIRECT", "Main"], sel: 0, latency: vec![3, 38] },
            Group { name: "Smart home", kind: "Selector", nodes: vec!["DIRECT", "Home relay"], sel: 0, latency: vec![3, 22] },
        ];
        let conns = vec![
            Conn { host: "cdn.example-video.net", app: "Video", rule: "DOMAIN-SUFFIX", chain: "Streaming > Vienna 02", up: 0.2, down: 48.0, device: "Living Room TV" },
            Conn { host: "api.example-ai.com", app: "AI / LLM", rule: "RULE-SET ai", chain: "Main > Auto > Vienna 02", up: 0.4, down: 3.1, device: "MacBook Pro 14" },
            Conn { host: "git.example-code.org", app: "Development", rule: "DOMAIN-SUFFIX", chain: "Main > Auto > Vienna 02", up: 4.9, down: 12.0, device: "Studio Mac Studio" },
            Conn { host: "files.example-cloud.io", app: "Cloud", rule: "GEOIP", chain: "DIRECT", up: 14.0, down: 6.2, device: "NAS Backup" },
            Conn { host: "play.example-games.net", app: "Gaming", rule: "PROCESS-NAME", chain: "DIRECT", up: 1.2, down: 22.0, device: "PlayStation 5" },
            Conn { host: "sync.example-notes.app", app: "Cloud", rule: "DOMAIN-KEYWORD", chain: "Main > Home relay", up: 0.3, down: 0.9, device: "Phone Pro 17" },
            Conn { host: "mqtt.local-hub", app: "Smart home", rule: "IP-CIDR", chain: "DIRECT", up: 0.02, down: 0.02, device: "Fridge" },
            Conn { host: "meet.example-call.com", app: "Work", rule: "DOMAIN-SUFFIX", chain: "Work > DIRECT", up: 2.2, down: 3.4, device: "Guest Laptop" },
        ];
        let events = vec![
            Event { at: 12 * 60 + 41, text: "Phone Pro 17 roamed from Bedroom AP to Living Room AP", tone: 0 },
            Event { at: 12 * 60 + 12, text: "Speed test finished: 940 / 880 Mbps", tone: 1 },
            Event { at: 11 * 60 + 30, text: "Visitor Phone joined the 5 GHz network", tone: 0 },
            Event { at: 10 * 60 + 5, text: "Container photoprism restarted", tone: 2 },
            Event { at: 8 * 60 + 47, text: "Proxy rules updated (3 sets)", tone: 1 },
            Event { at: 6 * 60 + 2, text: "Smart Watch went offline", tone: 2 },
            Event { at: 3 * 60 + 15, text: "Nightly snapshot completed (4.2 GB)", tone: 1 },
            Event { at: 30, text: "WAN reconnected after a 4 s drop", tone: 3 },
        ];
        Sim { time: T0, devices, aps, containers, groups, conns, events, proxy_mode: 1, start_clock: 12 * 3600 + 58 * 60, real: None }
    }

    /// For a real router: no made-up devices or containers, only what it reports.
    pub fn empty() -> Self {
        Sim { devices: Vec::new(), containers: Vec::new(), ..Sim::new() }
    }

    pub fn clock(&self, offset: f64) -> String {
        let t = (self.start_clock as f64 + (self.time - T0) + offset).max(0.0) as u32 % 86400;
        format!("{:02}:{:02}", t / 3600, (t / 60) % 60)
    }

    /// WAN rate (up, down) in Mbps at time `t` (seconds).
    pub fn wan(&self, t: f64) -> (f32, f32) {
        if let Some(r) = &self.real {
            let ago = (self.time - t).round().max(0.0) as usize;
            let (up, down) = r.hist.iter().rev().nth(ago).copied().unwrap_or_default();
            return (up.unwrap_or(0.0), down.unwrap_or(0.0));
        }
        let k = t.floor();
        let n = hash(k as u64 * 3 + 1);
        let burst = hash((k / 9.0) as u64 + 77);
        let slow = (k * 0.021).sin() as f32 * 35.0 + ((k * 0.07) + 1.3).sin() as f32 * 22.0;
        let spike = if burst > 0.72 { (burst - 0.72) * 520.0 * (0.4 + hash(k as u64 + 5)) } else { 0.0 };
        let r = hash(k as u64 * 7 + 3);
        let down = ((62.0 + slow * 0.6) * (0.42 + 0.75 * r) + spike * 0.5 + n * 14.0).max(3.0);
        let up = ((down * 0.2) + 3.0 + ((k * 0.05).sin() as f32 * 3.0) + hash(k as u64 * 5 + 2) * 16.0).max(0.6);
        (up, down)
    }

    /// Portion that travels through the proxy.
    pub fn proxy(&self, t: f64) -> (f32, f32) {
        let (u, d) = self.wan(t);
        let share = 0.35 + 0.15 * ((t * 0.013).sin() as f32);
        (u * share * 0.8, d * share)
    }

    pub fn device_rate(&self, d: &Device, t: f64) -> (f32, f32) {
        if d.paused {
            return (0.0, 0.0);
        }
        let k = t.floor() as u64;
        let f = 0.35 + hash(k * 13 + d.seed) * 1.3;
        let mut r = (d.up * f, d.down * f);
        if let Some(l) = d.limit {
            r.0 = r.0.min(l as f32);
            r.1 = r.1.min(l as f32);
        }
        r
    }

    pub fn cpu(&self, t: f64) -> f32 {
        7.0 + 6.0 * ((t * 0.08).sin() as f32).abs() + hash(t as u64 + 9) * 6.0
    }
    pub fn temp(&self, t: f64) -> f32 {
        if let Some(c) = self.real.as_ref().and_then(|r| r.snap.temp_c) { return c; }
        41.0 + 3.0 * ((t * 0.01).sin() as f32) + hash(t as u64 / 3 + 2) * 1.5
    }
    pub fn power(&self, t: f64) -> f32 {
        5.8 + 0.6 * ((t * 0.02).sin() as f32) + hash(t as u64 + 31) * 0.4
    }
    pub fn latency(&self, i: usize, t: f64) -> f32 {
        let base = [3.2, 8.2, 40.0, 37.0, 61.0][i % 5];
        base * (0.92 + 0.16 * hash(t as u64 / 4 + i as u64 * 11))
    }

    pub fn clients_online(&self) -> usize {
        if self.real.is_some() { self.devices.len() } else { self.devices.len() + 1 }
    }

    /// Show the containers that Docker on the router reports; none is an answer too.
    pub fn adopt_containers(&mut self, list: &[crate::openwrt::ContainerInfo]) {
        let same = list.len() == self.containers.len() && list.iter().zip(&self.containers).all(|(l, c)| c.live && c.name == l.name && c.running == l.running && c.uptime == l.status);
        if same { return; }
        let leak = |s: &str| -> &'static str { Box::leak(s.to_string().into_boxed_str()) };
        self.containers = list.iter().map(|l| Container { live: true, name: leak(&l.name), image: leak(&l.image), port: leak(&l.port), running: l.running, cpu: 0.0, mem: 0, uptime: leak(&l.status) }).collect();
    }

    /// Show the router's DHCP leases as the clients, also when there are none.
    pub fn adopt_leases(&mut self, leases: &[crate::openwrt::Lease]) {
        let same = leases.len() == self.devices.len() && leases.iter().zip(&self.devices).all(|(l, d)| d.mac == l.mac && d.ip == l.ip && d.name == l.hostname);
        if same { return; }
        self.devices = leases.iter().enumerate().map(|(i, l)| {
            let name: &'static str = Box::leak(l.hostname.clone().into_boxed_str());
            let ip: &'static str = Box::leak(l.ip.clone().into_boxed_str());
            let lower = l.hostname.to_lowercase();
            let kind = if lower.contains("phone") { Kind::Phone } else if lower.contains("nas") { Kind::Nas }
                else if lower.contains("tv") { Kind::Tv } else if lower.contains("book") || lower.contains("laptop") { Kind::Laptop }
                else if lower.contains("cam") { Kind::Camera } else if lower.contains("pad") || lower.contains("tab") { Kind::Tablet } else { Kind::Desktop };
            let h = |k: u64| hash(i as u64 * 31 + k);
            Device { name, model: "From DHCP lease", ip, mac: l.mac.clone(), kind, band: Band::Wired, up: 0.5 + h(1) * 8.0, down: 2.0 + h(2) * 60.0,
                ap: 0, dbm: 0, port: 0, paused: false, limit: None, gb24: h(3) * 20.0, seed: i as u64 * 7919 + 13 }
        }).collect();
    }
}

pub fn fmt_rate(mbps: f32) -> String {
    if mbps >= 1000.0 { format!("{:.2} Gbps", mbps / 1000.0) }
    else if mbps >= 100.0 { format!("{:.0} Mbps", mbps) }
    else if mbps >= 1.0 { format!("{:.1} Mbps", mbps) }
    else { format!("{:.0} Kbps", mbps * 1000.0) }
}

pub fn fmt_gb(gb: f32) -> String {
    if gb >= 1000.0 { format!("{:.2} TB", gb / 1000.0) } else if gb >= 10.0 { format!("{:.0} GB", gb) } else { format!("{:.1} GB", gb) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traffic_is_deterministic_and_positive() {
        let s = Sim::new();
        for k in 0..2000 {
            let (u, d) = s.wan(T0 - k as f64);
            assert!(u > 0.0 && d > 0.0, "rates must stay above zero");
            assert_eq!(s.wan(T0 - k as f64), (u, d));
        }
    }

    #[test]
    fn formats_rates_and_sizes() {
        assert_eq!(fmt_rate(0.5), "500 Kbps");
        assert_eq!(fmt_rate(73.24), "73.2 Mbps");
        assert_eq!(fmt_rate(1080.0), "1.08 Gbps");
        assert_eq!(fmt_gb(174.0), "174 GB");
        assert_eq!(fmt_gb(4.1), "4.1 GB");
    }

    #[test]
    fn paused_and_limited_devices_follow_their_controls() {
        let mut s = Sim::new();
        s.devices[0].paused = true;
        assert_eq!(s.device_rate(&s.devices[0], s.time), (0.0, 0.0));
        s.devices[0].paused = false;
        s.devices[0].limit = Some(5);
        let (u, d) = s.device_rate(&s.devices[0], s.time);
        assert!(u <= 5.0 && d <= 5.0);
    }

    #[test]
    fn real_router_history_replaces_sample_curves() {
        let mut s = Sim::new();
        let mut r = crate::openwrt::Real::new(crate::openwrt::Snapshot::default());
        r.rate = (Some(3.0), Some(9.0));
        r.push_sample();
        s.real = Some(r);
        assert_eq!(s.wan(s.time), (3.0, 9.0));
        assert_eq!(s.wan(s.time - 50.0), (0.0, 0.0));
    }

    #[test]
    fn leases_become_clients() {
        let mut s = Sim::new();
        let leases = vec![crate::openwrt::Lease { hostname: "my-phone".into(), ip: "192.168.1.5".into(), mac: "AA:BB:CC:00:00:01".into() }];
        s.adopt_leases(&leases);
        assert_eq!(s.devices.len(), 1);
        assert_eq!(s.devices[0].kind, Kind::Phone);
        let moved = crate::openwrt::Lease { ip: "192.168.1.6".into(), ..leases[0].clone() };
        s.adopt_leases(&[moved]);
        assert_eq!(s.devices[0].ip, "192.168.1.6");
    }

    #[test]
    fn nothing_made_up_stays_when_the_router_lists_nothing() {
        assert!(Sim::empty().devices.is_empty() && Sim::empty().containers.is_empty());
        let mut s = Sim::new();
        s.adopt_leases(&[]);
        s.adopt_containers(&[]);
        assert!(s.devices.is_empty() && s.containers.is_empty());
    }
}
