//! UPnP IGD connector: the "Internet Gateway Device" service many home routers offer on the LAN.
//!
//! `config.host` is either the router's address (`192.168.1.1`, found with SSDP) or the full URL
//! of its device description (`http://192.168.1.1:5000/rootDesc.xml`, no discovery). UPnP has no
//! login, so user and password are not used. Only `Get...` actions are ever called.
//!
//! What gets filled: model, external IP, total bytes received/sent and uptime. Two things to know:
//!
//! * **Uptime** is `NewUptime` from `GetStatusInfo`: how long the *internet connection* has been
//!   up, not how long the router has been powered on. IGD has no router uptime.
//! * **Counters are 32-bit** (`ui4`) on most routers and wrap to zero after 4 GiB, which takes
//!   about 34 s at 1 Gbit/s. They are returned exactly as reported. Whoever turns two readings into
//!   a rate must treat a smaller second value as "unknown" or as one wrap (`new + 2^32 - old`; it
//!   can also be a router restart or reconnect), and poll often enough not to miss whole wraps.
//!
//! Everything the router sends is untrusted: replies are capped in size and time, redirects are not
//! followed, and connections only ever go to the address `config.host` stands for.
use std::io::{ErrorKind, Read};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

use super::{Config, Connector, Status};

/// Largest description or SOAP reply that is read.
const MAX_BODY: u64 = 256 * 1024;
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
const SSDP_WAIT: Duration = Duration::from_secs(3);
const SSDP_GROUP: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(239, 255, 255, 250)), 1900);

const COMMON: &str = "urn:schemas-upnp-org:service:WANCommonInterfaceConfig:1";
/// Services that know the external address and the connection uptime.
const WAN: [&str; 3] = [
    "urn:schemas-upnp-org:service:WANIPConnection:2",
    "urn:schemas-upnp-org:service:WANIPConnection:1",
    "urn:schemas-upnp-org:service:WANPPPConnection:1",
];

pub fn connect(config: &Config) -> Result<Box<dyn Connector>, String> {
    Ok(Box::new(Upnp::new(&config.host, HTTP_TIMEOUT)?))
}

/// The one router this connector talks to: the name the user gave and the addresses behind it,
/// resolved once so that nothing the router says later can move us elsewhere.
#[derive(Clone)]
struct Router {
    name: String,
    ips: Vec<IpAddr>,
}

impl Router {
    fn new(name: &str) -> Result<Router, String> {
        let name = name.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
        let ips: Vec<IpAddr> = match name.parse() {
            Ok(ip) => vec![ip],
            Err(_) => (name.as_str(), 80)
                .to_socket_addrs()
                .map_err(|e| format!("cannot find {name}: {e}"))?
                .map(|a| a.ip())
                .collect(),
        };
        if ips.is_empty() {
            return Err(format!("cannot find {name}"));
        }
        Ok(Router { name, ips })
    }

    fn owns(&self, host: &str) -> bool {
        let host = host.trim_start_matches('[').trim_end_matches(']');
        host.eq_ignore_ascii_case(&self.name) || host.parse().is_ok_and(|ip| self.ips.contains(&ip))
    }
}

/// A plain `http://` URL, split into the parts we check.
#[derive(Clone, Debug, PartialEq)]
struct Url {
    /// `host` or `host:port`, as written.
    authority: String,
    host: String,
    /// Starts with `/`.
    path: String,
}

impl Url {
    /// Anything unusual (other schemes, `user@`, backslashes, spaces, control characters) is refused.
    fn parse(s: &str) -> Option<Url> {
        if s.len() > 2048 || !s.bytes().all(|b| b.is_ascii_graphic()) || s.contains('\\') {
            return None;
        }
        if !s.get(..7)?.eq_ignore_ascii_case("http://") {
            return None;
        }
        let rest = &s[7..];
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        if authority.contains('@') {
            return None;
        }
        let (host, port) = match authority.strip_prefix('[') {
            Some(v6) => {
                let (host, after) = v6.split_once(']')?;
                (host, if after.is_empty() { None } else { Some(after.strip_prefix(':')?) })
            }
            None => match authority.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            },
        };
        if host.is_empty() || port.is_some_and(|p| p.parse::<u16>().is_err()) {
            return None;
        }
        let path = if tail.starts_with('/') { tail.to_string() } else { format!("/{tail}") };
        Some(Url { authority: authority.to_string(), host: host.to_string(), path })
    }

    /// Resolves a `URLBase` or `controlURL` against this URL.
    fn join(&self, reference: &str) -> Option<Url> {
        if reference.contains("://") {
            return Url::parse(reference);
        }
        if reference.starts_with("//") || reference.is_empty() {
            return None;
        }
        let path = if reference.starts_with('/') {
            reference.to_string()
        } else {
            let dir = self.path.split(['?', '#']).next().unwrap_or("/");
            format!("{}{reference}", &dir[..=dir.rfind('/').unwrap_or(0)])
        };
        Url::parse(&format!("http://{}{path}", self.authority))
    }

    fn text(&self) -> String {
        format!("http://{}{}", self.authority, self.path)
    }
}

/// What the device description told us: where to send which question.
#[derive(Clone, Debug, Default)]
struct Endpoints {
    model: Option<String>,
    common: Option<Url>,
    /// Index into [`WAN`] and the control URL.
    wan: Vec<(usize, Url)>,
}

struct Upnp {
    router: Router,
    /// Set when the user gave the description URL; otherwise SSDP finds it.
    location: Option<Url>,
    agent: crate::http::Agent,
    found: Option<Endpoints>,
}

enum Reply {
    Body(String),
    /// The router answered, but not with something usable (SOAP fault, redirect, too big).
    Refused,
}

impl Upnp {
    fn new(host: &str, timeout: Duration) -> Result<Upnp, String> {
        let host = host.trim();
        let (router, location) = if host.contains("://") {
            let url = Url::parse(host).ok_or("the description address must look like http://192.168.1.1:5000/rootDesc.xml")?;
            (Router::new(&url.host)?, Some(url))
        } else if host.parse::<IpAddr>().is_err() && host.contains([':', '/', '@', ' ']) {
            return Err("give the router's address alone, or the full http:// address of its description".into());
        } else if host.is_empty() {
            return Err("router address is missing".into());
        } else {
            (Router::new(host)?, None)
        };
        let ips = router.ips.clone();
        // Whatever URL is requested, the connection goes to the router's own addresses.
        let agent = crate::http::AgentBuilder::new()
            .timeout(timeout)
            // Separate in ureq, and 30 s unless set.
            .timeout_connect(timeout)
            // A fresh connection each time: small routers drop idle ones without saying so.
            .max_idle_connections(0)
            .redirects(0)
            .only(ips)
            .build();
        Ok(Upnp { router, location, agent, found: None })
    }

    fn ensure_found(&mut self) -> Result<Endpoints, String> {
        if let Some(found) = &self.found {
            return Ok(found.clone());
        }
        let location = match &self.location {
            Some(url) => url.clone(),
            None => {
                let ip = *self.router.ips.iter().find(|ip| ip.is_ipv4()).ok_or("discovery needs an IPv4 address; give the description URL instead")?;
                discover(&self.router, &[SSDP_GROUP, SocketAddr::new(ip, 1900)], SSDP_WAIT)?
            }
        };
        let body = match read_reply(self.agent.get(&location.text()).call())? {
            Reply::Body(body) => body,
            Reply::Refused => return Err("the router did not hand out its UPnP description".into()),
        };
        let found = parse_description(&body, &location, &self.router);
        if found.common.is_none() && found.wan.is_empty() {
            return Err("this device offers no UPnP internet gateway service".into());
        }
        self.found = Some(found.clone());
        Ok(found)
    }

    /// Calls one `Get...` action. `service` is always one of our own constants, never router text.
    fn soap(&self, url: &Url, service: &str, action: &str) -> Result<Reply, String> {
        let envelope = format!(
            "<?xml version=\"1.0\"?>\
             <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
             s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
             <s:Body><u:{action} xmlns:u=\"{service}\"></u:{action}></s:Body></s:Envelope>"
        );
        read_reply(
            self.agent
                .post(&url.text())
                .set("Content-Type", "text/xml; charset=\"utf-8\"")
                .set("SOAPAction", &format!("\"{service}#{action}\""))
                .send_string(&envelope),
        )
    }

    fn read_status(&mut self) -> Result<Status, String> {
        let found = self.ensure_found()?;
        let mut status = Status { model: found.model.clone(), ..Status::default() };
        let mut answered = false;
        let mut lost: Option<String> = None;
        // The first failed connection ends the asking, so a silent router costs one timeout, not
        // six. What it had already answered is kept.
        let mut ask = |url: &Url, service: &str, action: &str| -> Option<String> {
            if lost.is_some() {
                return None;
            }
            match self.soap(url, service, action) {
                Ok(Reply::Body(body)) if first(&body, &format!("{action}Response")).is_some() => {
                    answered = true;
                    Some(body)
                }
                Ok(_) => None,
                Err(e) => {
                    lost = Some(e);
                    None
                }
            }
        };

        if let Some(url) = &found.common {
            status.wan_rx_bytes = ask(url, COMMON, "GetTotalBytesReceived").and_then(|b| number(&b, "NewTotalBytesReceived"));
            status.wan_tx_bytes = ask(url, COMMON, "GetTotalBytesSent").and_then(|b| number(&b, "NewTotalBytesSent"));
        }
        // Routers often list both an IP and a PPP service with only one in use: take the first
        // that has an address, and the uptime from that same one.
        for (kind, url) in &found.wan {
            let ip = ask(url, WAN[*kind], "GetExternalIPAddress")
                .and_then(|b| field(&b, "NewExternalIPAddress"))
                .and_then(|s| s.parse::<IpAddr>().ok())
                .filter(|ip| !ip.is_unspecified());
            if ip.is_none() && found.wan.len() > 1 {
                continue;
            }
            status.wan_ip = ip.map(|ip| ip.to_string());
            status.uptime_s = ask(url, WAN[*kind], "GetStatusInfo").and_then(|b| number(&b, "NewUptime"));
            break;
        }
        if !answered {
            return Err(lost.unwrap_or_else(|| "the router answered none of the UPnP requests".into()));
        }
        if lost.is_some() {
            // Look the router up again next time.
            self.found = None;
        }
        Ok(status)
    }
}

impl Connector for Upnp {
    fn poll(&mut self) -> Result<Status, String> {
        let result = self.read_status();
        if result.is_err() {
            // The control port can change when the router restarts: look again next time.
            self.found = None;
        }
        result
    }
}

/// `Err` means the router could not be reached; anything it did answer is a [`Reply`].
fn read_reply(result: Result<crate::http::Response, crate::http::Error>) -> Result<Reply, String> {
    let response = match result {
        Ok(r) if r.status() == 200 => r,
        Ok(_) | Err(crate::http::Error::Status(..)) => return Ok(Reply::Refused),
        Err(e) => return Err(format!("cannot reach the router: {e}")),
    };
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_BODY + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("the router's reply broke off: {e}"))?;
    if bytes.len() as u64 > MAX_BODY {
        return Ok(Reply::Refused);
    }
    Ok(Reply::Body(String::from_utf8_lossy(&bytes).into_owned()))
}

/// Asks for internet gateways over SSDP and returns the description URL the router itself sent.
/// Answers from other devices, or pointing to another host, are ignored.
fn discover(router: &Router, targets: &[SocketAddr], wait: Duration) -> Result<Url, String> {
    let fail = |e: std::io::Error| format!("UPnP discovery failed: {e}");
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(fail)?;
    let mut sent = Err(std::io::Error::other("nothing to send to"));
    for target in targets {
        for version in [1, 2] {
            let search = format!(
                "M-SEARCH * HTTP/1.1\r\nHOST: {target}\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\n\
                 ST: urn:schemas-upnp-org:device:InternetGatewayDevice:{version}\r\n\r\n"
            );
            let result = socket.send_to(search.as_bytes(), target).map(|_| ());
            // One working route is enough.
            if sent.is_err() {
                sent = result;
            }
        }
    }
    sent.map_err(fail)?;

    let deadline = Instant::now() + wait;
    let mut buf = [0u8; 2048];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        socket.set_read_timeout(Some(left)).map_err(fail)?;
        let (len, from) = match socket.recv_from(&mut buf) {
            Ok(received) => received,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break,
            // Windows reports a closed port or an oversized datagram here; others may still answer.
            Err(_) => continue,
        };
        if !router.ips.contains(&from.ip()) {
            continue;
        }
        let reply = String::from_utf8_lossy(&buf[..len]);
        let location = reply
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(name, _)| name.trim().eq_ignore_ascii_case("location"))
            .and_then(|(_, value)| Url::parse(value.trim()));
        if let Some(url) = location.filter(|u| router.owns(&u.host)) {
            return Ok(url);
        }
    }
    Err("no UPnP answer from the router (is UPnP switched on?); you can also give the description URL".into())
}

fn parse_description(xml: &str, location: &Url, router: &Router) -> Endpoints {
    let base = first(xml, "URLBase")
        .and_then(|s| Url::parse(&unescape(s.trim())))
        .filter(|u| router.owns(&u.host))
        .unwrap_or_else(|| location.clone());
    let mut found = Endpoints {
        model: field(xml, "modelName")
            .map(|s| s.chars().filter(|c| !c.is_control()).take(64).collect::<String>())
            .filter(|s| !s.is_empty()),
        ..Endpoints::default()
    };
    for service in elements(xml, "service") {
        let Some(kind) = field(service, "serviceType") else { continue };
        let Some(url) = field(service, "controlURL").and_then(|r| base.join(&r)).filter(|u| router.owns(&u.host)) else {
            continue;
        };
        if kind == COMMON {
            found.common.get_or_insert(url);
        } else if let Some(i) = WAN.iter().position(|w| *w == kind) {
            // A handful is plenty; a description listing thousands must not mean thousands of calls.
            if found.wan.len() < 4 {
                found.wan.push((i, url));
            }
        }
    }
    found
}

/// Contents of every element with this local name (namespace prefixes are ignored), in one pass.
/// Just enough XML for UPnP: no DTDs, no custom entities.
fn elements<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let mut found = Vec::new();
    let mut open = Vec::new();
    let mut at = 0;
    while let Some(start) = xml[at..].find('<').map(|i| at + i) {
        let rest = &xml[start..];
        // Comments and CDATA may hold `<`, so they are skipped whole.
        let skip = [("<!--", "-->"), ("<![CDATA[", "]]>")].into_iter().find(|(from, _)| rest.starts_with(from));
        let until = skip.map_or(">", |(_, to)| to);
        let Some(end) = rest.find(until).map(|i| start + i + until.len()) else { break };
        at = end;
        if skip.is_some() {
            continue;
        }
        let tag = &xml[start + 1..end - 1];
        let (closing, tag) = match tag.strip_prefix('/') {
            Some(t) => (true, t),
            None => (false, tag),
        };
        let full = tag.split(|c: char| c.is_ascii_whitespace() || c == '/').next().unwrap_or("");
        if full.rsplit(':').next() != Some(name) {
            continue;
        }
        if closing {
            if let Some(from) = open.pop() {
                found.push(&xml[from..start]);
            }
        } else if !tag.ends_with('/') {
            open.push(end);
        }
    }
    found
}

fn first<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    // A self-closing response element (`<u:GetStatusInfoResponse/>`) holds no values: not found.
    elements(xml, name).into_iter().next()
}

/// The text of the first such element; `None` when absent, empty or not plain text.
fn field(xml: &str, name: &str) -> Option<String> {
    let inner = first(xml, name)?.trim();
    (!inner.is_empty() && !inner.contains('<')).then(|| unescape(inner))
}

fn number(xml: &str, name: &str) -> Option<u64> {
    field(xml, name)?.parse().ok()
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// Answers each request with `(status line, extra headers, body)` chosen by its path and SOAP action.
    type Handler = dyn Fn(&str, &str) -> (&'static str, String, String) + Send + Sync;

    struct Fake {
        base: String,
        seen: Arc<Mutex<Vec<String>>>,
    }

    fn fake(handler: Box<Handler>) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut line, mut path, mut action, mut length) = (String::new(), String::new(), String::new(), 0);
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if path.is_empty() {
                        path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                    } else if let Some(value) = lower.strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap_or(0);
                    } else if lower.starts_with("soapaction:") {
                        action = line.trim().trim_end_matches('"').rsplit('#').next().unwrap_or("").to_string();
                    }
                }
                let mut body = vec![0; length];
                let _ = reader.read_exact(&mut body);
                log.lock().unwrap().push(format!("{path} {action}"));
                let (status, headers, body) = handler(&path, &action);
                if status.is_empty() {
                    continue; // hang up without a reply
                }
                let _ = write!(stream, "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        Fake { base, seen }
    }

    fn ok(body: String) -> (&'static str, String, String) {
        ("200 OK", String::new(), body)
    }

    fn service(kind: &str, control: &str) -> String {
        format!("<service><serviceType>urn:schemas-upnp-org:service:{kind}</serviceType><controlURL>{control}</controlURL></service>")
    }

    fn description(services: &str) -> String {
        format!(
            "<?xml version=\"1.0\"?><!-- <service> in a comment -->\
             <root xmlns=\"urn:schemas-upnp-org:device-1-0\"><device>\
             <modelName>Example &amp; Co GW1</modelName><serviceList>{services}</serviceList></device></root>"
        )
    }

    fn usual_services() -> String {
        service("WANCommonInterfaceConfig:1", "/ctl/common") + &service("WANIPConnection:1", "ctl/ip")
    }

    fn answer(action: &str, values: &[(&str, &str)]) -> (&'static str, String, String) {
        let values: String = values.iter().map(|(k, v)| format!("<{k}>{v}</{k}>")).collect();
        ok(format!(
            "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body>\
             <u:{action}Response xmlns:u=\"urn:x\">{values}</u:{action}Response></s:Body></s:Envelope>"
        ))
    }

    fn soap_answer(action: &str) -> (&'static str, String, String) {
        match action {
            "GetTotalBytesReceived" => answer(action, &[("NewTotalBytesReceived", "4000000000")]),
            "GetTotalBytesSent" => answer(action, &[("NewTotalBytesSent", "0")]),
            "GetExternalIPAddress" => answer(action, &[("NewExternalIPAddress", "203.0.113.7")]),
            "GetStatusInfo" => answer(action, &[("NewConnectionStatus", "Connected"), ("NewUptime", "86400")]),
            _ => ("500 Internal Server Error", String::new(), "<s:Fault/>".into()),
        }
    }

    fn open(url: &str) -> Upnp {
        Upnp::new(url, Duration::from_secs(2)).unwrap()
    }

    #[test]
    fn reads_what_the_router_reports() {
        let router = fake(Box::new(|path, action| match path {
            "/igd/desc.xml" => ok(description(&usual_services())),
            _ => soap_answer(action),
        }));
        let status = open(&format!("{}/igd/desc.xml", router.base)).poll().unwrap();
        assert_eq!(
            status,
            Status {
                model: Some("Example & Co GW1".into()),
                uptime_s: Some(86400),
                wan_ip: Some("203.0.113.7".into()),
                wan_rx_bytes: Some(4_000_000_000),
                wan_tx_bytes: Some(0),
                ..Status::default()
            }
        );
        let seen = router.seen.lock().unwrap();
        // `ctl/ip` is relative to the description's folder.
        assert!(seen.contains(&"/igd/ctl/ip GetExternalIPAddress".to_string()), "{seen:?}");
        assert!(seen.contains(&"/ctl/common GetTotalBytesSent".to_string()), "{seen:?}");
    }

    #[test]
    fn a_router_that_is_off_at_the_start_is_found_later() {
        let ready = std::sync::atomic::AtomicBool::new(false);
        let router = fake(Box::new(move |path, action| match path {
            "/desc.xml" if !ready.swap(true, std::sync::atomic::Ordering::Relaxed) => ("503 Not Ready", String::new(), String::new()),
            "/desc.xml" => ok(description(&usual_services())),
            _ => soap_answer(action),
        }));
        let config = Config { host: format!("{}/desc.xml", router.base), ..Config::default() };
        let mut upnp = connect(&config).unwrap();
        assert!(router.seen.lock().unwrap().is_empty(), "connecting asks nothing yet");
        assert!(upnp.poll().is_err());
        assert_eq!(upnp.poll().unwrap().wan_rx_bytes, Some(4_000_000_000));
    }

    #[test]
    fn a_fault_or_bad_value_leaves_only_that_field_empty() {
        let router = fake(Box::new(|path, action| match (path, action) {
            ("/d.xml", _) => ok(description(&usual_services())),
            (_, "GetTotalBytesReceived") => answer(action, &[("NewTotalBytesReceived", "-12")]),
            (_, "GetStatusInfo") => ("500 Internal Server Error", String::new(), "<s:Fault/>".into()),
            (_, "GetExternalIPAddress") => answer(action, &[("NewExternalIPAddress", "0.0.0.0")]),
            _ => soap_answer(action),
        }));
        let status = open(&format!("{}/d.xml", router.base)).poll().unwrap();
        assert_eq!((status.wan_rx_bytes, status.wan_tx_bytes), (None, Some(0)));
        assert_eq!((status.wan_ip, status.uptime_s), (None, None));
    }

    #[test]
    fn takes_the_connection_that_has_an_address() {
        let router = fake(Box::new(|path, action| match (path, action) {
            ("/d.xml", _) => ok(description(&(service("WANIPConnection:1", "/ip") + &service("WANPPPConnection:1", "/ppp")))),
            ("/ip", "GetExternalIPAddress") => answer(action, &[("NewExternalIPAddress", "")]),
            _ => soap_answer(action),
        }));
        let status = open(&format!("{}/d.xml", router.base)).poll().unwrap();
        assert_eq!(status.wan_ip.as_deref(), Some("203.0.113.7"));
        assert_eq!(status.wan_rx_bytes, None);
        assert!(router.seen.lock().unwrap().contains(&"/ppp GetStatusInfo".to_string()));
    }

    #[test]
    fn a_dropped_connection_keeps_what_was_already_read() {
        let router = fake(Box::new(|path, action| match (path, action) {
            ("/d.xml", _) => ok(description(&usual_services())),
            (_, "GetStatusInfo") => ("", String::new(), String::new()),
            _ => soap_answer(action),
        }));
        let mut upnp = open(&format!("{}/d.xml", router.base));
        let status = upnp.poll().unwrap();
        assert_eq!(status.wan_rx_bytes, Some(4_000_000_000));
        assert_eq!(status.wan_ip.as_deref(), Some("203.0.113.7"));
        assert_eq!(status.uptime_s, None);
        // The next poll reads the description again.
        upnp.poll().unwrap();
        assert_eq!(router.seen.lock().unwrap().iter().filter(|s| s.starts_with("/d.xml")).count(), 2);
    }

    #[test]
    fn errors_when_nothing_answers() {
        let router = fake(Box::new(|path, _| match path {
            "/d.xml" => ok(description(&usual_services())),
            _ => ("500 Internal Server Error", String::new(), String::new()),
        }));
        assert!(open(&format!("{}/d.xml", router.base)).poll().is_err());
    }

    #[test]
    fn redirects_and_oversized_replies_are_refused() {
        let router = fake(Box::new(|path, _| match path {
            "/moved" => ("302 Found", "Location: /d.xml\r\n".into(), String::new()),
            "/huge" => ok(description(&usual_services()) + &" ".repeat(MAX_BODY as usize)),
            "/empty" => ok(description("")),
            "/junk" => ok("<service><serviceType><<<".into()),
            _ => ok(description(&usual_services())),
        }));
        for path in ["/moved", "/huge", "/empty", "/junk"] {
            assert!(open(&format!("{}{path}", router.base)).poll().is_err(), "{path}");
        }
        assert!(!router.seen.lock().unwrap().iter().any(|s| s.starts_with("/d.xml")));
    }

    #[test]
    fn a_silent_router_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/d.xml", listener.local_addr().unwrap());
        let started = Instant::now();
        assert!(Upnp::new(&url, Duration::from_millis(300)).unwrap().poll().is_err());
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn only_urls_on_the_router_are_used() {
        let router = Router::new("192.0.2.1").unwrap();
        let at = Url::parse("http://192.0.2.1:5000/igd/desc.xml").unwrap();
        for control in ["http://198.51.100.9/ctl", "http://192.0.2.1@198.51.100.9/ctl", "//198.51.100.9/ctl", "https://192.0.2.1/ctl", "/a b"] {
            let found = parse_description(&description(&service("WANIPConnection:1", control)), &at, &router);
            assert!(found.wan.is_empty(), "{control}");
        }
        // A base on another host is ignored; another port on the router is fine.
        let xml = format!("<URLBase>http://198.51.100.9/</URLBase>{}", service("WANIPConnection:1", "/ctl"));
        assert_eq!(parse_description(&xml, &at, &router).wan[0].1.text(), "http://192.0.2.1:5000/ctl");
        let xml = format!("<URLBase>http://192.0.2.1:49000/x/</URLBase>{}", service("WANIPConnection:1", "ctl"));
        assert_eq!(parse_description(&xml, &at, &router).wan[0].1.text(), "http://192.0.2.1:49000/x/ctl");
    }

    #[test]
    fn address_forms() {
        for bad in ["", "192.0.2.1:5000", "192.0.2.1/desc.xml", "https://192.0.2.1/d.xml", "http://user@192.0.2.1/d.xml"] {
            assert!(Upnp::new(bad, HTTP_TIMEOUT).is_err(), "{bad}");
        }
        assert!(open("192.0.2.1").location.is_none());
        assert!(open("2001:db8::1").location.is_none());
        assert_eq!(open("http://[2001:db8::1]:5000/d.xml").router.ips, ["2001:db8::1".parse::<IpAddr>().unwrap()]);
    }

    /// A UDP "router" on 127.0.0.1 that answers one search with the given LOCATION lines.
    fn ssdp(locations: &'static [&'static str]) -> SocketAddr {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = socket.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut buf = [0; 2048];
            let Ok((len, from)) = socket.recv_from(&mut buf) else { return };
            assert!(buf[..len].starts_with(b"M-SEARCH * HTTP/1.1\r\n"));
            for location in locations {
                let reply = format!("HTTP/1.1 200 OK\r\nLocation: {location}\r\n\r\n");
                let _ = socket.send_to(reply.as_bytes(), from);
            }
        });
        addr
    }

    #[test]
    fn discovery_takes_only_the_routers_own_answer() {
        let router = Router::new("127.0.0.1").unwrap();
        let server = ssdp(&["http://198.51.100.9/evil.xml", "http://127.0.0.1:5000/rootDesc.xml"]);
        let url = discover(&router, &[server], Duration::from_secs(2)).unwrap();
        assert_eq!(url.text(), "http://127.0.0.1:5000/rootDesc.xml");

        // The sender is not the router we were asked about.
        let other = Router::new("192.0.2.1").unwrap();
        let server = ssdp(&["http://192.0.2.1/rootDesc.xml"]);
        assert!(discover(&other, &[server], Duration::from_millis(300)).is_err());
    }
}
