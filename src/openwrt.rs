//! Talks to a real OpenWrt router through its standard `ubus` JSON-RPC interface
//! (`uhttpd-mod-ubus` + `rpcd`, plain HTTP on the LAN): reads status and sends commands.
//! Also contains a tiny stand-in router (`--mock-openwrt <port>`) so everything can be
//! tested in Docker without hardware.
use crate::clock::Instant;
use crate::speedtest;
use serde_json::Value;
use std::collections::VecDeque;
use std::net::Ipv6Addr;
native! {
    use crate::speedtest::Part;
    use serde_json::json;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;
}

pub const NULL_SESSION: &str = "00000000000000000000000000000000";
const PAUSE_PREFIX: &str = "rustylab_pause_";
/// Upload body on the router (in memory), removed after the speed test.
const SPEED_FILE: &str = "/tmp/rustylab-speed.bin";
const FETCH_STREAMS: usize = 4;
/// Download sizes in bytes and upload sizes in 64 KiB blocks. Fixed, because the permission file
/// lists every command in full: a `*` in it would also let extra arguments through.
const DOWN_STEPS: [u64; 5] = [250_000, 1_000_000, 2_500_000, 10_000_000, 25_000_000];
const UP_STEPS: [u64; 6] = [4, 8, 16, 32, 64, 128];

/// The largest step that is not above `want`, or the smallest one.
fn step(steps: &[u64], want: u64) -> u64 {
    steps.iter().rev().copied().find(|s| *s <= want).unwrap_or(steps[0])
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lease {
    pub hostname: String,
    pub ip: String,
    pub mac: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ContainerInfo {
    pub name: String,
    pub image: String,
    pub running: bool,
    pub port: String,
    pub status: String,
}

/// Why a part of the router could not be read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Missing {
    /// The router has no such service: a package is not installed.
    NotInstalled,
    /// The permission file is not on the router.
    Denied,
    /// It answered something else, or nothing.
    Failed,
}

impl Missing {
    /// `uhttpd` answers for services it does not know and for missing permissions by itself.
    fn from_error(e: String) -> Missing {
        let e = e.to_lowercase();
        if e.contains("object not found") {
            Missing::NotInstalled
        } else if e.contains("access denied") {
            Missing::Denied
        } else {
            Missing::Failed
        }
    }
}

/// A network socket of the router. Received and sent are as the router sees them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Port {
    pub name: String,
    /// Whether something is connected.
    pub link: Option<bool>,
    /// Mbps and full duplex, as agreed with the other end.
    pub speed: Option<(u32, bool)>,
    pub rx_bytes: Option<u64>,
    pub tx_bytes: Option<u64>,
    /// Mbps since the reading before, filled in by [`Real`].
    pub rx_mbps: Option<f32>,
    pub tx_mbps: Option<f32>,
}

/// A device connected over Wi-Fi.
#[derive(Clone, Debug, PartialEq)]
pub struct Station {
    pub mac: String,
    /// dBm
    pub signal: Option<i32>,
    /// Mbps the radio link allows right now, from and to the device.
    pub rx_link: Option<f32>,
    pub tx_link: Option<f32>,
    /// Bytes the access point has received from and sent to the device since it joined.
    pub rx_bytes: Option<u64>,
    pub tx_bytes: Option<u64>,
    /// Mbps since the reading before, as the access point sees it, filled in by [`Real`].
    pub rx_mbps: Option<f32>,
    pub tx_mbps: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WifiNetwork {
    /// Empty while the network is off.
    pub device: String,
    pub ssid: String,
    /// `ap`, `sta`, …
    pub mode: String,
    pub noise: Option<i32>,
    pub stations: Result<Vec<Station>, Missing>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Radio {
    pub name: String,
    pub up: Option<bool>,
    pub band: Option<&'static str>,
    /// The channel in use, else the configured one, which may be `auto`.
    pub channel: Option<String>,
    pub width_mhz: Option<u32>,
    pub networks: Vec<WifiNetwork>,
}

/// Ports and Wi-Fi. Asked for less often than the counters.
#[derive(Clone, Debug)]
pub struct Hardware {
    pub ports: Result<Vec<Port>, Missing>,
    pub radios: Result<Vec<Radio>, Missing>,
    /// The socket behind the WAN, e.g. `eth1` for `pppoe-wan`.
    pub wan_port: Option<String>,
    /// When the port counters were read.
    pub at: Instant,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// When the counters were read, in milliseconds of the router's own clock. Only the agent says it.
    pub taken_ms: Option<u64>,
    pub hostname: String,
    pub model: String,
    pub release: String,
    pub uptime_s: u64,
    pub load1: f32,
    pub mem_total: u64,
    pub mem_free: u64,
    /// `None` when the lease file could not be read, which is not the same as no devices.
    pub leases: Option<Vec<Lease>>,
    /// Counters of the WAN device; `None` when there is no reading.
    pub rx_bytes: Option<u64>,
    pub tx_bytes: Option<u64>,
    pub wan_ip: Option<String>,
    /// `None` when it was not asked about this time.
    pub hw: Option<Hardware>,
    pub temp_c: Option<f32>,
    /// MAC addresses currently blocked by a RustyLab pause rule in the router firewall.
    /// `None` when the firewall could not be read.
    pub paused: Option<Vec<String>>,
    /// `None` when Docker was not asked about this time (or is not installed).
    pub containers: Option<Vec<ContainerInfo>>,
    /// The kernel's connection table; `None` when it was not asked for or could not be read.
    pub conntrack: Option<String>,
    /// Whether this poll asked for the table (tells "failed" from "not this time").
    pub conntrack_asked: bool,
    /// The LAN's public IPv6 /64s.
    pub lan6: Vec<Ipv6Addr>,
    /// Whether flow offloading is on; `None` when the firewall could not be read.
    pub offload: Option<bool>,
    pub metrics: Metrics,
    /// Asked for now and then; `None` when this reading does not carry it.
    pub history: Option<History>,
}

/// What only the agent measures. `None` means not measured, never zero.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metrics {
    /// Processor use in percent since the reading before.
    pub cpu: Option<f32>,
    /// Connections the router tracks now, and the most it can.
    pub connections: Option<(u64, u64)>,
    /// Bytes of the router's storage: in all and free.
    pub disk: Option<(u64, u64)>,
    /// Round trip to fixed hosts on the internet; `ms` is `None` when the host did not answer.
    pub pings: Vec<Ping>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ping {
    pub host: String,
    pub ms: Option<f32>,
}

/// Internet traffic of the last day in equal steps, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    pub step_s: u32,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    /// Seconds between the end of this step and the moment the answer was made.
    pub age_s: u64,
    /// Bytes received and sent; `None` where nothing was measured.
    pub rx: Option<u64>,
    pub tx: Option<u64>,
    /// Whether the internet connection was up; `None` where that is not known.
    pub up: Option<bool>,
}

/// Things the UI can ask the router to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Reboot,
    ReconnectWan,
    Exec { label: String, command: String, params: Vec<String> },
    Pause { mac: String, pause: bool },
    Docker { name: String, action: String },
    /// Runs beside the polling and answers with `Msg::Speed`.
    SpeedTest,
}

pub enum Msg {
    Snapshot(Result<Snapshot, String>),
    Done(String, Result<String, String>),
    Speed(speedtest::Event),
}

/// (upload, download) in Mbps. `None` means not measured, which is not the same as zero.
pub type Rate = (Option<f32>, Option<f32>);

/// What the UI keeps about a connected router.
pub struct Real {
    pub snap: Snapshot,
    /// Measured between the last two polls.
    pub rate: Rate,
    /// One sample per second, newest last; a missing measurement stays a gap.
    pub hist: VecDeque<Rate>,
    last: Option<(Option<u64>, Option<u64>, Instant)>,
    pub last_push: f64,
    /// The router told these before. Its pages then stay open and say that it does not now.
    pub had_containers: bool,
    pub had_hw: bool,
}

impl Real {
    pub fn new(snap: Snapshot) -> Self {
        Self::read_at(snap, Instant::now())
    }

    pub fn read_at(snap: Snapshot, at: Instant) -> Self {
        let mut r = Real { snap: Snapshot::default(), rate: (None, None), hist: VecDeque::new(), last: None, last_push: 0.0, had_containers: false, had_hw: false };
        r.update(snap, at);
        r
    }

    pub fn update(&mut self, mut snap: Snapshot, at: Instant) {
        if let Some((rx, tx, t0)) = self.last {
            let dt = at.duration_since(t0).as_secs_f32();
            if dt > 0.2 {
                self.rate = (mbps(tx, snap.tx_bytes, dt), mbps(rx, snap.rx_bytes, dt));
            }
        }
        // The agent answers in full every time: what is missing there is no longer known.
        let whole = snap.taken_ms.is_some();
        // keep the last container list when this poll did not ask for one
        if snap.containers.is_none() && !whole {
            snap.containers = self.snap.containers.take();
        }
        match (&mut snap.hw, self.snap.hw.take()) {
            // the agent repeats a reading until there is a new one: it keeps its speeds
            (Some(now), Some(before)) if now.at == before.at => *now = before,
            (Some(now), Some(before)) => {
                port_speeds(&before, now);
                station_speeds(&before, now);
            }
            (none @ None, before) if !whole => *none = before,
            _ => {}
        }
        // asked for on the same polls, so the last table stands in between
        // A read that failed must not leave the old table on screen as if it were current.
        if snap.conntrack.is_none() && !snap.conntrack_asked {
            snap.conntrack = self.snap.conntrack.take();
        }
        self.last = Some((snap.rx_bytes, snap.tx_bytes, at));
        if snap.history.is_none() {
            snap.history = self.snap.history.take();
        }
        self.had_containers |= snap.containers.is_some();
        self.had_hw |= snap.hw.is_some();
        self.snap = snap;
    }

    /// A poll that failed: the speed is unknown until there are two new readings.
    pub fn missed(&mut self) {
        self.last = None;
        self.rate = (None, None);
        for p in self.snap.hw.iter_mut().flat_map(|h| h.ports.iter_mut().flatten()) {
            (p.rx_mbps, p.tx_mbps) = (None, None);
        }
        for n in self.snap.hw.iter_mut().flat_map(|h| h.radios.iter_mut().flatten()).flat_map(|r| &mut r.networks) {
            for s in n.stations.iter_mut().flatten() {
                (s.rx_mbps, s.tx_mbps) = (None, None);
            }
        }
    }

    pub fn push_sample(&mut self) {
        self.hist.push_back(self.rate);
        while self.hist.len() > 1200 {
            self.hist.pop_front();
        }
    }

    /// Puts the agent's history, as (seconds ago, speeds), before what was measured here.
    pub fn backfill(&mut self, past: &[(u64, Rate)]) {
        let have = self.hist.len() as u64;
        let oldest = past.iter().map(|p| p.0).filter(|a| (have..1200).contains(a)).max();
        for age in (have..=oldest.unwrap_or(0)).take_while(|_| oldest.is_some()) {
            let rate = past.iter().find(|p| p.0 == age).map_or((None, None), |p| p.1);
            self.hist.push_front(rate);
        }
    }

    pub fn mem_used_frac(&self) -> f32 {
        if self.snap.mem_total == 0 {
            0.0
        } else {
            1.0 - self.snap.mem_free as f32 / self.snap.mem_total as f32
        }
    }
}

/// Seconds between two readings beyond which no speed is made from them.
const LONGEST_GAP: f32 = 20.0;

/// Speed between two readings of one counter. Unknown when a reading is missing or the counter
/// went down (it wrapped or started again).
fn mbps(before: Option<u64>, now: Option<u64>, seconds: f32) -> Option<f32> {
    let bytes = now?.checked_sub(before?)?;
    // after a long silence (a tab that was hidden) an average would pass for the speed now
    (seconds > 0.2 && seconds <= LONGEST_GAP).then(|| bytes as f32 * 8.0 / seconds / 1.0e6)
}

fn port_speeds(before: &Hardware, now: &mut Hardware) {
    let seconds = now.at.saturating_duration_since(before.at).as_secs_f32();
    let (Ok(old), Ok(new)) = (&before.ports, &mut now.ports) else { return };
    for p in new {
        if let Some(o) = old.iter().find(|o| o.name == p.name) {
            p.rx_mbps = mbps(o.rx_bytes, p.rx_bytes, seconds);
            p.tx_mbps = mbps(o.tx_bytes, p.tx_bytes, seconds);
        }
    }
}

/// The same for the Wi-Fi clients, each on its network.
fn station_speeds(before: &Hardware, now: &mut Hardware) {
    let seconds = now.at.saturating_duration_since(before.at).as_secs_f32();
    let (Ok(old), Ok(new)) = (&before.radios, &mut now.radios) else { return };
    for net in new.iter_mut().flat_map(|r| &mut r.networks) {
        let Some(then) = old.iter().flat_map(|r| &r.networks).find(|n| n.device == net.device).and_then(|n| n.stations.as_ref().ok()) else { continue };
        for s in net.stations.iter_mut().flatten() {
            if let Some(o) = then.iter().find(|o| o.mac == s.mac) {
                s.rx_mbps = mbps(o.rx_bytes, s.rx_bytes, seconds);
                s.tx_mbps = mbps(o.tx_bytes, s.tx_bytes, seconds);
            }
        }
    }
}

/// (upload, download) in Mbps from two byte-counter readings. A counter reset gives zero.
pub fn rate_mbps(tx0: u64, tx1: u64, dt: f32, rx0: u64, rx1: u64) -> (f32, f32) {
    let f = |a: u64, b: u64| if b >= a { (b - a) as f32 * 8.0 / dt / 1.0e6 } else { 0.0 };
    (f(tx0, tx1), f(rx0, rx1))
}

pub fn parse_board(v: &Value) -> (String, String, String) {
    let s = |p: &str| v.pointer(p).and_then(|x| x.as_str()).unwrap_or("").to_string();
    (s("/hostname"), s("/model"), s("/release/description"))
}

pub fn parse_info(v: &Value) -> (u64, f32, u64, u64) {
    let up = v.get("uptime").and_then(|x| x.as_u64()).unwrap_or(0);
    // ubus reports the load scaled by 65536
    let load = v.pointer("/load/0").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32 / 65536.0;
    let tot = v.pointer("/memory/total").and_then(|x| x.as_u64()).unwrap_or(0);
    let free = v
        .pointer("/memory/available")
        .and_then(|x| x.as_u64())
        .or_else(|| v.pointer("/memory/free").and_then(|x| x.as_u64()))
        .unwrap_or(0);
    (up, load, tot, free)
}

pub fn valid_mac(s: &str) -> bool {
    s.len() == 17 && s.split(':').count() == 6 && s.split(':').all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// `/tmp/dhcp.leases`: `expiry mac ip hostname clientid` per line. IPv6 leases have a number in
/// place of the MAC address; they belong to devices that are listed anyway and are left out.
pub fn parse_leases(text: &str) -> Vec<Lease> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 4 || !valid_mac(f[1]) {
                return None;
            }
            let name = if f[3] == "*" { f[2].to_string() } else { f[3].to_string() };
            Some(Lease { hostname: name, ip: f[2].to_string(), mac: f[1].to_uppercase() })
        })
        .collect()
}

/// (received, sent) bytes of one device.
pub fn parse_counters(v: &Value) -> (Option<u64>, Option<u64>) {
    (v["statistics"]["rx_bytes"].as_u64(), v["statistics"]["tx_bytes"].as_u64())
}

/// `eth10` after `eth9`.
fn port_order(name: &str) -> (String, u32) {
    let word = name.trim_end_matches(|c: char| c.is_ascii_digit());
    (word.into(), name[word.len()..].parse().unwrap_or(0))
}

/// The sockets among all network devices in ubus `network.device status`.
pub fn parse_ports(v: &Value, wan_port: Option<&str>) -> Vec<Port> {
    let Some(all) = v.as_object() else { return vec![] };
    // on routers with a built-in switch this one leads to the switch, not to a socket
    let inside: Vec<&str> = all.values().filter_map(|d| d["conduit"].as_str()).collect();
    // OpenWrt 22.03 does not name it, so there only the WAN is sure to be a socket of its own
    let unnamed = inside.is_empty() && all.values().any(|d| d["devtype"] == "dsa");
    let mut ports: Vec<Port> = all
        .iter()
        .filter(|(name, d)| {
            // virtual devices claim to be Ethernet too, but list no link modes; so do the
            // network cards of virtual machines, which are known by their names
            let modes = d["link-supported"].as_array().is_some_and(|m| !m.is_empty());
            let named = ["eth", "en", "lan", "wan"].iter().any(|n| name.starts_with(n));
            let socket = match d["devtype"].as_str() {
                Some("dsa") => true,
                Some("ethernet") if unnamed => wan_port == Some(name),
                Some("ethernet") => modes || named,
                Some(_) => false,
                // releases before 22.03 do not tell
                None => modes || (named && !name.contains('.')),
            };
            socket && d["type"].as_str().is_none_or(|t| t == "Network device") && !inside.contains(&name.as_str())
        })
        .map(|(name, d)| {
            let link = d["carrier"].as_bool();
            let speed = d["speed"].as_str().filter(|_| link == Some(true)).and_then(|s| {
                let mbps = s.trim_end_matches(['F', 'H']).parse().ok().filter(|n| *n > 0)?;
                Some((mbps, !s.ends_with('H')))
            });
            let (rx_bytes, tx_bytes) = parse_counters(d);
            Port { name: name.clone(), link, speed, rx_bytes, tx_bytes, rx_mbps: None, tx_mbps: None }
        })
        .collect();
    ports.sort_by_cached_key(|p| port_order(&p.name));
    ports
}

/// ubus `network.wireless status`. The answer also holds the Wi-Fi passwords: only the fields
/// named here are taken, and the answer itself must never be kept or logged.
pub fn parse_radios(v: &Value) -> Vec<Radio> {
    let text = |v: &Value| v.as_str().map(String::from).or_else(|| v.as_u64().map(|n| n.to_string()));
    let Some(all) = v.as_object() else { return vec![] };
    all.iter()
        .map(|(name, r)| {
            let config = &r["config"];
            let band = match (config["band"].as_str(), config["hwmode"].as_str()) {
                (Some("2g"), _) | (None, Some("11g" | "11b" | "11ng")) => Some("2.4 GHz"),
                (Some("5g"), _) | (None, Some("11a" | "11na")) => Some("5 GHz"),
                (Some("6g"), _) => Some("6 GHz"),
                (Some("60g"), _) | (None, Some("11ad")) => Some("60 GHz"),
                _ => None,
            };
            // HE80, VHT160, HT40+
            let width_mhz = config["htmode"].as_str().and_then(|m| match m {
                "NOHT" => Some(20),
                _ => m.trim_start_matches(|c: char| c.is_ascii_alphabetic()).trim_end_matches(['+', '-']).parse().ok(),
            });
            let networks = r["interfaces"].as_array().map(Vec::as_slice).unwrap_or_default().iter().map(|i| WifiNetwork {
                device: text(&i["ifname"]).unwrap_or_default(),
                ssid: text(&i["config"]["ssid"]).unwrap_or_default(),
                mode: text(&i["config"]["mode"]).unwrap_or_default(),
                noise: None,
                stations: Err(Missing::Failed),
            });
            Radio { name: name.clone(), up: r["up"].as_bool(), band, channel: text(&config["channel"]), width_mhz, networks: networks.collect() }
        })
        .collect()
}

/// Signal and noise in dBm; the router says 0 when it does not know. Some versions print the
/// negative number as an unsigned one.
pub fn dbm(v: &Value) -> Option<i32> {
    let n = v.as_i64()?;
    let n = if n > i32::MAX as i64 { n - (1 << 32) } else { n };
    (-200..0).contains(&n).then_some(n as i32)
}

/// ubus `iwinfo assoclist`.
pub fn parse_stations(v: &Value) -> Option<Vec<Station>> {
    let link = |v: &Value| v["rate"].as_f64().filter(|r| *r > 0.0).map(|r| r as f32 / 1000.0);
    let all = v["results"].as_array()?.iter().filter_map(|s| {
        let mac = s["mac"].as_str().filter(|m| valid_mac(m))?.to_uppercase();
        // a driver that does not count leaves a zero
        let bytes = |v: &Value| v["bytes"].as_u64().filter(|b| *b > 0);
        Some(Station { mac, signal: dbm(&s["signal"]), rx_link: link(&s["rx"]), tx_link: link(&s["tx"]), rx_bytes: bytes(&s["rx"]), tx_bytes: bytes(&s["tx"]), rx_mbps: None, tx_mbps: None })
    });
    Some(all.collect())
}

pub fn parse_wan_ip(v: &Value) -> Option<String> {
    v.pointer("/ipv4-address/0/address").and_then(|x| x.as_str()).map(|s| s.to_string())
}

/// Most /64s kept from the router.
const MAX_LAN6: usize = 16;

/// The /64 of each public (2000::/3) address, once. OpenWrt often shows a /60 on the LAN;
/// the link itself is the /64 around the address.
fn lan_prefixes<'a>(addresses: impl Iterator<Item = &'a str>) -> Vec<Ipv6Addr> {
    let mut out = Vec::new();
    for a in addresses.filter_map(|a| a.parse::<Ipv6Addr>().ok()) {
        let s = a.segments();
        let net = Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0);
        if s[0] & 0xe000 == 0x2000 && !out.contains(&net) && out.len() < MAX_LAN6 {
            out.push(net);
        }
    }
    out
}

/// Public prefixes from `ip -6 -o addr show dev br-lan`.
pub fn parse_ip6_prefixes(text: &str) -> Vec<Ipv6Addr> {
    lan_prefixes(text.lines().filter_map(|l| l.split(" inet6 ").nth(1)?.split(['/', ' ']).next()))
}

/// Public prefixes from ubus `network.interface.lan status`.
pub fn parse_lan_status(v: &Value) -> Vec<Ipv6Addr> {
    let list = |key: &str| v.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let own = list("ipv6-address").iter().filter_map(|a| a["address"].as_str());
    let assigned = list("ipv6-prefix-assignment").iter().filter_map(|a| a["local-address"]["address"].as_str().or_else(|| a["address"].as_str()));
    lan_prefixes(own.chain(assigned))
}

/// Kernel thermal files hold milli-degrees.
pub fn parse_temp(text: &str) -> Option<f32> {
    text.trim().parse::<f32>().ok().map(|m| if m > 1000.0 { m / 1000.0 } else { m })
}

/// Containers that must not be stopped from here (`locked`: the way in to this console) or only
/// after a second yes (`guarded`: services of the household). Empty for all others.
pub fn protection(name: &str) -> &'static str {
    match name {
        "caddy-tls" => "locked",
        "home-assistant" | "go2rtc" => "guarded",
        _ => "",
    }
}

/// Output of `docker ps -a --format '{{.Names}}|{{.Image}}|{{.State}}|{{.Ports}}|{{.Status}}'`.
pub fn parse_docker_ps(text: &str) -> Vec<ContainerInfo> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('|').collect();
            if f.len() < 5 || f[0].is_empty() {
                return None;
            }
            // first published port, e.g. "0.0.0.0:8123->8123/tcp" gives 8123
            let port = f[3].split(',').next().unwrap_or("").split("->").next().unwrap_or("").rsplit(':').next().unwrap_or("").trim().to_string();
            Some(ContainerInfo { name: f[0].into(), image: f[1].into(), running: f[2] == "running", port, status: f[4].into() })
        })
        .collect()
}

/// Average in milliseconds from the last line of `ping`: `round-trip min/avg/max = 16.4/17.0/17.5 ms`.
/// Other systems write `min/avg/max/mdev = …`.
pub fn parse_ping(text: &str) -> Option<f32> {
    text.lines().find_map(|l| l.split_once("min/avg/max")?.1.split_once('=')?.1.split('/').nth(1)?.trim().parse().ok())
}

/// (total, free) bytes of the writable root from ubus `system info`, which counts in KiB.
/// Releases before 22.03 do not tell.
pub fn parse_root_disk(v: &Value) -> Option<(u64, u64)> {
    let kib = |key: &str| v["root"][key].as_u64()?.checked_mul(1024);
    kib("total").zip(kib("free")).filter(|(total, free)| *total > 0 && free <= total)
}

pub fn mac_key(mac: &str) -> String {
    mac.chars().filter(|c| c.is_ascii_hexdigit()).collect::<String>().to_uppercase()
}

pub fn pause_section(mac: &str) -> String {
    format!("{PAUSE_PREFIX}{}", mac_key(mac))
}

/// Whether flow offloading is on, from the sections of ubus `uci get` of the firewall.
pub fn offload_from_sections(v: &Value) -> Option<bool> {
    let map = v.get("values")?.as_object()?;
    Some(map.values().any(|s| s["flow_offloading"] == "1"))
}

/// The same from `uci show firewall`.
pub fn parse_uci_offload(text: &str) -> bool {
    text.lines().filter_map(|l| l.split_once('=')).any(|(k, v)| k.ends_with(".flow_offloading") && v.trim().trim_matches('\'') == "1")
}

/// Section names such as `rustylab_pause_024CAB00000A` back to `02:4C:AB:00:00:0A`.
pub fn paused_from_sections(v: &Value) -> Vec<String> {
    let Some(map) = v.get("values").and_then(|x| x.as_object()) else { return vec![] };
    map.keys()
        .filter_map(|k| k.strip_prefix(PAUSE_PREFIX))
        .filter(|h| h.len() == 12 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|h| (0..6).map(|i| &h[i * 2..i * 2 + 2]).collect::<Vec<_>>().join(":"))
        .collect()
}

native! {
pub struct Client {
    base: String,
    sid: String,
    agent: crate::http::Agent,
    /// Empty: the device the router itself uses for its WAN.
    wan_dev: String,
    /// The device of the reading before. Another one counts from another number.
    last_wan: Mutex<Option<String>>,
    user: String,
    pass: String,
}

/// ubus status 5. Before autumn 2026 `file.read` also answers it for an empty file.
const NO_DATA: &str = "no data";

impl Client {
    pub fn new(url: &str, user: &str, pass: &str, wan_dev: &str) -> Self {
        let url = url.trim().trim_end_matches('/');
        let url = if url.starts_with("http") { url.to_string() } else { format!("http://{url}") };
        let base = if url.ends_with("/ubus") { url } else { format!("{url}/ubus") };
        let agent = crate::http::AgentBuilder::new().timeout(Duration::from_secs(8)).build();
        Client { base, sid: NULL_SESSION.into(), agent, wan_dev: wan_dev.trim().into(), last_wan: Mutex::new(None), user: user.into(), pass: pass.into() }
    }

    fn call(&self, obj: &str, method: &str, args: Value) -> Result<Value, String> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": "call", "params": [self.sid, obj, method, args]});
        let resp: Value = self
            .agent
            .post(&self.base)
            .send_json(body)
            .map_err(|e| format!("cannot reach router: {e}"))?
            .into_json()
            .map_err(|e| e.to_string())?;
        if let Some(e) = resp.get("error") {
            return Err(format!("router refused: {}", e.get("message").and_then(|m| m.as_str()).unwrap_or("error")));
        }
        let r = resp.get("result").and_then(|r| r.as_array()).ok_or("bad reply")?;
        match r.first().and_then(|c| c.as_i64()) {
            Some(0) => Ok(r.get(1).cloned().unwrap_or(Value::Null)),
            Some(6) => Err("access denied (wrong password or missing permission)".into()),
            Some(4) => Err("not available on this router".into()),
            Some(5) => Err(NO_DATA.into()),
            Some(c) => Err(format!("ubus error code {c}")),
            None => Err("bad reply".into()),
        }
    }

    /// Wait longer for an answer: programs that take a while.
    pub fn patient(mut self) -> Self {
        self.agent = crate::http::AgentBuilder::new().timeout(Duration::from_secs(60)).build();
        self
    }

    pub fn login(&mut self) -> Result<(), String> {
        self.sid = NULL_SESSION.into();
        let v = self.call("session", "login", json!({"username": self.user, "password": self.pass}))?;
        self.sid = v.get("ubus_rpc_session").and_then(|s| s.as_str()).ok_or("login failed")?.to_string();
        Ok(())
    }

    /// Run a program on the router. Fails when it exits with a non-zero code.
    pub fn exec(&self, command: &str, params: &[&str]) -> Result<String, String> {
        let v = self.call("file", "exec", json!({"command": command, "params": params}))?;
        let code = v.get("code").and_then(|c| c.as_i64()).unwrap_or(0);
        let out = v.get("stdout").and_then(|s| s.as_str()).unwrap_or("").to_string();
        if code != 0 {
            let err = v.get("stderr").and_then(|s| s.as_str()).unwrap_or("").trim().to_string();
            return Err(if err.is_empty() { format!("{command} exited with code {code}") } else { err });
        }
        Ok(out)
    }

    pub fn docker_ps(&self) -> Result<Vec<ContainerInfo>, String> {
        let out = self.exec("/usr/bin/docker", &["ps", "-a", "--format", "{{.Names}}|{{.Image}}|{{.State}}|{{.Ports}}|{{.Status}}"])?;
        Ok(parse_docker_ps(&out))
    }

    pub fn snapshot(&self, with_docker: bool) -> Result<Snapshot, String> {
        let (hostname, model, release) = parse_board(&self.call("system", "board", json!({}))?);
        let info = self.call("system", "info", json!({}))?;
        let (uptime_s, load1, mem_total, mem_free) = parse_info(&info);
        let metrics = Metrics { disk: parse_root_disk(&info), ..Metrics::default() };
        let read = |path: &str| match self.call("file", "read", json!({"path": path})) {
            Ok(v) => v["data"].as_str().map(String::from),
            Err(e) if e == NO_DATA => Some(String::new()),
            Err(_) => None,
        };
        let leases = read("/tmp/dhcp.leases").map(|t| parse_leases(&t));
        let temp_c = read("/sys/class/thermal/thermal_zone0/temp").and_then(|t| parse_temp(&t));
        let wan = self.call("network.interface.wan", "status", json!({})).unwrap_or(Value::Null);
        let wan_ip = parse_wan_ip(&wan);
        let lan6 = self.call("network.interface.lan", "status", json!({})).map(|v| parse_lan_status(&v)).unwrap_or_default();
        let firewall = self.call("uci", "get", json!({"config": "firewall"})).ok().filter(|v| v["values"].is_object());
        let paused = firewall.as_ref().map(paused_from_sections);
        let offload = firewall.as_ref().and_then(offload_from_sections);
        let containers = if with_docker { self.docker_ps().ok() } else { None };
        // `file.read` silently cuts /proc files at 4096 bytes; command output may be 256 KiB.
        // Asked for as rarely as the containers, the reply can be large.
        let conntrack = if with_docker { self.exec("/bin/cat", &["/proc/net/nf_conntrack"]).ok() } else { None };
        // last, so that the slow questions above do not come between the counters and their time
        let (rx_bytes, tx_bytes) = self.wan_counters(&wan);
        Ok(Snapshot { taken_ms: None, hostname, model, release, uptime_s, load1, mem_total, mem_free, leases, rx_bytes, tx_bytes, wan_ip, hw: None, temp_c, paused, containers, conntrack, conntrack_asked: with_docker, lan6, offload, metrics, history: None })
    }

    /// (received, sent) bytes of the WAN device. When the device changes, for example after a
    /// new dial-in, one reading is left out: the new counters do not continue the old ones.
    fn wan_counters(&self, wan: &Value) -> (Option<u64>, Option<u64>) {
        let device = if self.wan_dev.is_empty() { wan["l3_device"].as_str().unwrap_or_default() } else { &self.wan_dev };
        let device = Some(device).filter(|d| !d.is_empty()).map(String::from);
        let before = std::mem::replace(&mut *self.last_wan.lock().unwrap_or_else(|e| e.into_inner()), device.clone());
        match device {
            Some(d) if before.is_none() || before.as_ref() == Some(&d) => self.call("network.device", "status", json!({"name": d})).map(|v| parse_counters(&v)).unwrap_or_default(),
            _ => (None, None),
        }
    }

    pub fn hardware(&self) -> Hardware {
        read_hardware(|object, method, args| self.call(object, method, args).map_err(Missing::from_error))
    }

    fn reload_firewall(&self) -> Result<(), String> {
        self.call("uci", "commit", json!({"config": "firewall"}))?;
        self.exec("/etc/init.d/firewall", &["reload"]).map(|_| ())
    }

    /// Block or unblock one device's internet access with a named firewall rule.
    pub fn set_paused(&self, mac: &str, pause: bool) -> Result<String, String> {
        if !valid_mac(mac) {
            return Err("this is not a valid MAC address".into());
        }
        let section = pause_section(mac);
        if pause {
            let vals = json!({"name": section, "src": "lan", "dest": "wan", "src_mac": mac.to_uppercase(), "target": "REJECT"});
            self.call("uci", "add", json!({"config": "firewall", "type": "rule", "name": section, "values": vals}))?;
        } else {
            self.call("uci", "delete", json!({"config": "firewall", "section": section}))?;
        }
        self.reload_firewall()?;
        Ok(if pause { "internet blocked".into() } else { "internet restored".into() })
    }

    /// Internet speed measured on the router itself: by the RustyLab agent when it is installed
    /// there, else with the programs every OpenWrt has. Both need the permission file
    /// `deploy/openwrt/rustylab-acl.json` on the router; its patterns match these exact commands.
    pub fn speed_test(&self, on: &mut dyn FnMut(speedtest::Event)) -> Result<speedtest::Report, String> {
        let by_agent = |part: Part| -> Result<f32, String> {
            let out = self.exec("/usr/bin/rustylab-os", &["--speed-test", part.id()])?;
            let v: Value = serde_json::from_str(&out).map_err(|_| "the agent on the router is too old")?;
            v["value"].as_f64().map(|v| v as f32).ok_or_else(|| "bad reply".into())
        };
        let mut agent = false;
        speedtest::run_parts(
            |part, _| match part {
                Part::Latency => by_agent(part).inspect(|_| agent = true).or_else(|_| {
                    let out = self.exec("/bin/ping", &["-c", "5", "speed.cloudflare.com"])?;
                    parse_ping(&out).ok_or_else(|| "no answer to ping".into())
                }),
                _ if agent => by_agent(part),
                Part::Download => self.fetch_down(),
                Part::Upload => {
                    let r = self.fetch_up();
                    let _ = self.exec("/bin/rm", &["-f", SPEED_FILE]);
                    r
                }
            },
            on,
        )
        .map_err(|e| if e.starts_with("access denied") { "the router does not allow it yet, see scripts/allow-speed-test.sh".into() } else { e })
    }

    /// Runs `uclient-fetch` several times at once and gives the seconds until all are done.
    fn fetch(&self, streams: usize, args: &[&str]) -> Result<f64, String> {
        let params = [&["-q", "-T", "10", "-O", "/dev/null"], args].concat();
        let began = Instant::now();
        std::thread::scope(|s| {
            let all: Vec<_> = (0..streams).map(|_| s.spawn(|| self.exec("/bin/uclient-fetch", &params))).collect();
            all.into_iter().try_for_each(|h| h.join().map_err(|_| "the test broke off".to_string())?.map(|_| ()))
        })?;
        Ok(began.elapsed().as_secs_f64())
    }

    /// A small try first, then as much as fits in a few seconds.
    fn fetch_down(&self) -> Result<f32, String> {
        let get = |streams, bytes: u64| self.fetch(streams, &[&format!("{}/__down?bytes={bytes}", speedtest::DEFAULT_URL)]);
        // starting the program and connecting is not part of the speed
        let idle = get(1, 0)?;
        let first = 1_000_000;
        let took = (get(1, first)? - idle).max(0.01);
        let bytes = step(&DOWN_STEPS, (first as f64 / took) as u64);
        let took = (get(FETCH_STREAMS, bytes)? - idle).max(0.01);
        Ok(speedtest::mbps(bytes * FETCH_STREAMS as u64, took))
    }

    fn fetch_up(&self) -> Result<f32, String> {
        let send = |streams, blocks: u64| {
            self.exec("/bin/dd", &["if=/dev/zero", &format!("of={SPEED_FILE}"), "bs=65536", &format!("count={blocks}")])?;
            self.fetch(streams, &[&format!("--post-file={SPEED_FILE}"), &format!("{}/__up", speedtest::DEFAULT_URL)])
        };
        // the file and every copy being sent sit in the router's memory
        let free = self.call("system", "info", json!({})).map(|v| parse_info(&v).3).unwrap_or(0);
        let most = free / 16 / 65536;
        let idle = send(1, 0)?;
        let first = 8;
        let took = (send(1, first)? - idle).max(0.01);
        let blocks = step(&UP_STEPS, ((first as f64 / took) as u64).min(most));
        let took = (send(FETCH_STREAMS, blocks)? - idle).max(0.01);
        Ok(speedtest::mbps(blocks * 65536 * FETCH_STREAMS as u64, took))
    }

    pub fn run(&self, cmd: &Cmd) -> Result<String, String> {
        match cmd {
            Cmd::Reboot => self.call("system", "reboot", json!({})).map(|_| "rebooting".into()),
            Cmd::ReconnectWan => {
                self.call("network.interface.wan", "down", json!({}))?;
                std::thread::sleep(Duration::from_millis(800));
                self.call("network.interface.wan", "up", json!({})).map(|_| "uplink redialled".into())
            }
            Cmd::Exec { command, params, .. } => {
                let p: Vec<&str> = params.iter().map(|s| s.as_str()).collect();
                self.exec(command, &p).map(|_| "done".into())
            }
            Cmd::Pause { mac, pause } => self.set_paused(mac, *pause),
            Cmd::Docker { name, action } => self.exec("/usr/bin/docker", &[action.as_str(), name.as_str()]).map(|_| "done".into()),
            Cmd::SpeedTest => self.speed_test(&mut |_| {}).map(|_| "done".into()),
        }
    }
}

/// Ports and Wi-Fi. Several questions, so ask rarely. `ask` is one ubus call: the window app
/// makes it over the network, the agent on the router itself. Clients and signal come from the
/// package `rpcd-mod-iwinfo`, which not every router has.
pub fn read_hardware(ask: impl Fn(&str, &str, Value) -> Result<Value, Missing>) -> Hardware {
    let wan = ask("network.interface.wan", "status", json!({})).unwrap_or(Value::Null);
    let wan_port = wan["device"].as_str().and_then(|d| d.split('.').next()).map(String::from);
    let ports = ask("network.device", "status", json!({})).map(|v| parse_ports(&v, wan_port.as_deref()));
    let at = Instant::now();
    let mut radios = ask("network.wireless", "status", json!({})).map(|v| parse_radios(&v));
    // asking again for the next network would give the same answer
    let mut refused = None;
    for radio in radios.iter_mut().flatten() {
        for net in radio.networks.iter_mut().filter(|n| !n.device.is_empty()) {
            if let Some(why) = refused {
                net.stations = Err(why);
                continue;
            }
            let iwinfo = |method: &str| ask("iwinfo", method, json!({"device": net.device}));
            net.stations = iwinfo("assoclist").and_then(|v| parse_stations(&v).ok_or(Missing::Failed));
            match net.stations {
                Err(why @ (Missing::NotInstalled | Missing::Denied)) => refused = Some(why),
                _ => if let Ok(info) = iwinfo("info") {
                    net.noise = dbm(&info["noise"]);
                    if let Some(channel) = info["channel"].as_u64().filter(|c| *c > 0) {
                        radio.channel = Some(channel.to_string());
                    }
                },
            }
        }
    }
    Hardware { ports, radios, wan_port, at }
}

} // native

pub fn cmd_label(cmd: &Cmd) -> String {
    match cmd {
        Cmd::Reboot => "Restart gateway".into(),
        Cmd::ReconnectWan => "Reconnect WAN".into(),
        Cmd::Exec { label, .. } => label.clone(),
        Cmd::Pause { mac, pause } => format!("{} {}", if *pause { "Pause" } else { "Resume" }, mac),
        Cmd::Docker { name, action } => format!("Container {name}: {action}"),
        Cmd::SpeedTest => "Speed test".into(),
    }
}

/// In a browser the same thing asks the agent.
#[cfg(target_arch = "wasm32")]
pub use crate::webapp::worker::Worker;

native! {
/// How often ports and Wi-Fi are asked about.
pub const HARDWARE_EVERY: Duration = Duration::from_secs(10);

/// Background poller. Dropping the handle (or calling `stop`) ends the thread.
pub struct Worker {
    pub rx: mpsc::Receiver<Msg>,
    cmd: mpsc::Sender<Cmd>,
    stop: Arc<AtomicBool>,
}

impl Worker {
    pub fn start(url: String, user: String, pass: String, wan_dev: String, repaint: impl Fn() + Send + Sync + 'static) -> Worker {
        let (tx, rx) = mpsc::channel();
        let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let repaint = Arc::new(repaint);
        std::thread::spawn(move || {
            let mut c = Client::new(&url, &user, &pass, &wan_dev);
            let mut logged = false;
            let mut n = 0u32;
            let mut force_docker = true;
            let mut hw_at: Option<Instant> = None;
            while !flag.load(Ordering::Relaxed) {
                let with_docker = force_docker || n % 5 == 0;
                force_docker = false;
                n += 1;
                let res = if logged { Ok(()) } else { c.login() }.and_then(|_| {
                    logged = true;
                    // The first reading has everything, so the page never opens empty. Before the
                    // rest: the time of the counters is when this poll ends.
                    let due = hw_at.is_none_or(|t| t.elapsed() >= HARDWARE_EVERY);
                    let hw = due.then(|| c.hardware());
                    let mut snap = c.snapshot(with_docker)?;
                    if due {
                        hw_at = Some(Instant::now());
                        snap.hw = hw;
                    }
                    Ok(snap)
                });
                if res.is_err() {
                    logged = false;
                }
                if tx.send(Msg::Snapshot(res)).is_err() {
                    break;
                }
                repaint();
                // wait about a second, but react to commands straight away
                let until = Instant::now() + Duration::from_secs(1);
                while Instant::now() < until && !flag.load(Ordering::Relaxed) {
                    if let Ok(cmd) = cmd_rx.recv_timeout(Duration::from_millis(100)) {
                        if cmd == Cmd::SpeedTest {
                            // takes a while: own login, so polling goes on
                            let mut c = Client::new(&url, &user, &pass, &wan_dev).patient();
                            let (tx, repaint) = (tx.clone(), repaint.clone());
                            std::thread::spawn(move || {
                                let mut on = |e| { let _ = tx.send(Msg::Speed(e)); repaint(); };
                                let r = c.login().and_then(|_| c.speed_test(&mut on));
                                on(speedtest::Event::Done(r));
                            });
                            continue;
                        }
                        let r = c.run(&cmd);
                        let _ = tx.send(Msg::Done(cmd_label(&cmd), r));
                        repaint();
                        force_docker = true;
                        break;
                    }
                }
            }
        });
        Worker { rx, cmd: cmd_tx, stop }
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.cmd.send(cmd);
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

// ------------------------------------------------------------ stand-in router

pub const MOCK_USER: &str = "root";
pub const MOCK_PASS: &str = "rustylab";

/// Three connections of the pretend router's devices, in the kernel's format.
const MOCK_CONNTRACK: &str = "ipv4     2 tcp      6 7440 ESTABLISHED src=192.168.1.10 dst=198.51.100.20 sport=51514 dport=443 packets=120 bytes=18400 src=198.51.100.20 dst=203.0.113.77 sport=443 dport=51514 packets=310 bytes=412000 [ASSURED] mark=0 use=2\n\
ipv4     2 udp      17 25 src=192.168.1.21 dst=192.0.2.53 sport=40000 dport=53 packets=1 bytes=71 src=192.0.2.53 dst=203.0.113.77 sport=53 dport=40000 packets=1 bytes=87 mark=0 use=2\n\
ipv4     2 tcp      6 431999 ESTABLISHED src=192.168.1.12 dst=203.0.113.200 sport=44210 dport=80 packets=40 bytes=3900 src=203.0.113.200 dst=203.0.113.77 sport=80 dport=44210 packets=55 bytes=61000 [ASSURED] mark=0 use=2\n";

/// Stands where a router keeps the Wi-Fi password. It must never leave `parse_radios`.
pub const MOCK_WIFI_KEY: &str = "not-a-real-password";

/// Everything the pretend router remembers, so tests can see what was asked of it.
#[derive(Default)]
pub struct MockState {
    pub rules: Vec<String>,
    pub offload: bool,
    pub containers: Vec<(String, bool)>,
    pub log: Vec<String>,
    /// The agent is installed on the router.
    pub agent: bool,
    /// The speed test permission file is missing.
    pub deny_speed: bool,
    /// Size of the upload file, while it exists.
    pub speed_file: Option<u64>,
    /// Added to every transfer of the speed test, for a router that is slow to start programs.
    pub speed_delay: Duration,
    /// The WAN device; empty stands for `eth0`.
    pub wan_dev: String,
    /// Questions that fail, as `object method` or, for files, the path.
    pub broken: Vec<&'static str>,
    /// The package `rpcd-mod-iwinfo` is not installed.
    pub no_iwinfo: bool,
    /// Ports and Wi-Fi are not in the permission file.
    pub deny_hardware: bool,
}

/// How long a pretend transfer takes: 100 Mbps down and 40 Mbps up for each connection.
fn mock_delay(req: &Value, st: &Mutex<MockState>) -> Duration {
    let args = &req["params"][3];
    if args["command"] != "/bin/uclient-fetch" { return Duration::ZERO; }
    let url = args["params"].as_array().and_then(|a| a.last()).and_then(|u| u.as_str()).unwrap_or("");
    let secs = match url.split_once("bytes=") {
        Some((_, n)) => n.parse::<f64>().unwrap_or(0.0) / 12.5e6,
        None => st.lock().unwrap().speed_file.unwrap_or(0) as f64 / 5.0e6,
    };
    Duration::from_secs_f64(secs.min(10.0)) + st.lock().unwrap().speed_delay
}

/// All network devices of the pretend router: five sockets, one of them empty, and the rest
/// that is no socket.
fn mock_devices(secs: f64, rx: u64, tx: u64) -> Value {
    let port = |carrier: bool, speed: Option<&str>, rx: u64, tx: u64| {
        let mut d = json!({"external": false, "present": true, "type": "Network device", "up": true, "carrier": carrier, "link-supported": ["1000baseT-F", "2500baseT-F"], "devtype": "ethernet", "statistics": {"rx_bytes": rx, "tx_bytes": tx}});
        if let Some(s) = speed { d["speed"] = s.into(); }
        d
    };
    let grow = |base: u64, per_s: f64| base + (secs * per_s) as u64;
    json!({
        "lo": {"present": true, "type": "Network device", "up": true, "carrier": true, "devtype": "loopback", "statistics": {"rx_bytes": 5000, "tx_bytes": 5000}},
        "eth0": port(true, Some("2500F"), rx, tx),
        "eth1": port(true, Some("1000F"), grow(210_000_000, 400_000.0), grow(3_900_000_000, 3_100_000.0)),
        "eth2": port(true, Some("1000F"), grow(82_000_000_000, 90_000.0), grow(41_000_000_000, 250_000.0)),
        "eth3": port(true, Some("100H"), grow(700_000, 900.0), grow(1_900_000, 2_500.0)),
        "eth4": port(false, None, 0, 0),
        "br-lan": {"present": true, "type": "bridge", "up": true, "carrier": true, "devtype": "bridge", "statistics": {"rx_bytes": 9, "tx_bytes": 9}},
        "phy1-ap0": {"present": true, "type": "Network device", "up": true, "carrier": true, "devtype": "wlan", "statistics": {"rx_bytes": 9, "tx_bytes": 9}},
        "veth1a2b3c": {"present": true, "type": "Network device", "up": true, "carrier": true, "speed": "10000F", "link-supported": [], "devtype": "ethernet"},
    })
}

/// Two radios with three networks, and passwords in every place where OpenWrt has them.
fn mock_wireless() -> Value {
    let network = |ifname: &str, ssid: &str| json!({
        "section": format!("default_{ifname}"), "ifname": ifname,
        "config": {"mode": "ap", "ssid": ssid, "encryption": "sae-mixed", "key": MOCK_WIFI_KEY, "sae_password": [MOCK_WIFI_KEY]},
        "vlans": [{"config": {"name": "v1", "key": MOCK_WIFI_KEY}}], "stations": [{"config": {"key": MOCK_WIFI_KEY}}],
    });
    json!({
        "radio0": {"up": true, "pending": false, "disabled": false, "config": {"channel": "auto", "band": "2g", "htmode": "HE20", "country": "SK"}, "interfaces": [network("phy0-ap0", "Example-Home")]},
        "radio1": {"up": true, "pending": false, "disabled": false, "config": {"channel": "36", "band": "5g", "htmode": "HE80", "country": "SK"}, "interfaces": [network("phy1-ap0", "Example-Home"), network("phy1-ap1", "Example-Guest")]},
    })
}

fn mock_reply(req: &Value, started: Instant, st: &Mutex<MockState>) -> Value {
    let p = req.get("params").and_then(|p| p.as_array()).cloned().unwrap_or_default();
    let sid = p.first().and_then(|x| x.as_str()).unwrap_or("");
    let (obj, method) = (p.get(1).and_then(|x| x.as_str()).unwrap_or(""), p.get(2).and_then(|x| x.as_str()).unwrap_or(""));
    let args = p.get(3).cloned().unwrap_or(Value::Null);
    let secs = started.elapsed().as_secs_f64();
    let mut s = st.lock().unwrap();
    // the web server of the router refuses these before anything is called
    let refused = match obj {
        "iwinfo" if s.no_iwinfo => Some((-32000, "Object not found")),
        "iwinfo" | "network.wireless" if s.deny_hardware => Some((-32002, "Access denied")),
        "network.device" if s.deny_hardware && args["name"].is_null() => Some((-32002, "Access denied")),
        _ => None,
    };
    if let Some((code, message)) = refused {
        return json!({"jsonrpc": "2.0", "id": req["id"], "error": {"code": code, "message": message}});
    }
    if matches!(obj, "iwinfo" | "network.wireless") {
        s.log.push(format!("{obj} {method}"));
    }
    let result = match (obj, method) {
        ("session", "login") => {
            if args["username"] == MOCK_USER && args["password"] == MOCK_PASS {
                json!([0, {"ubus_rpc_session": "a1b2c3d4e5f60718293a4b5c6d7e8f90", "timeout": 300}])
            } else {
                json!([6])
            }
        }
        _ if sid == NULL_SESSION => json!([6]),
        _ if s.broken.iter().any(|b| *b == format!("{obj} {method}") || args["path"] == **b) => json!([9]),
        ("system", "board") => json!([0, {"hostname": "mock-gateway", "model": "Mock x86 Gateway", "release": {"distribution": "OpenWrt", "version": "23.05.5", "description": "OpenWrt 23.05.5 (mock)"}}]),
        ("system", "info") => json!([0, {"uptime": 3_650_000 + secs as u64, "load": [(0.42 * 65536.0) as u64, 20000, 15000], "memory": {"total": 16_200_000_000u64, "free": 9_000_000_000u64, "available": 11_000_000_000u64}, "root": {"total": 249_000, "free": 182_000, "used": 67_000, "avail": 182_000}}]),
        ("system", "reboot") => {
            s.log.push("reboot".into());
            json!([0, {}])
        }
        ("file", "read") => match args["path"].as_str().unwrap_or("") {
            "/tmp/dhcp.leases" => json!([0, {"data": "1767000000 02:4c:ab:00:00:0a 192.168.1.10 studio-mac 01:02\n1767000000 02:4c:ab:00:00:15 192.168.1.21 phone-pro *\n1767000000 02:4c:ab:00:00:0c 192.168.1.12 nas-backup *\n"}]),
            "/sys/class/thermal/thermal_zone0/temp" => json!([0, {"data": "46000\n"}]),
            _ => json!([4]),
        },
        ("file", "exec") => {
            let cmd = args["command"].as_str().unwrap_or("").to_string();
            let params: Vec<String> = args["params"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
            s.log.push(format!("exec {} {}", cmd, params.join(" ")));
            let speed = params.iter().any(|p| p.contains("speed"));
            if speed && s.deny_speed {
                json!([6])
            } else if cmd == "/usr/bin/rustylab-os" {
                match params.get(1).map(|x| x.as_str()) {
                    _ if !s.agent => json!([4]),
                    Some("latency") => json!([0, {"code": 0, "stdout": "{\"value\":9.5}"}]),
                    Some("download") => json!([0, {"code": 0, "stdout": "{\"value\":512.0}"}]),
                    _ => json!([0, {"code": 1, "stderr": "the test server answered 500"}]),
                }
            } else if cmd == "/bin/ping" {
                json!([0, {"code": 0, "stdout": "5 packets transmitted\nround-trip min/avg/max = 11.000/12.500/14.000 ms\n"}])
            } else if cmd == "/bin/dd" {
                s.speed_file = params.last().and_then(|p| p.strip_prefix("count=")).and_then(|n| n.parse::<u64>().ok()).map(|n| n * 65536);
                json!([0, {"code": 0}])
            } else if cmd == "/bin/rm" {
                s.speed_file = None;
                json!([0, {"code": 0}])
            } else if cmd == "/bin/cat" && params == ["/proc/net/nf_conntrack"] {
                json!([0, {"code": 0, "stdout": MOCK_CONNTRACK}])
            } else if cmd.ends_with("docker") {
                match params.first().map(|x| x.as_str()) {
                    Some("ps") => {
                        let text: String = s.containers.iter().map(|(n, up)| format!("{n}|example/{n}|{}|0.0.0.0:8080->8080/tcp|{}\n", if *up { "running" } else { "exited" }, if *up { "Up 3 hours" } else { "Exited (0) 1 hour ago" })).collect();
                        json!([0, {"code": 0, "stdout": text}])
                    }
                    Some(a @ ("start" | "stop" | "restart")) => {
                        let name = params.get(1).cloned().unwrap_or_default();
                        match s.containers.iter_mut().find(|(n, _)| *n == name) {
                            Some(c) => {
                                c.1 = a != "stop";
                                json!([0, {"code": 0, "stdout": name}])
                            }
                            None => json!([0, {"code": 1, "stderr": "No such container"}]),
                        }
                    }
                    _ => json!([0, {"code": 1, "stderr": "unsupported"}]),
                }
            } else {
                json!([0, {"code": 0, "stdout": ""}])
            }
        }
        ("network.device", "status") => {
            // roughly 40 Mbps down and 8 Mbps up with a gentle wobble
            let wob = 1.0 + 0.3 * (secs * 0.7).sin();
            let rx = 5_000_000_000u64 + (secs * 5_000_000.0 * wob) as u64;
            let tx = 900_000_000u64 + (secs * 1_000_000.0 * wob) as u64;
            let wan = if s.wan_dev.is_empty() { "eth0" } else { &s.wan_dev };
            match args["name"].as_str() {
                Some(n) if n == wan => json!([0, {"up": true, "statistics": {"rx_bytes": rx, "tx_bytes": tx}}]),
                None => json!([0, mock_devices(secs, rx, tx)]),
                _ => json!([2]),
            }
        }
        ("network.wireless", "status") => json!([0, mock_wireless()]),
        ("iwinfo", "info") => match args["device"].as_str() {
            Some("phy0-ap0") => json!([0, {"phy": "phy0", "ssid": "Example-Home", "mode": "Master", "channel": 6, "signal": -52, "noise": -89}]),
            Some("phy1-ap0") => json!([0, {"phy": "phy1", "ssid": "Example-Home", "mode": "Master", "channel": 36, "signal": -48, "noise": -95}]),
            Some("phy1-ap1") => json!([0, {"phy": "phy1", "ssid": "Example-Guest", "mode": "Master", "channel": 36, "signal": 0, "noise": -95}]),
            _ => json!([4]),
        },
        ("iwinfo", "assoclist") => {
            // the link rates, and bytes that grow: `down` and `up` are what the device moves a second
            let station = |mac: &str, signal: i32, rx: u32, tx: u32, down: f64, up: f64| {
                let bytes = |a_second: f64| 1_000_000 + (secs * a_second) as u64;
                json!({"mac": mac, "signal": signal, "noise": -95, "rx": {"rate": rx, "bytes": bytes(up)}, "tx": {"rate": tx, "bytes": bytes(down)}})
            };
            match args["device"].as_str() {
                Some("phy0-ap0") => json!([0, {"results": [station("02:4C:AB:00:00:21", -78, 26_000, 52_000, 12_000.0, 2_000.0)]}]),
                Some("phy1-ap0") => json!([0, {"results": [station("02:4C:AB:00:00:0A", -48, 1_080_600, 1_200_900, 3_000_000.0, 500_000.0), station("02:4C:AB:00:00:15", -66, 432_300, 648_500, 250_000.0, 40_000.0)]}]),
                Some("phy1-ap1") => json!([0, {"results": []}]),
                _ => json!([4]),
            }
        }
        ("network.interface.lan", "status") => json!([0, {"up": true, "ipv6-prefix-assignment": [{"address": "2001:db8:77:10::", "mask": 60, "local-address": {"address": "2001:db8:77:10::1", "mask": 60}}]}]),
        ("network.interface.wan", "status") => json!([0, {"up": true, "l3_device": if s.wan_dev.is_empty() { "eth0" } else { &s.wan_dev }, "device": "eth0", "ipv4-address": [{"address": "203.0.113.77", "mask": 24}]}]),
        ("network.interface.wan", m @ ("up" | "down")) => {
            s.log.push(format!("wan {m}"));
            json!([0, {}])
        }
        ("uci", "get") => {
            let mut values = serde_json::Map::new();
            values.insert("cfg01".into(), json!({".type": "defaults", "flow_offloading": if s.offload { "1" } else { "0" }}));
            for r in &s.rules {
                values.insert(r.clone(), json!({".type": "rule", "name": r, "target": "REJECT"}));
            }
            json!([0, {"values": values}])
        }
        ("uci", "add") => {
            let name = args["name"].as_str().unwrap_or("").to_string();
            s.log.push(format!("uci add {name}"));
            if !s.rules.contains(&name) {
                s.rules.push(name.clone());
            }
            json!([0, {"section": name}])
        }
        ("uci", "delete") => {
            let name = args["section"].as_str().unwrap_or("").to_string();
            s.log.push(format!("uci delete {name}"));
            s.rules.retain(|r| *r != name);
            json!([0, {}])
        }
        ("uci", "commit") => json!([0, {}]),
        _ => json!([4]),
    };
    json!({"jsonrpc": "2.0", "id": req.get("id").cloned().unwrap_or(Value::Null), "result": result})
}

fn handle(mut s: TcpStream, started: Instant, st: Arc<Mutex<MockState>>) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut line = String::new();
    let mut len = 0usize;
    if r.read_line(&mut line).is_err() {
        return;
    }
    loop {
        line.clear();
        if r.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let l = line.trim().to_lowercase();
        if l.is_empty() {
            break;
        }
        if let Some(v) = l.strip_prefix("content-length:") {
            len = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; len];
    if r.read_exact(&mut body).is_err() {
        return;
    }
    let out = match serde_json::from_slice::<Value>(&body) {
        Ok(req) => {
            std::thread::sleep(mock_delay(&req, &st));
            mock_reply(&req, started, &st).to_string()
        }
        Err(_) => json!({"error": {"message": "bad json"}}).to_string(),
    };
    let _ = write!(
        s,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        out.len(),
        out
    );
}

/// Serve a pretend router. Returns the bound address and its memory; keeps serving until the process ends.
pub fn serve_mock_state(bind: &str) -> std::io::Result<(std::net::SocketAddr, Arc<Mutex<MockState>>)> {
    let l = TcpListener::bind(bind)?;
    let addr = l.local_addr()?;
    let started = Instant::now();
    let st = Arc::new(Mutex::new(MockState {
        containers: ["home-assistant", "jellyfin", "adguard"].iter().map(|n| (n.to_string(), true)).collect(),
        ..Default::default()
    }));
    let shared = st.clone();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let st = shared.clone();
            std::thread::spawn(move || handle(c, started, st));
        }
    });
    Ok((addr, st))
}

pub fn serve_mock(bind: &str) -> std::io::Result<std::net::SocketAddr> {
    serve_mock_state(bind).map(|(a, _)| a)
}

} // native

#[cfg(test)]
mod tests {
    use super::*;

    fn logged_in(addr: std::net::SocketAddr) -> Client {
        let mut c = Client::new(&format!("http://{addr}"), MOCK_USER, MOCK_PASS, "eth0");
        c.login().expect("login");
        c
    }

    #[test]
    fn parses_dhcp_leases() {
        let l = parse_leases("1767000000 aa:bb:cc:00:00:01 192.168.1.5 laptop 01:aa\n1767000000 aa:bb:cc:00:00:02 192.168.1.6 * *\nbroken\n");
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].hostname, "laptop");
        assert_eq!(l[1].hostname, "192.168.1.6");
        assert_eq!(l[0].mac, "AA:BB:CC:00:00:01");
    }

    #[test]
    fn parses_system_info_and_counters() {
        let (up, load, tot, free) = parse_info(&json!({"uptime": 90, "load": [65536, 0, 0], "memory": {"total": 100, "free": 10, "available": 40}}));
        assert_eq!((up, tot, free), (90, 100, 40));
        assert!((load - 1.0).abs() < 1e-6);
        assert_eq!(parse_counters(&json!({"statistics": {"rx_bytes": 7, "tx_bytes": 3}})), (Some(7), Some(3)));
        assert_eq!(parse_counters(&json!({"up": true})), (None, None));
        assert_eq!(
            parse_board(&json!({"hostname": "r", "model": "m", "release": {"description": "OpenWrt"}})),
            ("r".to_string(), "m".to_string(), "OpenWrt".to_string())
        );
    }

    #[test]
    fn parses_wan_temp_docker_and_pause_rules() {
        assert_eq!(parse_wan_ip(&json!({"ipv4-address": [{"address": "1.2.3.4"}]})).as_deref(), Some("1.2.3.4"));
        assert_eq!(parse_temp("46000\n"), Some(46.0));
        assert_eq!(parse_temp("52"), Some(52.0));
        assert_eq!(parse_temp("n/a"), None);
        let c = parse_docker_ps("web|nginx|running|0.0.0.0:8123->8123/tcp, :::8123->8123/tcp|Up 2 hours\ndb|pg|exited||Exited (0) 1 hour ago\nbad line\n");
        assert_eq!(c.len(), 2);
        assert!(c[0].running && c[0].port == "8123");
        assert!(!c[1].running && c[1].port.is_empty());
        assert_eq!(pause_section("02:4c:ab:00:00:0a"), "rustylab_pause_024CAB00000A");
        let v = json!({"values": {"rustylab_pause_024CAB00000A": {}, "cfg1": {}}});
        assert_eq!(paused_from_sections(&v), vec!["02:4C:AB:00:00:0A".to_string()]);
    }

    #[test]
    fn reads_the_lan_prefixes() {
        let text = "4: br-lan    inet6 2001:db8:1:10::1/60 scope global dynamic \\       valid_lft 100sec\n4: br-lan    inet6 fd00:1::1/60 scope global \\ x\n4: br-lan    inet6 fe80::1/64 scope link\n4: br-lan    inet6 2001:db8:1:10::2/128 scope global\n5: x    inet6 nonsense/64\n";
        assert_eq!(parse_ip6_prefixes(text), vec!["2001:db8:1:10::".parse::<Ipv6Addr>().unwrap()]);
        let v = json!({"ipv6-address": [{"address": "2001:db8:5::7", "mask": 64}], "ipv6-prefix-assignment": [{"address": "2001:db8:6::", "mask": 64}, {"address": "fd00::", "mask": 64}]});
        assert_eq!(parse_lan_status(&v), vec!["2001:db8:5::".parse::<Ipv6Addr>().unwrap(), "2001:db8:6::".parse().unwrap()]);
        assert!(parse_lan_status(&json!(null)).is_empty());
    }

    #[test]
    fn notices_flow_offloading() {
        assert!(parse_uci_offload("firewall.@defaults[0].input='ACCEPT'\nfirewall.@defaults[0].flow_offloading='1'\n"));
        assert!(parse_uci_offload("firewall.cfg01e63d.flow_offloading='1'"));
        assert!(!parse_uci_offload("firewall.cfg01.flow_offloading='0'\nfirewall.cfg01.flow_offloading_hw='1'\n"));
        assert_eq!(offload_from_sections(&json!({})), None);
        let (addr, st) = serve_mock_state("127.0.0.1:0").unwrap();
        let c = logged_in(addr);
        assert_eq!(c.snapshot(false).unwrap().offload, Some(false));
        st.lock().unwrap().offload = true;
        assert_eq!(c.snapshot(false).unwrap().offload, Some(true));
    }

    #[test]
    fn a_failed_table_read_does_not_keep_the_old_table() {
        let with = |table: Option<&str>, asked| Snapshot { conntrack: table.map(String::from), conntrack_asked: asked, ..Default::default() };
        let mut r = Real::new(with(Some("a"), true));
        r.update(with(None, false), Instant::now());
        assert_eq!(r.snap.conntrack.as_deref(), Some("a"));
        r.update(with(None, true), Instant::now());
        assert_eq!(r.snap.conntrack, None);
        r.update(with(None, false), Instant::now());
        assert_eq!(r.snap.conntrack, None);
    }

    #[test]
    fn rate_math_and_counter_reset() {
        // 1,000,000 bytes in one second is 8 Mbps
        let (u, d) = rate_mbps(0, 1_000_000, 1.0, 0, 2_000_000);
        assert!((u - 8.0).abs() < 1e-4 && (d - 16.0).abs() < 1e-4);
        assert_eq!(rate_mbps(500, 100, 1.0, 500, 100), (0.0, 0.0));
    }

    #[test]
    fn talks_to_the_stand_in_router() {
        let addr = serve_mock("127.0.0.1:0").unwrap();
        let url = format!("http://{addr}");
        let c = logged_in(addr);
        let s = c.snapshot(true).expect("snapshot");
        assert_eq!(s.hostname, "mock-gateway");
        assert_eq!(s.leases.unwrap().len(), 3);
        assert!(s.uptime_s > 3_000_000);
        assert!(s.rx_bytes > Some(0));
        assert_eq!(s.wan_ip.as_deref(), Some("203.0.113.77"));
        assert_eq!(s.temp_c, Some(46.0));
        assert_eq!(s.lan6, vec!["2001:db8:77:10::".parse::<Ipv6Addr>().unwrap()]);
        let flows = crate::traffic::conntrack::parse(s.conntrack.as_deref().expect("connection table"));
        assert_eq!(flows.len(), 3);
        assert_eq!(s.containers.as_ref().map(|c| c.len()), Some(3));
        let mut bad = Client::new(&url, "root", "wrong", "eth0");
        assert!(bad.login().unwrap_err().contains("denied"));
        // without logging in, data calls are refused
        assert!(Client::new(&url, "x", "y", "eth0").snapshot(false).is_err());
    }

    #[test]
    fn pausing_a_device_adds_and_removes_a_firewall_rule() {
        let (addr, st) = serve_mock_state("127.0.0.1:0").unwrap();
        let c = logged_in(addr);
        c.run(&Cmd::Pause { mac: "02:4C:AB:00:00:0A".into(), pause: true }).unwrap();
        assert_eq!(st.lock().unwrap().rules, vec!["rustylab_pause_024CAB00000A".to_string()]);
        assert_eq!(c.snapshot(false).unwrap().paused, Some(vec!["02:4C:AB:00:00:0A".to_string()]));
        assert!(st.lock().unwrap().log.iter().any(|l| l.contains("firewall reload")));
        c.run(&Cmd::Pause { mac: "02:4C:AB:00:00:0A".into(), pause: false }).unwrap();
        assert!(st.lock().unwrap().rules.is_empty());
    }

    #[test]
    fn containers_gateway_and_system_commands_reach_the_router() {
        let (addr, st) = serve_mock_state("127.0.0.1:0").unwrap();
        let c = logged_in(addr);
        c.run(&Cmd::Docker { name: "jellyfin".into(), action: "stop".into() }).unwrap();
        let list = c.docker_ps().unwrap();
        assert!(!list.iter().find(|x| x.name == "jellyfin").unwrap().running);
        c.run(&Cmd::Docker { name: "jellyfin".into(), action: "start".into() }).unwrap();
        assert!(c.docker_ps().unwrap().iter().all(|x| x.running));
        assert!(c.run(&Cmd::Docker { name: "nope".into(), action: "stop".into() }).is_err());
        c.run(&Cmd::ReconnectWan).unwrap();
        c.run(&Cmd::Exec { label: "dns".into(), command: "/etc/init.d/dnsmasq".into(), params: vec!["restart".into()] }).unwrap();
        c.run(&Cmd::Reboot).unwrap();
        let log = st.lock().unwrap().log.join("\n");
        for want in ["wan down", "wan up", "exec /etc/init.d/dnsmasq restart", "reboot"] {
            assert!(log.contains(want), "missing {want} in {log}");
        }
    }

    #[test]
    fn speed_test_with_the_programs_every_router_has() {
        let (addr, st) = serve_mock_state("127.0.0.1:0").unwrap();
        let mut seen = Vec::new();
        let r = logged_in(addr).speed_test(&mut |e| seen.push(e)).unwrap();
        assert_eq!(r.latency_ms, Some(12.5));
        // four connections at 100 and 40 Mbps each; a busy computer only makes it slower
        let (d, u) = (r.down_mbps.unwrap(), r.up_mbps.unwrap());
        assert!(d > 150.0 && d < 450.0, "{d}");
        assert!(u > 60.0 && u < 200.0, "{u}");
        assert_eq!(seen.len(), 3);
        assert_eq!(st.lock().unwrap().speed_file, None, "the upload file must be removed");
    }

    #[test]
    fn speed_test_by_the_agent_keeps_a_missing_upload_missing() {
        let (addr, st) = serve_mock_state("127.0.0.1:0").unwrap();
        st.lock().unwrap().agent = true;
        let r = logged_in(addr).speed_test(&mut |_| {}).unwrap();
        assert_eq!((r.latency_ms, r.down_mbps, r.up_mbps), (Some(9.5), Some(512.0), None));
        assert!(r.problem.unwrap().contains("500"));
        assert!(!st.lock().unwrap().log.iter().any(|l| l.contains("uclient-fetch")));
    }

    #[test]
    fn speed_test_without_permission_says_what_to_do() {
        let (addr, st) = serve_mock_state("127.0.0.1:0").unwrap();
        st.lock().unwrap().deny_speed = true;
        assert!(logged_in(addr).speed_test(&mut |_| {}).unwrap_err().contains("allow-speed-test"));
    }

    /// LuCI's own permissions do not include these, without them the app shows "not reported".
    #[test]
    fn permission_file_lets_the_app_read_uplink_status() {
        let acl: Value = serde_json::from_str(include_str!("../deploy/openwrt/rustylab-acl.json")).unwrap();
        let group = &acl["rustylab-status"];
        for object in ["network.interface.lan", "network.interface.wan"] {
            assert_eq!(group["read"]["ubus"][object], json!(["status"]), "{object}");
        }
        assert!(group.get("write").is_none());
        assert_eq!(group["read"]["file"]["/tmp/dhcp.leases"], json!(["read"]));
        // the traffic counters come from the hardware group
        assert_eq!(acl["rustylab-hardware"]["read"]["ubus"]["network.device"], json!(["status"]));
    }

    /// The permission file must name exactly the commands the test starts.
    #[test]
    fn permission_file_covers_every_speed_test_command() {
        let acl: Value = serde_json::from_str(include_str!("../deploy/openwrt/rustylab-acl.json")).unwrap();
        let allowed: Vec<String> = acl["rustylab-speed-test"]["write"]["file"].as_object().unwrap().keys().cloned().collect();
        let (addr, st) = serve_mock_state("127.0.0.1:0").unwrap();
        logged_in(addr).speed_test(&mut |_| {}).unwrap();
        st.lock().unwrap().agent = true;
        logged_in(addr).speed_test(&mut |_| {}).unwrap();
        for l in st.lock().unwrap().log.iter().filter_map(|l| l.strip_prefix("exec ")) {
            assert!(allowed.iter().any(|a| l == a), "not allowed: {l}");
        }
        // sizes depend on the line, so check all of them; a wildcard would allow extra arguments
        assert!(!allowed.iter().any(|a| a.contains('*')));
        for n in DOWN_STEPS { assert!(allowed.iter().any(|a| a.ends_with(&format!("bytes={n}"))), "{n}"); }
        for n in UP_STEPS { assert!(allowed.iter().any(|a| a.ends_with(&format!("count={n}"))), "{n}"); }
        assert_eq!((step(&UP_STEPS, 0), step(&UP_STEPS, 31), step(&UP_STEPS, 999)), (4, 16, 128));
    }

    #[test]
    fn the_worker_keeps_polling_during_a_speed_test() {
        let (addr, st) = serve_mock_state("127.0.0.1:0").unwrap();
        // at least four transfers one after another, so longer than the second between two polls
        st.lock().unwrap().speed_delay = Duration::from_millis(700);
        let w = Worker::start(format!("http://{addr}"), MOCK_USER.into(), MOCK_PASS.into(), "eth0".into(), || {});
        w.send(Cmd::SpeedTest);
        let (mut started, mut polls) = (false, 0);
        loop {
            match w.rx.recv_timeout(Duration::from_secs(20)).expect("an answer") {
                Msg::Speed(speedtest::Event::Progress(..)) => started = true,
                Msg::Speed(speedtest::Event::Done(r)) => break assert!(r.unwrap().up_mbps.is_some()),
                Msg::Snapshot(r) => { r.unwrap(); if started { polls += 1; } }
                Msg::Done(..) => {}
            }
        }
        assert!(polls >= 1, "no poll while the test ran");
    }

    #[test]
    fn reads_the_ping_summary() {
        assert_eq!(parse_ping("64 bytes from 192.0.2.1\nround-trip min/avg/max = 16.426/17.036/17.466 ms\n"), Some(17.036));
        assert_eq!(parse_ping("5 packets transmitted, 0 packets received, 100% packet loss\n"), None);
        assert_eq!(parse_ping("rtt min/avg/max/mdev = 9.1/10.5/12.0/0.4 ms\n"), Some(10.5));
    }

    /// An answer of the agent is whole: what it no longer knows must not stay on screen.
    #[test]
    fn nothing_the_agent_stopped_telling_is_kept() {
        let hw = Hardware { ports: Ok(Vec::new()), radios: Ok(Vec::new()), wan_port: None, at: Instant::now() };
        for taken_ms in [None, Some(1)] {
            let full = Snapshot { containers: Some(Vec::new()), hw: Some(hw.clone()), ..counted(Some(1)) };
            let mut r = Real::new(full);
            r.update(Snapshot { taken_ms, ..counted(Some(2)) }, Instant::now());
            assert_eq!((r.snap.containers.is_some(), r.snap.hw.is_some()), (taken_ms.is_none(), taken_ms.is_none()));
            assert!(r.had_containers && r.had_hw, "so the open page stays");
        }
        let (start, mut r) = (Instant::now(), Real::new(counted(Some(0))));
        r.update(counted(Some(1_000_000)), start + Duration::from_secs(60));
        assert_eq!(r.rate, (None, None), "a minute's average is not the speed now");
    }

    fn counted(rx: Option<u64>) -> Snapshot {
        Snapshot { rx_bytes: rx, tx_bytes: rx, ..Default::default() }
    }

    #[test]
    fn a_missing_counter_leaves_a_gap_and_no_spike() {
        let t = Instant::now();
        let at = |s| t + Duration::from_secs(s);
        let mut r = Real::new(counted(Some(5_000_000_000)));
        assert_eq!(r.rate, (None, None), "one reading is not a speed");
        r.last = Some((Some(5_000_000_000), Some(5_000_000_000), t));
        r.update(counted(Some(5_001_000_000)), at(1));
        assert_eq!(r.rate, (Some(8.0), Some(8.0)));
        r.push_sample();
        r.update(counted(None), at(2));
        r.push_sample();
        r.update(counted(Some(5_003_000_000)), at(3));
        r.push_sample();
        r.update(counted(Some(5_004_000_000)), at(4));
        r.push_sample();
        r.missed();
        r.push_sample();
        r.update(counted(Some(5_009_000_000)), at(9));
        r.push_sample();
        let down: Vec<_> = r.hist.iter().map(|h| h.1).collect();
        assert_eq!(down, [Some(8.0), None, None, Some(8.0), None, None]);
    }

    #[test]
    fn what_could_not_be_read_stays_unknown() {
        let (addr, st) = serve_mock_state("127.0.0.1:0").unwrap();
        let c = logged_in(addr);
        st.lock().unwrap().broken = vec!["/tmp/dhcp.leases", "network.device status", "uci get"];
        let s = c.snapshot(false).unwrap();
        assert_eq!((s.leases, s.rx_bytes, s.tx_bytes, s.paused, s.offload), (None, None, None, None, None));
        st.lock().unwrap().broken.clear();
        let s = c.snapshot(false).unwrap();
        assert_eq!((s.leases.unwrap().len(), s.paused), (3, Some(vec![])));
        assert!(s.rx_bytes.is_some());
    }

    #[test]
    fn the_router_names_its_wan_device() {
        let (addr, st) = serve_mock_state("127.0.0.1:0").unwrap();
        let client = |dev: &str| {
            let mut c = Client::new(&format!("http://{addr}"), MOCK_USER, MOCK_PASS, dev);
            c.login().unwrap();
            c
        };
        st.lock().unwrap().wan_dev = "pppoe-wan".into();
        let c = client("");
        assert!(c.snapshot(false).unwrap().rx_bytes.is_some());
        assert_eq!(client("eth0").snapshot(false).unwrap().rx_bytes, None, "a wrong name is not a zero");
        // another device: one reading is left out, so no speed is computed across the change
        st.lock().unwrap().wan_dev = "wwan0".into();
        assert_eq!(c.snapshot(false).unwrap().rx_bytes, None);
        assert!(c.snapshot(false).unwrap().rx_bytes.is_some());
    }

    #[test]
    fn ipv6_leases_are_not_devices() {
        let text = "1767000000 02:4c:ab:00:00:0a 192.168.1.10 studio-mac *\nduid 00:01:00:01:02:03\n1767000000 11259375 2001:db8::15 phone-pro 00:01:00:01\n1767000000 [0] 2001:db8::16 * *\n";
        let l = parse_leases(text);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].hostname, "studio-mac");
    }

    #[test]
    fn only_a_mac_address_can_be_paused() {
        let (addr, st) = serve_mock_state("127.0.0.1:0").unwrap();
        let c = logged_in(addr);
        for bad in ["", "11259375", "02:4C:AB:00:00", "02:4C:AB:00:00:0G", "02:4C:AB:00:00:0A "] {
            for pause in [true, false] {
                assert!(c.set_paused(bad, pause).is_err(), "{bad}");
            }
        }
        assert!(st.lock().unwrap().log.is_empty(), "nothing may reach the router");
        // names in the firewall are not trusted either
        assert!(paused_from_sections(&json!({"values": {"rustylab_pause_ééé024CAB": {}, "rustylab_pause_024CAB0000ZZ": {}}})).is_empty());
    }

    #[test]
    fn finds_the_sockets_among_the_network_devices() {
        let ports = parse_ports(&mock_devices(0.0, 7, 3), None);
        assert_eq!(ports.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["eth0", "eth1", "eth2", "eth3", "eth4"]);
        assert_eq!((ports[0].link, ports[0].speed, ports[0].rx_bytes, ports[0].tx_bytes), (Some(true), Some((2500, true)), Some(7), Some(3)));
        assert_eq!(ports[3].speed, Some((100, false)));
        assert_eq!((ports[4].link, ports[4].speed), (Some(false), None));
        // a router with a built-in switch: eth0 leads to the switch
        let dsa = |name: &str| json!({"type": "Network device", "carrier": true, "speed": "1000F", "devtype": "dsa", "conduit": "eth0", "name": name});
        let v = json!({"eth0": {"type": "Network device", "devtype": "ethernet", "carrier": true, "link-supported": ["x"]}, "eth1": {"type": "Network device", "devtype": "ethernet", "link-supported": ["x"]},
            "lan10": dsa("lan10"), "lan2": dsa("lan2"), "lan2.5": {"type": "VLAN", "devtype": "vlan"}});
        let ports = parse_ports(&v, None);
        assert_eq!(ports.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["eth1", "lan2", "lan10"]);
        assert_eq!((ports[0].link, ports[0].rx_bytes), (None, None), "not told is not zero");
        // 22.03 does not say which one leads to the switch
        let mut v = v;
        for d in v.as_object_mut().unwrap().values_mut() { d.as_object_mut().unwrap().remove("conduit"); }
        let names = |wan| parse_ports(&v, wan).into_iter().map(|p| p.name).collect::<Vec<_>>();
        assert_eq!(names(None), ["lan2", "lan10"]);
        assert_eq!(names(Some("eth1")), ["eth1", "lan2", "lan10"]);
        // an older release that does not tell the kind of device
        let old = json!({"eth0": {"type": "Network device", "carrier": true, "speed": "-1F"}, "eth0.1": {"type": "VLAN"}, "wlan0": {"type": "Network device"}, "tap0": {"type": "Network device"}});
        let ports = parse_ports(&old, None);
        assert_eq!((ports.len(), ports[0].speed), (1, None));
        assert!(parse_ports(&json!(null), None).is_empty());
    }

    #[test]
    fn reads_radios_and_their_clients_without_the_password() {
        let (addr, _) = serve_mock_state("127.0.0.1:0").unwrap();
        assert!(mock_wireless().to_string().contains(MOCK_WIFI_KEY));
        let hw = logged_in(addr).hardware();
        assert!(!format!("{hw:?}").contains(MOCK_WIFI_KEY), "the Wi-Fi password was kept");
        let radios = hw.radios.unwrap();
        assert_eq!(radios.len(), 2);
        let r = &radios[0];
        assert_eq!((r.up, r.band, r.channel.as_deref(), r.width_mhz), (Some(true), Some("2.4 GHz"), Some("6"), Some(20)));
        let r = &radios[1];
        assert_eq!((r.band, r.channel.as_deref(), r.width_mhz, r.networks.len()), (Some("5 GHz"), Some("36"), Some(80), 2));
        assert_eq!((r.networks[0].ssid.as_str(), r.networks[0].noise), ("Example-Home", Some(-95)));
        let s = r.networks[0].stations.as_ref().unwrap();
        assert_eq!((s.len(), s[0].mac.as_str(), s[0].signal, s[0].rx_link), (2, "02:4C:AB:00:00:0A", Some(-48), Some(1080.6)));
        assert_eq!(r.networks[1].stations, Ok(vec![]), "no clients is not unknown");
        // values the router does not know
        let s = parse_stations(&json!({"results": [{"mac": "02:00:00:00:00:01", "signal": 0, "rx": {"rate": 0}}, {"mac": "x"}]})).unwrap();
        assert_eq!(s, [Station { mac: "02:00:00:00:00:01".into(), signal: None, rx_link: None, tx_link: None, rx_bytes: None, tx_bytes: None, rx_mbps: None, tx_mbps: None }]);
        // Broadcom's driver on a Raspberry Pi measures no signal and says zero everywhere
        let pi = json!({"mac": "02:00:00:00:00:01", "signal": 0, "signal_avg": 0, "noise": 0, "connected_time": 60, "rx": {"rate": 72200, "bytes": 5}, "tx": {"rate": 65000, "bytes": 6}});
        let s = &parse_stations(&json!({"results": [pi]})).unwrap()[0];
        assert_eq!((s.signal, s.rx_link, s.rx_bytes, s.tx_bytes, dbm(&json!(0))), (None, Some(72.2), Some(5), Some(6), None));
        let old = parse_radios(&json!({"radio0": {"config": {"hwmode": "11a", "channel": 44, "htmode": "HT40+"}}}));
        assert_eq!((old[0].band, old[0].channel.as_deref(), old[0].width_mhz, old[0].up), (Some("5 GHz"), Some("44"), Some(40), None));
    }

    #[test]
    fn says_why_ports_and_radios_are_missing() {
        let (addr, st) = serve_mock_state("127.0.0.1:0").unwrap();
        let c = logged_in(addr);
        st.lock().unwrap().no_iwinfo = true;
        let radios = c.hardware().radios.unwrap();
        assert!(radios.iter().flat_map(|r| &r.networks).all(|n| n.stations == Err(Missing::NotInstalled)));
        assert_eq!(radios[0].channel.as_deref(), Some("auto"));
        st.lock().unwrap().deny_hardware = true;
        let hw = c.hardware();
        assert_eq!((hw.ports.err(), hw.radios.err()), (Some(Missing::Denied), Some(Missing::Denied)));
        *st.lock().unwrap() = MockState { broken: vec!["network.device status", "network.wireless status"], ..Default::default() };
        let hw = c.hardware();
        assert_eq!((hw.ports.err(), hw.radios.err()), (Some(Missing::Failed), Some(Missing::Failed)));
    }

    #[test]
    fn port_speed_needs_two_readings() {
        let t = Instant::now();
        let snap = |s: u64, rx: Option<u64>| Snapshot {
            hw: Some(Hardware { ports: Ok(vec![Port { name: "lan1".into(), rx_bytes: rx, tx_bytes: Some(0), ..Default::default() }]), radios: Ok(vec![]), wan_port: None, at: t + Duration::from_secs(s) }),
            ..Default::default()
        };
        let speed = |r: &Real| { let p = &r.snap.hw.as_ref().unwrap().ports.as_ref().unwrap()[0]; (p.rx_mbps, p.tx_mbps) };
        let mut r = Real::new(snap(0, Some(1_000_000)));
        assert_eq!(speed(&r), (None, None));
        r.update(snap(10, Some(11_000_000)), t);
        assert_eq!(speed(&r), (Some(8.0), Some(0.0)));
        r.update(Snapshot::default(), t);
        assert_eq!(speed(&r), (Some(8.0), Some(0.0)), "stands between two readings");
        r.missed();
        assert_eq!(speed(&r), (None, None));
        r.update(snap(20, None), t);
        assert_eq!(speed(&r), (None, Some(0.0)));
        r.update(snap(30, Some(99_000_000)), t);
        assert_eq!(speed(&r), (None, Some(0.0)), "no speed across a gap");
    }

    #[test]
    fn station_speeds_need_two_readings_and_not_the_ports() {
        let t = Instant::now();
        let snap = |s: u64, down: u64| {
            let results = json!({"results": [{"mac": "02:00:00:00:00:01", "rx": {"bytes": 500}, "tx": {"bytes": down}}]});
            let network = WifiNetwork { device: "phy0-ap0".into(), ssid: String::new(), mode: "ap".into(), noise: None, stations: Ok(parse_stations(&results).unwrap()) };
            let radio = Radio { name: "radio0".into(), up: None, band: None, channel: None, width_mhz: None, networks: vec![network] };
            Snapshot { hw: Some(Hardware { ports: Err(Missing::Denied), radios: Ok(vec![radio]), wan_port: None, at: t + Duration::from_secs(s) }), ..Default::default() }
        };
        let speed = |r: &Real| { let s = &r.snap.hw.as_ref().unwrap().radios.as_ref().unwrap()[0].networks[0].stations.as_ref().unwrap()[0]; (s.rx_mbps, s.tx_mbps) };
        let mut r = Real::new(snap(0, 1_000_000));
        assert_eq!(speed(&r), (None, None));
        r.update(snap(10, 11_000_000), t);
        assert_eq!(speed(&r), (Some(0.0), Some(8.0)));
        // the device joined again, then a long silence
        r.update(snap(20, 100), t);
        assert_eq!(speed(&r), (Some(0.0), None));
        r.update(snap(60, 1_000), t);
        assert_eq!(speed(&r), (None, None));
        r.update(snap(70, 2_000), t);
        r.missed();
        assert_eq!(speed(&r), (None, None));
        assert_eq!(parse_stations(&json!({"results": [{"mac": "02:00:00:00:00:01", "rx": {"bytes": 0}}]})).unwrap()[0].rx_bytes, None);
    }

    #[test]
    fn the_root_storage_is_counted_in_kib() {
        assert_eq!(parse_root_disk(&json!({"root": {"total": 100, "free": 40}})), Some((102_400, 40_960)));
        for v in [json!({}), json!({"root": {"total": 0, "free": 0}}), json!({"root": {"total": 1, "free": 2}})] {
            assert_eq!(parse_root_disk(&v), None, "{v}");
        }
        let c = logged_in(serve_mock("127.0.0.1:0").unwrap());
        assert_eq!(c.snapshot(false).unwrap().metrics.disk, Some((249_000 * 1024, 182_000 * 1024)));
    }

    #[test]
    fn ports_and_radios_are_asked_less_often() {
        let (addr, st) = serve_mock_state("127.0.0.1:0").unwrap();
        let w = Worker::start(format!("http://{addr}"), MOCK_USER.into(), MOCK_PASS.into(), String::new(), || {});
        let mut with = Vec::new();
        while with.len() < 3 {
            if let Msg::Snapshot(r) = w.rx.recv_timeout(Duration::from_secs(20)).expect("an answer") {
                with.push(r.unwrap().hw.is_some());
            }
        }
        assert_eq!(with, [true, false, false]);
        assert_eq!(st.lock().unwrap().log.iter().filter(|l| *l == "network.wireless status").count(), 1);
    }

    #[test]
    fn permission_file_covers_ports_and_radios() {
        let acl: Value = serde_json::from_str(include_str!("../deploy/openwrt/rustylab-acl.json")).unwrap();
        let group = &acl["rustylab-hardware"];
        assert_eq!(group["read"]["ubus"], json!({"network.device": ["status"], "network.wireless": ["status"], "iwinfo": ["info", "assoclist"]}));
        assert!(group["write"].is_null(), "reading only");
    }

    #[test]
    fn unreachable_router_is_a_clean_error() {
        let mut c = Client::new("http://127.0.0.1:9", "root", "x", "eth0");
        assert!(c.login().unwrap_err().contains("cannot reach"));
    }
}
