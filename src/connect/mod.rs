//! Read-only connectors for routers that are not OpenWrt. No window code here.
//!
//! Each kind of router lives in its own file and implements [`Connector`]. A value the router
//! does not report stays `None`: it must never be shown as a real zero.
//! Try one against a real router with `--probe <kind> <address> [--user name]`,
//! password in `RUSTYLAB_ROUTER_PASS`.
native! {
    pub mod detect;
    pub mod huawei;
    pub mod huawei_ont;
    pub mod snmp;
    pub mod tplink;
    pub mod upnp;
}
// the agent has no window to poll for
#[cfg(feature = "gui")]
pub mod worker;

#[derive(Clone, Default)]
pub struct Config {
    /// Address of the router, e.g. `192.168.1.1`.
    pub host: String,
    pub user: String,
    pub password: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Upnp,
    TpLink,
    Huawei,
    HuaweiOnt,
    Snmp,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Upnp, Kind::TpLink, Kind::Huawei, Kind::HuaweiOnt, Kind::Snmp];

    pub fn id(self) -> &'static str {
        match self {
            Kind::Upnp => "upnp",
            Kind::TpLink => "tplink",
            Kind::Huawei => "huawei",
            Kind::HuaweiOnt => "huawei-ont",
            Kind::Snmp => "snmp",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.id() == s)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Client {
    pub name: String,
    pub ip: String,
    pub mac: String,
    pub rx_bytes: Option<u64>,
    pub tx_bytes: Option<u64>,
    /// How it is connected, e.g. `Wi-Fi SSID1` or `LAN2`; empty when the router does not say.
    pub link: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub model: Option<String>,
    pub uptime_s: Option<u64>,
    pub load1: Option<f32>,
    pub mem_total: Option<u64>,
    pub mem_free: Option<u64>,
    pub wan_ip: Option<String>,
    /// Byte counters since the router chose to start counting; rates come from two readings.
    pub wan_rx_bytes: Option<u64>,
    pub wan_tx_bytes: Option<u64>,
    /// `None` when the router cannot list its clients.
    pub clients: Option<Vec<Client>>,
    /// Whatever else this kind of router tells: (label to translate, value).
    pub extra: Vec<(&'static str, String)>,
}

pub trait Connector: Send {
    /// Reads the current state. Must not change anything on the router.
    fn poll(&mut self) -> Result<Status, String>;
}

native! {
/// Checks the settings only. The router is first asked, and signed in to, by `poll`, so a router
/// that is off at the start is found later.
pub fn connect(kind: Kind, config: &Config) -> Result<Box<dyn Connector>, String> {
    match kind {
        Kind::Upnp => upnp::connect(config),
        Kind::TpLink => tplink::connect(config),
        Kind::Huawei => huawei::connect(config),
        Kind::HuaweiOnt => huawei_ont::connect(config),
        Kind::Snmp => snmp::connect(config),
    }
}

/// The bare `host[:port]` of what the user typed.
pub fn host_of(address: &str) -> Result<String, String> {
    let host = address.trim();
    let host = host.strip_prefix("http://").unwrap_or(host).trim_end_matches('/');
    if host.is_empty() || host.contains(|c: char| c.is_whitespace() || "/\\@?#".contains(c)) {
        return Err("the router address is not valid".into());
    }
    Ok(host.into())
}

/// `--probe <kind> <address>`: connect, read once and print what the router reported.
pub fn probe(args: &[String]) -> Result<String, String> {
    let at = args.iter().position(|a| a == "--probe").ok_or("no --probe")?;
    let kinds = Kind::ALL.map(Kind::id).join(", ");
    // `auto` only finds out what answers; it sends no password
    if args.get(at + 1).is_some_and(|k| k == "auto") {
        let host = args.get(at + 2).ok_or("router address is missing")?;
        return detect::detect(host).map(|found| format!("{found:?}"));
    }
    let kind = args.get(at + 1).and_then(|s| Kind::parse(s)).ok_or(format!("router kind must be one of: {kinds}"))?;
    let host = args.get(at + 2).ok_or("router address is missing")?.clone();
    let user = args.iter().position(|a| a == "--user").and_then(|i| args.get(i + 1)).cloned().unwrap_or_default();
    let password = std::env::var("RUSTYLAB_ROUTER_PASS").unwrap_or_default();
    let status = connect(kind, &Config { host, user, password })?.poll()?;
    Ok(format!("{status:#?}"))
}

} // native

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::{Arc, Mutex};

    /// A stand-in web server: `answer(method, path, body)` gives status, extra headers and
    /// body. Returns its address and the requests it saw.
    pub(crate) fn serve(answer: fn(&str, &str, &str) -> (u16, &'static str, String)) -> (String, Arc<Mutex<Vec<String>>>) {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let host = server.local_addr().unwrap().to_string();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in server.incoming().flatten() {
                let mut reader = BufReader::new(stream);
                let (mut first, mut length) = (String::new(), 0);
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0; length];
                let _ = reader.read_exact(&mut body);
                let mut words = first.split_whitespace();
                let (method, path) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
                log.lock().unwrap().push(format!("{method} {path}"));
                let (status, headers, text) = answer(method, path, &String::from_utf8_lossy(&body));
                let _ = write!(reader.get_mut(), "HTTP/1.1 {status} X\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
            }
        });
        (host, seen)
    }

    #[test]
    fn kinds_round_trip() {
        for k in Kind::ALL {
            assert_eq!(Kind::parse(k.id()), Some(k));
        }
        assert_eq!(Kind::parse("other"), None);
    }
}
