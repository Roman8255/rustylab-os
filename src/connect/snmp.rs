//! SNMP v2c connector. Only GET and GETNEXT are sent, so nothing on the router can change.
//!
//! **SNMP v2c is not encrypted**: the community string and every reply cross the network as
//! plain text. Use it on the home LAN only, with a read-only community, never over the internet.
//! The community is `Config::password`; empty means `public`. The host may carry a port
//! (`192.0.2.1:1161`), 161 otherwise. `Config::user` is not used.
//!
//! What to expect from the values:
//! * WAN is the interface of the default route, else the only one named like a WAN
//!   (`wan`, `ppp`, `pppoe`, `wwan`). If neither is clear, the WAN fields stay `None`, and
//!   the client list may then hold WAN neighbours such as the provider's gateway.
//! * WAN counters are 64-bit where the router has them. Plain 32-bit counters wrap at 4 GiB
//!   (about half a minute at 1 Gbit/s).
//! * Uptime is the router's where it offers `hrSystemUptime`, else how long its SNMP service
//!   has been running.
//! * Clients come from the ARP table: addresses only, no names, no per-client traffic.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::{Client, Config, Connector, Status};

const PORT: u16 = 161;
const MAX_ROWS: usize = 1024;
const MAX_ARCS: usize = 128;
const MAX_TEXT: usize = 200;

const SYS_DESCR: &[u32] = &[1, 3, 6, 1, 2, 1, 1, 1, 0];
const SYS_UPTIME: &[u32] = &[1, 3, 6, 1, 2, 1, 1, 3, 0];
const HOST_UPTIME: &[u32] = &[1, 3, 6, 1, 2, 1, 25, 1, 1, 0];
const IF_DESCR: &[u32] = &[1, 3, 6, 1, 2, 1, 2, 2, 1, 2];
const IF_NAME: &[u32] = &[1, 3, 6, 1, 2, 1, 31, 1, 1, 1, 1];
const IF_IN: &[u32] = &[1, 3, 6, 1, 2, 1, 2, 2, 1, 10];
const IF_OUT: &[u32] = &[1, 3, 6, 1, 2, 1, 2, 2, 1, 16];
const IF_HC_IN: &[u32] = &[1, 3, 6, 1, 2, 1, 31, 1, 1, 1, 6];
const IF_HC_OUT: &[u32] = &[1, 3, 6, 1, 2, 1, 31, 1, 1, 1, 10];
/// ipRouteIfIndex of the destination 0.0.0.0.
const ROUTE_DEFAULT: &[u32] = &[1, 3, 6, 1, 2, 1, 4, 21, 1, 2, 0, 0, 0, 0];
/// ipCidrRouteIfIndex, rows with destination and mask 0.0.0.0.
const CIDR_DEFAULT: &[u32] = &[1, 3, 6, 1, 2, 1, 4, 24, 4, 1, 5, 0, 0, 0, 0, 0, 0, 0, 0];
/// inetCidrRouteIfIndex, rows for IPv4 0.0.0.0/0.
const INET_DEFAULT: &[u32] = &[1, 3, 6, 1, 2, 1, 4, 24, 7, 1, 7, 1, 4, 0, 0, 0, 0, 0];
/// ipAdEntIfIndex, indexed by the address.
const ADDR_IF: &[u32] = &[1, 3, 6, 1, 2, 1, 4, 20, 1, 2];
/// ipNetToMediaPhysAddress and ipNetToMediaType, indexed by interface and address.
const ARP_MAC: &[u32] = &[1, 3, 6, 1, 2, 1, 4, 22, 1, 2];
const ARP_TYPE: &[u32] = &[1, 3, 6, 1, 2, 1, 4, 22, 1, 4];

const TAG_INT: u8 = 0x02;
const TAG_OCTETS: u8 = 0x04;
const TAG_NULL: u8 = 0x05;
const TAG_OID: u8 = 0x06;
const TAG_SEQ: u8 = 0x30;
const TAG_IP: u8 = 0x40;
const TAG_COUNTER32: u8 = 0x41;
const TAG_GAUGE: u8 = 0x42;
const TAG_TICKS: u8 = 0x43;
const TAG_COUNTER64: u8 = 0x46;
const TAG_END_OF_VIEW: u8 = 0x82;
const PDU_GET: u8 = 0xa0;
const PDU_GETNEXT: u8 = 0xa1;
const PDU_RESPONSE: u8 = 0xa2;
/// The version field of SNMP v2c.
const V2C: i64 = 1;

// ---- BER ----

#[derive(Debug, PartialEq)]
enum Value {
    Int(i64),
    /// Counter32, Gauge32, TimeTicks and Counter64.
    Uint(u64),
    Bytes(Vec<u8>),
    EndOfView,
    /// Null, noSuchObject, noSuchInstance and types this connector has no use for.
    Missing,
}

impl Value {
    fn uint(&self) -> Option<u64> {
        match self {
            Value::Uint(v) => Some(*v),
            _ => None,
        }
    }

    /// An interface index: positive and small enough to be an OID arc.
    fn if_index(&self) -> Option<u32> {
        match self {
            Value::Int(v) => u32::try_from(*v).ok().filter(|v| *v > 0),
            _ => None,
        }
    }
}

fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    if body.len() < 0x80 {
        out.push(body.len() as u8);
    } else {
        let bytes = (body.len() as u32).to_be_bytes();
        let skip = bytes.iter().take_while(|b| **b == 0).count();
        out.push(0x80 | (4 - skip) as u8);
        out.extend_from_slice(&bytes[skip..]);
    }
    out.extend_from_slice(body);
    out
}

fn int(v: i64) -> Vec<u8> {
    let bytes = v.to_be_bytes();
    let mut from = 0;
    while from < 7 && ((bytes[from] == 0 && bytes[from + 1] < 0x80) || (bytes[from] == 0xff && bytes[from + 1] >= 0x80)) {
        from += 1;
    }
    tlv(TAG_INT, &bytes[from..])
}

fn oid(arcs: &[u32]) -> Vec<u8> {
    let mut body = Vec::new();
    let first = u64::from(arcs[0]) * 40 + u64::from(arcs[1]);
    for v in std::iter::once(first).chain(arcs[2..].iter().map(|a| u64::from(*a))) {
        let mut shift = 63;
        while shift > 0 && v >> shift == 0 {
            shift -= 7;
        }
        while shift > 0 {
            body.push(0x80 | ((v >> shift) & 0x7f) as u8);
            shift -= 7;
        }
        body.push((v & 0x7f) as u8);
    }
    tlv(TAG_OID, &body)
}

/// Takes one element off the front of `buf`. Never reads past it, whatever the length says.
fn take<'a>(buf: &mut &'a [u8]) -> Result<(u8, &'a [u8]), String> {
    let bad = || "malformed SNMP reply".to_string();
    let (&tag, rest) = buf.split_first().ok_or_else(bad)?;
    let (&first, mut rest) = rest.split_first().ok_or_else(bad)?;
    if tag & 0x1f == 0x1f {
        return Err(bad());
    }
    let len = if first < 0x80 {
        usize::from(first)
    } else {
        let count = usize::from(first & 0x7f);
        // 0 would be the indefinite form, which SNMP forbids.
        if count == 0 || count > 4 || count > rest.len() {
            return Err(bad());
        }
        let (digits, tail) = rest.split_at(count);
        rest = tail;
        digits.iter().fold(0usize, |n, b| n.saturating_mul(256).saturating_add(usize::from(*b)))
    };
    if len > rest.len() {
        return Err(bad());
    }
    let (body, tail) = rest.split_at(len);
    *buf = tail;
    Ok((tag, body))
}

fn expect<'a>(buf: &mut &'a [u8], tag: u8) -> Result<&'a [u8], String> {
    match take(buf)? {
        (t, body) if t == tag => Ok(body),
        _ => Err("malformed SNMP reply".into()),
    }
}

fn read_int(body: &[u8]) -> Result<i64, String> {
    if body.is_empty() || body.len() > 8 {
        return Err("malformed SNMP number".into());
    }
    let sign = if body[0] >= 0x80 { -1 } else { 0 };
    Ok(body.iter().fold(sign, |n, b| (n << 8) | i64::from(*b)))
}

/// Some agents leave out the leading zero of a large unsigned number, so the top bit is not a sign.
fn read_uint(body: &[u8]) -> Result<u64, String> {
    let digits = &body[body.iter().take_while(|b| **b == 0).count()..];
    if body.is_empty() || digits.len() > 8 {
        return Err("malformed SNMP counter".into());
    }
    Ok(digits.iter().fold(0, |n, b| (n << 8) | u64::from(*b)))
}

fn read_oid(body: &[u8]) -> Result<Vec<u32>, String> {
    let bad = || "malformed SNMP object id".to_string();
    let mut arcs = Vec::new();
    let mut v: u32 = 0;
    let mut open = false;
    for b in body {
        if v > u32::MAX >> 7 {
            return Err(bad());
        }
        v = (v << 7) | u32::from(b & 0x7f);
        open = b & 0x80 != 0;
        if !open {
            if arcs.is_empty() {
                let top = (v / 40).min(2);
                arcs.extend([top, v - top * 40]);
            } else {
                arcs.push(v);
            }
            if arcs.len() > MAX_ARCS {
                return Err(bad());
            }
            v = 0;
        }
    }
    if open || arcs.is_empty() {
        return Err(bad());
    }
    Ok(arcs)
}

fn read_value(tag: u8, body: &[u8]) -> Result<Value, String> {
    Ok(match tag {
        TAG_INT => Value::Int(read_int(body)?),
        TAG_COUNTER32 | TAG_GAUGE | TAG_TICKS | TAG_COUNTER64 => Value::Uint(read_uint(body)?),
        TAG_OCTETS | TAG_IP => Value::Bytes(body.to_vec()),
        TAG_END_OF_VIEW => Value::EndOfView,
        _ => Value::Missing,
    })
}

fn encode_request(community: &[u8], pdu: u8, id: i32, oids: &[&[u32]]) -> Vec<u8> {
    let mut binds = Vec::new();
    for o in oids {
        binds.extend(tlv(TAG_SEQ, &[oid(o), tlv(TAG_NULL, &[])].concat()));
    }
    let body = [int(id.into()), int(0), int(0), tlv(TAG_SEQ, &binds)].concat();
    tlv(TAG_SEQ, &[int(V2C), tlv(TAG_OCTETS, community), tlv(pdu, &body)].concat())
}

struct Response {
    community: Vec<u8>,
    id: i64,
    error: i64,
    binds: Vec<(Vec<u32>, Value)>,
}

fn decode_response(mut data: &[u8]) -> Result<Response, String> {
    let mut msg = expect(&mut data, TAG_SEQ)?;
    if read_int(expect(&mut msg, TAG_INT)?)? != V2C {
        return Err("reply is not SNMP v2c".into());
    }
    let community = expect(&mut msg, TAG_OCTETS)?.to_vec();
    let mut pdu = expect(&mut msg, PDU_RESPONSE)?;
    let id = read_int(expect(&mut pdu, TAG_INT)?)?;
    let error = read_int(expect(&mut pdu, TAG_INT)?)?;
    expect(&mut pdu, TAG_INT)?; // error index
    let mut list = expect(&mut pdu, TAG_SEQ)?;
    let mut binds = Vec::new();
    while !list.is_empty() {
        let mut bind = expect(&mut list, TAG_SEQ)?;
        let name = read_oid(expect(&mut bind, TAG_OID)?)?;
        let (tag, body) = take(&mut bind)?;
        binds.push((name, read_value(tag, body)?));
    }
    Ok(Response { community, id, error, binds })
}

// ---- Requests ----

#[derive(Clone, Copy)]
struct Timing {
    /// How long to wait for one reply before asking again.
    wait: Duration,
    tries: u32,
    /// Longest a whole poll may take.
    poll: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing { wait: Duration::from_secs(1), tries: 3, poll: Duration::from_secs(20) }
    }
}

/// The rows below one object, keyed by what follows its id.
struct Walk {
    rows: Vec<(Vec<u32>, Value)>,
    /// False when the table was cut short, so it must not pass for the whole one.
    complete: bool,
}

struct Session {
    socket: UdpSocket,
    community: Vec<u8>,
    timing: Timing,
    deadline: Instant,
    id: i32,
}

impl Session {
    /// Sends one request and waits for the reply that belongs to it.
    fn request(&mut self, pdu: u8, oids: &[&[u32]]) -> Result<Response, String> {
        self.id = self.id % 0x3fff_ffff + 1;
        let packet = encode_request(&self.community, pdu, self.id, oids);
        let failed = |e: std::io::Error| match e.kind() {
            ErrorKind::ConnectionRefused => "the router has no SNMP service on that port".to_string(),
            _ => format!("SNMP network error: {e}"),
        };
        let mut buf = vec![0u8; 65536];
        for _ in 0..self.timing.tries {
            if Instant::now() >= self.deadline {
                break;
            }
            self.socket.send(&packet).map_err(failed)?;
            let until = (Instant::now() + self.timing.wait).min(self.deadline);
            loop {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                self.socket.set_read_timeout(Some(left)).map_err(failed)?;
                match self.socket.recv(&mut buf) {
                    // Anything else (late, foreign or broken datagrams) is ignored.
                    Ok(n) => match decode_response(&buf[..n]) {
                        Ok(r) if r.id == i64::from(self.id) && r.community == self.community => return Ok(r),
                        _ => {}
                    },
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break,
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) => return Err(failed(e)),
                }
            }
        }
        Err("no SNMP reply: is SNMP v2c enabled on the router, and is the community string right?".into())
    }

    /// One value per asked object, in order. Objects the router does not have are `Missing`.
    fn get(&mut self, oids: &[&[u32]]) -> Result<Vec<Value>, String> {
        let mut reply = self.request(PDU_GET, oids)?;
        // Some agents fail the whole request over one object they lack: ask one at a time.
        if reply.error != 0 && oids.len() > 1 {
            let mut values = Vec::new();
            for o in oids {
                values.extend(self.get(&[o])?);
            }
            return Ok(values);
        }
        if reply.error != 0 {
            reply.binds.clear();
        }
        Ok(oids
            .iter()
            .map(|o| match reply.binds.iter().position(|(name, _)| name == o) {
                Some(i) => reply.binds.swap_remove(i).1,
                None => Value::Missing,
            })
            .collect())
    }

    fn walk(&mut self, base: &[u32]) -> Result<Walk, String> {
        let mut rows = Vec::new();
        let mut at = base.to_vec();
        while rows.len() < MAX_ROWS {
            let reply = self.request(PDU_GETNEXT, &[&at])?;
            let Some((name, value)) = reply.binds.into_iter().next().filter(|_| reply.error == 0) else { break };
            if value == Value::EndOfView || !name.starts_with(base) {
                return Ok(Walk { rows, complete: true });
            }
            // An agent that does not move forward would keep us here for ever.
            if name <= at {
                break;
            }
            rows.push((name[base.len()..].to_vec(), value));
            at = name;
        }
        Ok(Walk { rows, complete: false })
    }
}

// ---- What the values mean ----

fn text(value: &Value) -> Option<String> {
    let Value::Bytes(bytes) = value else { return None };
    let clean: String = String::from_utf8_lossy(bytes).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let joined = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(joined.chars().take(MAX_TEXT).collect()).filter(|s: &String| !s.is_empty())
}

/// The interface the default route leaves by, else the only one with a WAN-like name.
fn wan_interface(s: &mut Session) -> Result<Option<u32>, String> {
    if let Some(i) = s.get(&[ROUTE_DEFAULT])?[0].if_index() {
        return Ok(Some(i));
    }
    for table in [CIDR_DEFAULT, INET_DEFAULT] {
        if let Some(i) = s.walk(table)?.rows.iter().find_map(|(_, v)| v.if_index()) {
            return Ok(Some(i));
        }
    }
    let mut names = s.walk(IF_NAME)?;
    if names.rows.is_empty() {
        names = s.walk(IF_DESCR)?;
    }
    if !names.complete {
        return Ok(None);
    }
    let mut found = names.rows.iter().filter_map(|(index, v)| {
        let name = text(v)?.to_ascii_lowercase();
        let wan = ["wan", "ppp", "wwan"].iter().any(|p| name.starts_with(p));
        index.first().copied().filter(|_| wan && index.len() == 1)
    });
    Ok(match (found.next(), found.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    })
}

/// Received and sent bytes of one interface, both of the same counter width.
fn counters(s: &mut Session, index: u32, wide: bool) -> Result<(Option<u64>, Option<u64>), String> {
    let (rx, tx) = if wide { (IF_HC_IN, IF_HC_OUT) } else { (IF_IN, IF_OUT) };
    let v = s.get(&[&[rx, &[index]].concat(), &[tx, &[index]].concat()])?;
    Ok((v[0].uint(), v[1].uint()))
}

fn wan_address(s: &mut Session, wan: u32) -> Result<Option<String>, String> {
    Ok(s.walk(ADDR_IF)?.rows.iter().filter(|(_, v)| v.if_index() == Some(wan)).find_map(|(index, _)| {
        ipv4(index).filter(|ip| ip != "0.0.0.0")
    }))
}

fn ipv4(arcs: &[u32]) -> Option<String> {
    let octets: [u32; 4] = arcs.try_into().ok()?;
    octets.iter().all(|o| *o <= 255).then(|| octets.map(|o| o.to_string()).join("."))
}

/// The ARP table, without what sits on the WAN side. `None` when the router has no such table.
fn clients(s: &mut Session, wan: Option<u32>) -> Result<Option<Vec<Client>>, String> {
    let macs = s.walk(ARP_MAC)?;
    if !macs.complete || macs.rows.is_empty() {
        return Ok(None);
    }
    let invalid: HashSet<Vec<u32>> = s.walk(ARP_TYPE)?.rows.into_iter().filter(|(_, v)| *v == Value::Int(2)).map(|(i, _)| i).collect();
    let mut list = Vec::new();
    for (index, value) in &macs.rows {
        let (Some((&interface, address)), Value::Bytes(mac)) = (index.split_first(), value) else { continue };
        // Odd first byte: broadcast or multicast, not a device.
        let device = mac.len() == 6 && mac[0] & 1 == 0 && mac.iter().any(|b| *b != 0);
        if !device || Some(interface) == wan || invalid.contains(index) {
            continue;
        }
        let Some(ip) = ipv4(address) else { continue };
        let mac = mac.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":");
        list.push(Client { ip, mac, ..Client::default() });
    }
    Ok(Some(list))
}

// ---- Connector ----

struct Snmp {
    session: Session,
    /// The WAN interface and whether it has 64-bit counters. The width is kept between polls,
    /// because switching it would look like a huge jump in traffic.
    width: Option<(u32, bool)>,
}

impl Connector for Snmp {
    fn poll(&mut self) -> Result<Status, String> {
        let s = &mut self.session;
        s.deadline = Instant::now() + s.timing.poll;
        let system = s.get(&[SYS_DESCR, HOST_UPTIME, SYS_UPTIME])?;
        if system.iter().all(|v| *v == Value::Missing) {
            return Err("the router answers SNMP but shows no system information to this community".into());
        }
        let mut status = Status {
            model: text(&system[0]),
            // Some agents have hrSystemUptime but always answer 0.
            uptime_s: system[1].uint().filter(|ticks| *ticks > 0).or(system[2].uint()).map(|ticks| ticks / 100),
            ..Status::default()
        };
        let wan = wan_interface(s)?;
        if let Some(index) = wan {
            let known = self.width.filter(|(i, _)| *i == index).map(|(_, wide)| wide);
            let mut wide = known.unwrap_or(true);
            let (mut rx, mut tx) = counters(s, index, wide)?;
            if known.is_none() {
                if rx.is_none() || tx.is_none() {
                    wide = false;
                    (rx, tx) = counters(s, index, wide)?;
                }
                if rx.is_some() && tx.is_some() {
                    self.width = Some((index, wide));
                }
            }
            (status.wan_rx_bytes, status.wan_tx_bytes) = (rx, tx);
            status.wan_ip = wan_address(s, index)?;
        }
        // Read last and allowed to fail: a long table must not cost the values above.
        status.clients = clients(s, wan).unwrap_or(None);
        Ok(status)
    }
}

fn resolve(host: &str) -> Result<SocketAddr, String> {
    let host = host.trim();
    // Windows resolves an empty name to this computer
    if host.is_empty() {
        return Err("the router address is missing".into());
    }
    if let Ok(address) = host.parse::<SocketAddr>() {
        return Ok(address);
    }
    if let Ok(ip) = host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, PORT));
    }
    let found = match host.split_once(':') {
        Some(_) => host.to_socket_addrs(),
        None => (host, PORT).to_socket_addrs(),
    };
    let mut found: Vec<SocketAddr> = found.map_err(|e| format!("bad router address: {e}"))?.collect();
    found.sort_by_key(|a| !a.is_ipv4());
    found.first().copied().ok_or_else(|| "bad router address".into())
}

fn open(config: &Config, timing: Timing) -> Result<Snmp, String> {
    let address = resolve(&config.host)?;
    let local = if address.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
    let socket = UdpSocket::bind(local).and_then(|s| s.connect(address).map(|()| s)).map_err(|e| format!("SNMP network error: {e}"))?;
    let community = if config.password.is_empty() { "public" } else { &config.password };
    let seed = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let session = Session { socket, community: community.into(), timing, deadline: Instant::now(), id: (seed & 0x0fff_ffff) as i32 };
    Ok(Snmp { session, width: None })
}

/// Sends nothing yet: the router is first asked by `poll`.
pub fn connect(config: &Config) -> Result<Box<dyn Connector>, String> {
    Ok(Box::new(open(config, Timing::default())?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::ops::Bound;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;

    type Mib = BTreeMap<Vec<u32>, Vec<u8>>;

    #[derive(Clone, Copy, PartialEq)]
    enum Trouble {
        None,
        Silent,
        /// Junk and a reply to another request arrive before the right one.
        Noise,
        /// GETNEXT answers with the object it was asked about.
        Stuck,
        /// A GET for any missing object fails as a whole.
        Strict,
    }

    struct Agent {
        mib: Arc<Mutex<Mib>>,
        seen: Arc<Mutex<Vec<u8>>>,
        port: u16,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl Drop for Agent {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            self.thread.take().map(JoinHandle::join);
        }
    }

    fn reply(community: &[u8], id: i64, error: i64, binds: Vec<(Vec<u32>, Vec<u8>)>) -> Vec<u8> {
        let list: Vec<u8> = binds.iter().flat_map(|(o, v)| tlv(TAG_SEQ, &[oid(o), v.clone()].concat())).collect();
        let pdu = [int(id), int(error), int(0), tlv(TAG_SEQ, &list)].concat();
        tlv(TAG_SEQ, &[int(V2C), tlv(TAG_OCTETS, community), tlv(PDU_RESPONSE, &pdu)].concat())
    }

    /// Community, PDU type, request id and the asked objects.
    type Request = (Vec<u8>, u8, i64, Vec<Vec<u32>>);

    fn parse_request(mut data: &[u8]) -> Result<Request, String> {
        let mut msg = expect(&mut data, TAG_SEQ)?;
        expect(&mut msg, TAG_INT)?;
        let community = expect(&mut msg, TAG_OCTETS)?.to_vec();
        let (kind, mut pdu) = take(&mut msg)?;
        let id = read_int(expect(&mut pdu, TAG_INT)?)?;
        expect(&mut pdu, TAG_INT)?;
        expect(&mut pdu, TAG_INT)?;
        let mut list = expect(&mut pdu, TAG_SEQ)?;
        let mut oids = Vec::new();
        while !list.is_empty() {
            let mut bind = expect(&mut list, TAG_SEQ)?;
            oids.push(read_oid(expect(&mut bind, TAG_OID)?)?);
        }
        Ok((community, kind, id, oids))
    }

    fn agent(mib: Mib, community: &'static str, trouble: Trouble) -> Agent {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
        let port = socket.local_addr().unwrap().port();
        let mib = Arc::new(Mutex::new(mib));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (m, s, end) = (mib.clone(), seen.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while !end.load(Ordering::SeqCst) {
                let Ok((n, from)) = socket.recv_from(&mut buf) else { continue };
                let (asked, kind, id, oids) = parse_request(&buf[..n]).unwrap();
                s.lock().unwrap().push(kind);
                // A real agent stays silent for a wrong community.
                if trouble == Trouble::Silent || asked != community.as_bytes() {
                    continue;
                }
                let mib = m.lock().unwrap();
                let refused = trouble == Trouble::Strict && kind == PDU_GET && oids.iter().any(|o| !mib.contains_key(o));
                let binds = oids
                    .into_iter()
                    .map(|o| match kind {
                        PDU_GET => {
                            let value = mib.get(&o).cloned().unwrap_or_else(|| tlv(0x81, &[]));
                            (o, value)
                        }
                        _ if trouble == Trouble::Stuck => (o, int(1)),
                        _ => match mib.range((Bound::Excluded(o.clone()), Bound::Unbounded)).next() {
                            Some((next, value)) => (next.clone(), value.clone()),
                            None => (o, tlv(TAG_END_OF_VIEW, &[])),
                        },
                    })
                    .collect::<Vec<_>>();
                if trouble == Trouble::Noise {
                    let _ = socket.send_to(b"\x30\x84\xff\xff\xff\xff", from);
                    let _ = socket.send_to(&reply(&asked, id + 1, 0, Vec::new()), from);
                }
                // 2 is noSuchName.
                let _ = socket.send_to(&reply(&asked, id, if refused { 2 } else { 0 }, binds), from);
            }
        });
        Agent { mib, seen, port, stop, thread: Some(thread) }
    }

    fn client_of(agent: &Agent, password: &str) -> Snmp {
        let config = Config { host: format!("127.0.0.1:{}", agent.port), password: password.into(), ..Config::default() };
        let timing = Timing { wait: Duration::from_millis(500), tries: 2, poll: Duration::from_secs(10) };
        open(&config, timing).unwrap()
    }

    fn uint(tag: u8, v: u64) -> Vec<u8> {
        let mut bytes = v.to_be_bytes().to_vec();
        while bytes.len() > 1 && bytes[0] == 0 {
            bytes.remove(0);
        }
        if bytes[0] >= 0x80 {
            bytes.insert(0, 0);
        }
        tlv(tag, &bytes)
    }

    fn string(s: &str) -> Vec<u8> {
        tlv(TAG_OCTETS, s.as_bytes())
    }

    fn mac(last: u8) -> Vec<u8> {
        tlv(TAG_OCTETS, &[0x00, 0x00, 0x5e, 0x00, 0x53, last])
    }

    fn row(base: &[u32], index: &[u32]) -> Vec<u32> {
        [base, index].concat()
    }

    /// A made-up router: LAN is interface 1, WAN is interface 2.
    fn router() -> Mib {
        let mut m = Mib::new();
        m.insert(SYS_DESCR.to_vec(), string("Example Router\r\nfirmware 1.0"));
        m.insert(SYS_UPTIME.to_vec(), uint(TAG_TICKS, 500));
        m.insert(HOST_UPTIME.to_vec(), uint(TAG_TICKS, 360_000));
        m.insert(row(IF_NAME, &[1]), string("br-lan"));
        m.insert(row(IF_NAME, &[2]), string("eth1"));
        m.insert(ROUTE_DEFAULT.to_vec(), int(2));
        for (base, index, v) in [(IF_IN, 2, 1111), (IF_OUT, 2, 2222)] {
            m.insert(row(base, &[index]), uint(TAG_COUNTER32, v));
        }
        m.insert(row(IF_HC_IN, &[2]), uint(TAG_COUNTER64, u64::MAX - 1));
        m.insert(row(IF_HC_OUT, &[2]), uint(TAG_COUNTER64, 7_000_000_000));
        m.insert(row(ADDR_IF, &[192, 0, 2, 1]), int(1));
        m.insert(row(ADDR_IF, &[198, 51, 100, 7]), int(2));
        for (index, address, value) in [
            (1, [192, 0, 2, 10], mac(0x0a)),
            (1, [192, 0, 2, 11], mac(0x0b)),
            (1, [192, 0, 2, 12], mac(0x0c)), // marked invalid below
            (1, [192, 0, 2, 255], tlv(TAG_OCTETS, &[0xff; 6])),
            (2, [198, 51, 100, 1], mac(0x01)), // the provider's gateway
        ] {
            let entry = [&[index][..], &address].concat();
            let kind = if address[3] == 12 { 2 } else { 3 };
            m.insert(row(ARP_MAC, &entry), value);
            m.insert(row(ARP_TYPE, &entry), int(kind));
        }
        m
    }

    fn client(ip: &str, mac: &str) -> Client {
        Client { ip: ip.into(), mac: mac.into(), ..Client::default() }
    }

    #[test]
    fn reads_a_router() {
        let a = agent(router(), "public", Trouble::None);
        let status = client_of(&a, "").poll().unwrap();
        assert_eq!(
            status,
            Status {
                model: Some("Example Router firmware 1.0".into()),
                uptime_s: Some(3600),
                wan_ip: Some("198.51.100.7".into()),
                wan_rx_bytes: Some(u64::MAX - 1),
                wan_tx_bytes: Some(7_000_000_000),
                clients: Some(vec![client("192.0.2.10", "00:00:5E:00:53:0A"), client("192.0.2.11", "00:00:5E:00:53:0B")]),
                ..Status::default()
            }
        );
        assert!(a.seen.lock().unwrap().iter().all(|k| *k == PDU_GET || *k == PDU_GETNEXT));
    }

    #[test]
    fn uses_32_bit_counters_and_keeps_to_them() {
        let mut mib = router();
        let high: Vec<_> = [IF_HC_IN, IF_HC_OUT].iter().map(|b| (row(b, &[2]), mib.remove(&row(b, &[2])).unwrap())).collect();
        mib.remove(HOST_UPTIME);
        let a = agent(mib, "secret", Trouble::None);
        let mut c = client_of(&a, "secret");
        let status = c.poll().unwrap();
        assert_eq!((status.wan_rx_bytes, status.wan_tx_bytes, status.uptime_s), (Some(1111), Some(2222), Some(5)));
        a.mib.lock().unwrap().extend(high);
        assert_eq!(c.poll().unwrap().wan_rx_bytes, Some(1111));
    }

    #[test]
    fn finds_the_wan_by_other_route_tables_and_by_name() {
        for base in [CIDR_DEFAULT, INET_DEFAULT] {
            let mut mib = router();
            mib.remove(ROUTE_DEFAULT);
            mib.insert(row(base, &[0, 192, 0, 2, 254]), int(2));
            assert_eq!(client_of(&agent(mib, "public", Trouble::None), "").poll().unwrap().wan_tx_bytes, Some(7_000_000_000));
        }
        let mut mib = router();
        mib.remove(ROUTE_DEFAULT);
        mib.insert(row(IF_NAME, &[2]), string("pppoe-wan"));
        assert_eq!(client_of(&agent(mib, "public", Trouble::None), "").poll().unwrap().wan_tx_bytes, Some(7_000_000_000));
    }

    #[test]
    fn a_host_uptime_of_zero_is_not_believed() {
        let mut mib = router();
        mib.insert(HOST_UPTIME.to_vec(), uint(TAG_TICKS, 0));
        assert_eq!(client_of(&agent(mib, "public", Trouble::None), "").poll().unwrap().uptime_s, Some(5));
    }

    #[test]
    fn one_refused_object_does_not_hide_the_others() {
        let mut mib = router();
        mib.remove(HOST_UPTIME);
        let status = client_of(&agent(mib, "public", Trouble::Strict), "").poll().unwrap();
        assert_eq!((status.model.as_deref(), status.uptime_s), (Some("Example Router firmware 1.0"), Some(5)));
        assert_eq!(status.wan_rx_bytes, Some(u64::MAX - 1));
    }

    #[test]
    fn unknown_stays_unknown() {
        let mut mib = router();
        mib.retain(|o, _| o.starts_with(&SYS_DESCR[..7]));
        let status = client_of(&agent(mib, "public", Trouble::None), "").poll().unwrap();
        assert_eq!((status.wan_rx_bytes, status.wan_tx_bytes, status.wan_ip, status.clients), (None, None, None, None));
        // Two interfaces that look like WAN: no guessing.
        let mut mib = router();
        mib.remove(ROUTE_DEFAULT);
        mib.insert(row(IF_NAME, &[1]), string("wan"));
        mib.insert(row(IF_NAME, &[2]), string("wwan0"));
        assert_eq!(client_of(&agent(mib, "public", Trouble::None), "").poll().unwrap().wan_rx_bytes, None);
    }

    #[test]
    fn skips_datagrams_that_are_not_the_answer() {
        let a = agent(router(), "public", Trouble::Noise);
        assert_eq!(client_of(&a, "").poll().unwrap().wan_rx_bytes, Some(u64::MAX - 1));
    }

    #[test]
    fn leaves_an_agent_that_does_not_move_on() {
        let a = agent(router(), "public", Trouble::Stuck);
        let status = client_of(&a, "").poll().unwrap();
        assert_eq!((status.clients, status.wan_ip), (None, None));
        assert!(a.seen.lock().unwrap().len() < 20);
    }

    #[test]
    fn gives_up_on_silence_and_a_wrong_community() {
        for (trouble, password) in [(Trouble::Silent, ""), (Trouble::None, "wrong-secret")] {
            let a = agent(router(), "public", trouble);
            let start = Instant::now();
            let error = client_of(&a, password).poll().unwrap_err();
            assert!(error.contains("community") && !error.contains("wrong-secret"), "{error}");
            assert!(start.elapsed() < Duration::from_secs(5));
        }
    }

    #[test]
    fn requests_match_the_wire_format() {
        let expected = b"\x30\x26\x02\x01\x01\x04\x06public\xa0\x19\x02\x01\x01\x02\x01\x00\x02\x01\x00\
            \x30\x0e\x30\x0c\x06\x08\x2b\x06\x01\x02\x01\x01\x01\x00\x05\x00";
        assert_eq!(encode_request(b"public", PDU_GET, 1, &[SYS_DESCR]), expected);
    }

    const REPLY: &[u8] = b"\x30\x32\x02\x01\x01\x04\x06public\xa2\x25\x02\x01\x07\x02\x01\x00\x02\x01\x00\
        \x30\x1a\x30\x18\x06\x0b\x2b\x06\x01\x02\x01\x1f\x01\x01\x01\x06\x02\
        \x46\x09\x00\xff\xff\xff\xff\xff\xff\xff\xfe";

    #[test]
    fn replies_match_the_wire_format() {
        let r = decode_response(REPLY).unwrap();
        assert_eq!((r.id, r.error, r.community.as_slice()), (7, 0, &b"public"[..]));
        assert_eq!(r.binds, vec![(row(IF_HC_IN, &[2]), Value::Uint(u64::MAX - 1))]);
        // Long form of a length, and an arc that needs several bytes.
        let long = [&[0x04, 0x81, 0x80][..], &[b'a'; 128]].concat();
        assert_eq!(take(&mut long.as_slice()).unwrap().1.len(), 128);
        assert_eq!(tlv(TAG_OCTETS, &[b'a'; 128]), long);
        assert_eq!(read_oid(&[0x2b, 0x06, 0x01, 0x04, 0x01, 0xbf, 0x08]).unwrap(), [1, 3, 6, 1, 4, 1, 8072]);
        assert_eq!(oid(&[1, 3, 6, 1, 4, 1, 8072]), [0x06, 0x07, 0x2b, 0x06, 0x01, 0x04, 0x01, 0xbf, 0x08]);
        for v in [0, 127, 128, -1, -129, i64::MAX] {
            assert_eq!(read_int(&int(v)[2..]).unwrap(), v);
        }
    }

    #[test]
    fn broken_replies_are_errors_not_panics() {
        for end in 0..REPLY.len() {
            assert!(decode_response(&REPLY[..end]).is_err());
        }
        for at in 0..REPLY.len() {
            for byte in [0x00, 0x1f, 0x7f, 0x80, 0x84, 0xff] {
                let mut broken = REPLY.to_vec();
                broken[at] = byte;
                let _ = decode_response(&broken);
            }
        }
        assert!(read_oid(&[0x2b, 0x86]).is_err());
        assert!(read_oid(&[0x2b, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f]).is_err());
        assert!(read_oid(&[1; 200]).is_err());
        assert!(take(&mut &[0x30, 0x80, 0x00, 0x00][..]).is_err());
    }

    #[test]
    fn addresses_get_the_default_port() {
        assert_eq!(resolve("192.0.2.1").unwrap().to_string(), "192.0.2.1:161");
        assert_eq!(resolve(" 192.0.2.1:1161 ").unwrap().to_string(), "192.0.2.1:1161");
        assert_eq!(resolve("2001:db8::1").unwrap().to_string(), "[2001:db8::1]:161");
        assert_eq!(resolve("[2001:db8::1]").unwrap().to_string(), "[2001:db8::1]:161");
        assert!(resolve("").is_err());
    }
}
