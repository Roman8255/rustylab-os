//! Huawei fibre units (EchoLife HG / EG ONTs), read through their own web pages.
//!
//! The login follows the sign-in page of an HG8245W5. The data pages are JavaScript whose
//! layout differs between firmware versions, so fields are found by the parameter names the
//! page itself declares; what cannot be found stays unknown. Tried on one HG8245W5; for other
//! firmware the log names what each page contained (never any value).
//!
//! The router locks the account after three wrong passwords, so a refused one is remembered
//! and never tried again. The only POSTs log in or ask for data; no setting is written.

use std::collections::HashMap;
use std::io::Read;
use std::time::Duration;

use base64::Engine;

use super::{Client, Config, Connector, Status};

const MAX_BODY: u64 = 1 << 20;
const DEVICES: &str = "/html/bbsp/common/GetLanUserDevInfo.asp";
/// Where the internet connection is listed; the place differs between firmware versions.
const WAN: [&str; 3] = ["/html/bbsp/common/wan_list.asp", "/html/bbsp/common/getwanlist.asp", "/html/bbsp/common/wan_list_info.asp"];
const TRAFFIC: &str = "/html/bbsp/waninfo/waninfo.asp";
const OPTICS: &str = "/html/amp/opticinfo/opticinfo.asp";
/// Only read for the log: its links say which pages this firmware has.
const MENU: &str = "/index.asp";
const DEVICE: &str = "/html/ssmp/deviceinfo/deviceinfo.asp";
const START_COOKIE: &str = "Cookie=body:Language:english:id=-1";

pub fn connect(config: &Config) -> Result<Box<dyn Connector>, String> {
    Ok(Box::new(Ont::new(config)?))
}

/// Whose byte counters are shown. The two count from different numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    Internet,
    FibrePort,
}

/// The counters of the source used before. Failed readings of it stay unknown instead of
/// borrowing the other one's numbers; after three in a row the source is chosen anew.
#[derive(Default)]
struct Counters {
    source: Option<Source>,
    missed: u32,
}

type Bytes = (Option<u64>, Option<u64>);

impl Counters {
    fn pick(&mut self, internet: Bytes, port: Bytes) -> Bytes {
        let complete = |b: Bytes| b.0.is_some() && b.1.is_some();
        // some firmware lists the connection but never counts it
        let counts = complete(internet) && internet != (Some(0), Some(0));
        let source = *self.source.get_or_insert(match () {
            _ if counts => Source::Internet,
            _ if port != (None, None) => Source::FibrePort,
            _ => return (None, None),
        });
        let found = match source {
            Source::Internet if complete(internet) => internet,
            Source::Internet => (None, None),
            Source::FibrePort => port,
        };
        self.missed = if found == (None, None) { self.missed + 1 } else { 0 };
        if self.missed >= 3 {
            *self = Counters::default();
        }
        found
    }
}

struct Ont {
    agent: crate::http::Agent,
    base: String,
    user: String,
    password: String,
    session: Option<String>,
    refused: Option<String>,
    model: Option<String>,
    logged: Vec<&'static str>,
    /// The counters of the reading before, to tell the log once how they move.
    before: Option<Bytes>,
    counters: Counters,
}

impl Ont {
    fn new(config: &Config) -> Result<Self, String> {
        let host = super::host_of(&config.host)?;
        if config.password.is_empty() {
            return Err("the router wants a login (set a user and password)".into());
        }
        // Redirects are not followed, so the login never travels to another address.
        let agent = crate::http::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(8)).build();
        let user = if config.user.is_empty() { "root".into() } else { config.user.clone() };
        Ok(Ont { agent, base: format!("http://{host}"), user, password: config.password.clone(), session: None, refused: None, model: None, logged: Vec::new(), before: None, counters: Counters::default() })
    }

    fn request(&self, method: &str, path: &str, cookie: &str, form: &[(&str, &str)]) -> Result<(u16, Vec<String>, String), String> {
        let req = self.agent.request(method, &format!("{}{path}", self.base)).set("Cookie", cookie);
        let result = match method {
            "POST" => req.send_form(form),
            _ => req.call(),
        };
        let response = match result {
            Ok(r) | Err(crate::http::Error::Status(_, r)) => r,
            Err(e) => return Err(format!("cannot reach the router: {e}")),
        };
        let status = response.status();
        let cookies = response.all("Set-Cookie").iter().map(|c| c.to_string()).collect();
        let mut bytes = Vec::new();
        response.into_reader().take(MAX_BODY).read_to_end(&mut bytes).map_err(|e| format!("cannot read the answer: {e}"))?;
        let text = String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').to_string();
        Ok((status, cookies, text))
    }

    fn login(&mut self) -> Result<(), String> {
        if let Some(why) = &self.refused {
            return Err(why.clone());
        }
        let (_, _, page) = self.request("GET", "/", START_COOKIE, &[])?;
        if !is_login_page(&page) {
            return Err("this is not the sign-in page of a Huawei fibre unit".into());
        }
        self.model = variable(&page, "ProductName");
        if variable(&page, "LockLeftTime").and_then(|s| s.parse::<i64>().ok()).is_some_and(|s| s > 0) {
            return Err("the router has locked sign-in for a while after wrong passwords".into());
        }
        let (status, _, token) = self.request("POST", "/asp/GetRandCount.asp", START_COOKIE, &[])?;
        let token = token.trim();
        if status != 200 || token.len() < 16 || !token.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err("the router did not give a sign-in token".into());
        }
        let password = base64::engine::general_purpose::STANDARD.encode(&self.password);
        let form = [("UserName", self.user.as_str()), ("PassWord", &password), ("Language", "english"), ("x.X_HW_Token", token)];
        let (_, cookies, _) = self.request("POST", "/login.cgi", START_COOKIE, &form)?;
        match cookies.iter().filter_map(|c| c.split(';').next()).find(|c| c.contains("sid=")) {
            Some(c) => {
                self.session = Some(c.to_string());
                Ok(())
            }
            None => {
                let why = "the router refused the sign-in (check user and password, and close its web page if it is open)".to_string();
                self.refused = Some(why.clone());
                Err(why)
            }
        }
    }

    /// A data page of the open session. `Ok(None)`: the router does not give this page.
    fn page(&mut self, method: &str, path: &'static str) -> Result<Option<String>, Expired> {
        let cookie = self.session.clone().ok_or(Expired::Gone)?;
        let (status, _, text) = self.request(method, path, &cookie, &[]).map_err(Expired::Other)?;
        if status == 403 || text.contains("Waiting...") || is_login_page(&text) {
            return Err(Expired::Gone);
        }
        if !self.logged.contains(&path) {
            self.logged.push(path);
            eprintln!("huawei-ont {path}: HTTP {status}, {}", shape(&text));
        }
        Ok((status == 200).then_some(text))
    }

    fn read(&mut self) -> Result<Status, Expired> {
        if !self.logged.contains(&MENU) {
            let _ = self.page("GET", MENU);
        }
        let devices = self.page("POST", DEVICES)?;
        // one page declares the records and another fills them, so they are read together
        let mut wan = String::new();
        for path in WAN {
            wan.push_str(&self.page("GET", path).unwrap_or(None).unwrap_or_default());
            wan.push('\n');
        }
        let info = self.page("GET", DEVICE).unwrap_or(None).unwrap_or_default();
        let traffic = self.page("GET", TRAFFIC).unwrap_or(None).unwrap_or_default();
        let optics = self.page("GET", OPTICS).unwrap_or(None).unwrap_or_default();
        let device = records(&info, "stDeviceInfo").into_iter().next().unwrap_or_default();
        let field = |r: &HashMap<String, String>, k: &str| r.get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty() && v != "--");
        let mut extra = Vec::new();
        for (label, value) in [("Software version", field(&device, "softwareversion")), ("Hardware version", field(&device, "hardwareversion")), ("Processor", variable(&info, "cpuUsed")), ("Memory used", variable(&info, "memUsed"))] {
            extra.extend(value.filter(|v| !v.is_empty()).map(|v| (label, v)));
        }
        if let Some(o) = records(&optics, "stOpticInfo").first() {
            for (label, key, unit) in [("Optical signal received", "revopticpower", "dBm"), ("Optical signal sent", "transopticpower", "dBm"), ("Optics temperature", "temperature", "°C")] {
                extra.extend(field(o, key).map(|v| (label, format!("{v} {unit}"))));
            }
        }
        wan.push_str(&traffic);
        let wan_ip_found = wan_ip(&wan);
        // the internet connection's own counters, else those of the fibre port
        let (wan_rx_bytes, wan_tx_bytes) = self.counters.pick(counters(&traffic, "WanEthStats"), counters(&optics, "stStats"));
        let status = Status {
            model: self.model.clone().or_else(|| field(&device, "modelname")),
            uptime_s: ["dev_uptime", "uptime"].iter().find_map(|n| variable(&info, n)?.parse().ok()).filter(|s| *s > 0),
            wan_ip: wan_ip_found,
            wan_rx_bytes,
            wan_tx_bytes,
            clients: devices.as_deref().and_then(clients),
            extra,
            ..Default::default()
        };
        if !self.logged.contains(&"summary") {
            self.logged.push("summary");
            eprintln!("huawei-ont found: uptime={} wan_ip={} counters={} clients={:?} extra={:?}", status.uptime_s.is_some(), status.wan_ip.is_some(), status.wan_rx_bytes.is_some(), status.clients.as_ref().map(Vec::len), status.extra.iter().map(|(l, _)| *l).collect::<Vec<_>>());
        }
        let now = (status.wan_rx_bytes, status.wan_tx_bytes);
        if let Some(before) = self.before.filter(|_| !self.logged.contains(&"counters")) {
            self.logged.push("counters");
            let how = |a: Option<u64>, b: Option<u64>| a.zip(b).map(|(a, b)| b.cmp(&a));
            eprintln!("huawei-ont counters between two readings: received {:?}, sent {:?}", how(before.0, now.0), how(before.1, now.1));
        }
        self.before = Some(now);
        if status.clients.is_none() && status.wan_ip.is_none() && status.extra.is_empty() {
            return Err(Expired::Other("signed in, but the pages of this firmware were not understood (see the log)".into()));
        }
        Ok(status)
    }
}

/// (received, sent) bytes added up over the internet connections, when the page has them.
fn counters(page: &str, name: &str) -> Bytes {
    let records = records(page, name);
    let sum = |words: [&str; 2]| {
        let values: Option<Vec<u64>> = records.iter().map(|r| r.iter().find(|(k, _)| words.iter().all(|w| k.contains(w)))?.1.parse().ok()).collect();
        values.filter(|v| !v.is_empty()).map(|v| v.iter().sum())
    };
    (sum(["byte", "rece"]), sum(["byte", "sent"]))
}

enum Expired {
    /// The session is over; sign in again.
    Gone,
    Other(String),
}

impl Connector for Ont {
    fn poll(&mut self) -> Result<Status, String> {
        for _ in 0..2 {
            if self.session.is_none() {
                self.login()?;
            }
            match self.read() {
                Ok(s) => return Ok(s),
                Err(Expired::Gone) => self.session = None,
                Err(Expired::Other(e)) => return Err(e),
            }
        }
        Err("the router ends the session right away (is its web page open elsewhere?)".into())
    }
}

impl Drop for Ont {
    /// The unit allows one signed-in user, so give the place back.
    fn drop(&mut self) {
        if let Some(cookie) = self.session.take() {
            let _ = self.request("GET", "/logout.cgi", &cookie, &[]);
        }
    }
}

pub(super) fn is_login_page(page: &str) -> bool {
    page.contains("/asp/GetRandCount.asp") && page.contains("login.cgi")
}

/// The value of `var name = '…'` (or without `var`, with double quotes, or a bare number).
fn variable(page: &str, name: &str) -> Option<String> {
    page.match_indices(name).find_map(|(at, _)| {
        if page[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
            return None;
        }
        let rest = page[at + name.len()..].trim_start().strip_prefix('=')?.trim_start();
        match rest.chars().next()? {
            quote @ ('\'' | '"') => rest[1..].split_once(quote).map(|(v, _)| unescape(v)),
            c if c.is_ascii_digit() => Some(rest.chars().take_while(char::is_ascii_digit).collect()),
            _ => None,
        }
    })
}

/// Turns `\x2e` and `\'` back into characters.
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                out.extend(u8::from_str_radix(&hex, 16).ok().map(char::from));
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// The arguments of one call, starting right after its `(`. Quoted text may hold `,` and `)`.
fn arguments(s: &str) -> Vec<String> {
    let (mut out, mut arg, mut quote, mut escaped) = (Vec::new(), String::new(), None, false);
    for c in s.chars() {
        match quote {
            Some(q) => {
                if !escaped && c == q {
                    quote = None;
                } else {
                    escaped = !escaped && c == '\\';
                    arg.push(c);
                }
            }
            None => match c {
                '"' | '\'' => quote = Some(c),
                ',' | ')' => {
                    out.push(unescape(arg.trim()));
                    arg.clear();
                    if c == ')' {
                        break;
                    }
                }
                _ => arg.push(c),
            },
        }
    }
    out
}

/// Every `new Name(…)` of the page, as maps from the parameter name (lower case) declared by
/// `function Name(…)` to the value.
fn records(page: &str, name: &str) -> Vec<HashMap<String, String>> {
    let Some(params) = page.split_once(&format!("function {name}(")).and_then(|(_, rest)| rest.split_once(')')) else {
        return Vec::new();
    };
    let params: Vec<String> = params.0.split(',').map(|p| p.trim().to_lowercase()).collect();
    page.split(&format!("new {name}(")).skip(1).map(|call| params.iter().cloned().zip(arguments(call)).collect()).collect()
}

fn clients(page: &str) -> Option<Vec<Client>> {
    let records = records(page, "USERDevice");
    if records.is_empty() {
        return None;
    }
    let mut out: Vec<Client> = Vec::new();
    for r in records {
        let get = |k: &str| r.get(k).filter(|v| *v != "--").cloned().unwrap_or_default();
        let mac = get("macaddr");
        let online = r.get("devstatus").is_none_or(|s| s.eq_ignore_ascii_case("online"));
        if mac.is_empty() || !online || out.iter().any(|c| c.mac.eq_ignore_ascii_case(&mac)) {
            continue;
        }
        let port = get("port");
        let link = if get("porttype").eq_ignore_ascii_case("wifi") { format!("Wi-Fi {port}").trim().to_string() } else { port };
        out.push(Client { name: get("hostname"), ip: get("ipaddr"), mac, rx_bytes: None, tx_bytes: None, link });
    }
    Some(out)
}

/// Names of the functions a page declares that are about the internet connection.
fn wan_records(page: &str) -> Vec<&str> {
    let mut names: Vec<&str> = page
        .split("function ")
        .skip(1)
        .filter_map(|f| f.split_once('(').map(|(name, _)| name.trim()))
        .filter(|n| n.to_lowercase().contains("wan") && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The address of the first connection that reports itself as connected.
fn wan_ip(page: &str) -> Option<String> {
    wan_records(page).iter().flat_map(|n| records(page, n)).find_map(|r| {
        let connected = r.iter().any(|(k, v)| k.contains("status") && v.eq_ignore_ascii_case("connected"));
        let ip = ["externalipaddress", "ipv4ipaddress", "ipaddress", "externalip"].iter().find_map(|k| r.get(*k))?;
        let usable = ip.parse::<std::net::Ipv4Addr>().is_ok_and(|a| !a.is_unspecified());
        (connected && usable).then(|| ip.clone())
    })
}

/// What a page is made of, for the log: constructor names and their parameter names only.
fn shape(page: &str) -> String {
    let declared: Vec<String> = page
        .split("function ")
        .skip(1)
        .filter_map(|f| f.split_once(')'))
        .map(|(head, _)| head)
        .filter(|head| {
            let name = head.split('(').next().unwrap_or_default();
            head.len() < 600 && page.contains(&format!("new {name}("))
        })
        .map(|head| format!("{head}) x{}", page.matches(&format!("new {}(", head.split('(').next().unwrap_or_default())).count()))
        .collect();
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut vars: Vec<&str> = page.split("var ").skip(1).map(|v| v.split(|c| !ident(c)).next().unwrap_or_default()).filter(|v| v.len() > 2).collect();
    vars.sort_unstable();
    vars.dedup();
    vars.truncate(80);
    let mut links: Vec<&str> = page
        .split(['"', '\''])
        .map(|s| s.split('?').next().unwrap_or_default())
        .filter(|s| s.ends_with(".asp") && s.len() < 120 && s.chars().all(|c| ident(c) || "/.-".contains(c)))
        .collect();
    links.sort_unstable();
    links.dedup();
    links.truncate(60);
    format!("{} bytes, records: [{}], variables: [{}], pages: [{}]", page.len(), declared.join("; "), vars.join(" "), links.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::tests::serve;

    const LOGIN: &str = "<script>var ProductName = 'HG-TEST'; var LockLeftTime = '0'; url:'/asp/GetRandCount.asp'; Form.setAction('/login.cgi');</script>";

    fn devices() -> String {
        r#"function USERDevice(Domain,IpAddr,MacAddr,Port,IpType,DevType,DevStatus,PortType,Time,HostName) {}
var UserDevinfo = new Array(new USERDevice("d","192\x2e0\x2e2\x2e10","02\x3a00\x3a00\x3a00\x3a00\x3a01","LAN1","DHCP","","Online","ETH","1","pc, (old)"),
new USERDevice("d","192\x2e0\x2e2\x2e11","02:00:00:00:00:02","LAN2","DHCP","","Offline","ETH","1","gone"),null);"#.into()
    }

    #[test]
    fn signs_in_and_reads_what_the_pages_declare() {
        let (host, seen) = serve(|method, path, body| match (method, path) {
            ("GET", "/") => (200, "", LOGIN.into()),
            ("POST", "/asp/GetRandCount.asp") => (200, "", "\u{feff}0123456789abcdef".into()),
            ("POST", "/login.cgi") => {
                assert!(body.contains("UserName=root") && body.contains("PassWord=bWFkZS11cA%3D%3D"), "{body}");
                (200, "Set-Cookie: Cookie=sid=1:Language:english:id=1;path=/\r\n", String::new())
            }
            ("POST", DEVICES) => (200, "", devices()),
            ("GET", "/html/bbsp/common/wan_list.asp") => (200, "", r#"function WanPPP(Domain,ConnectionStatus,ExternalIPAddress) {} new WanPPP("d","Connected","203\x2e0\x2e113\x2e9")"#.into()),
            ("GET", TRAFFIC) => (200, "", r#"function WanEthStats(domain, BytesReceived, PacketsReceived, BytesSent, PacketsSent) {} new WanEthStats("d","500","1","70","1")"#.into()),
            ("GET", DEVICE) => (200, "", "var dev_uptime = 3600;".into()),
            ("GET", OPTICS) => (200, "", r#"function stOpticInfo(domain,transOpticPower,revOpticPower,temperature) {} new stOpticInfo("d","2.1","-19.5","41")"#.into()),
            _ => (404, "", String::new()),
        });
        let mut ont = Ont::new(&Config { host, user: "root".into(), password: "made-up".into() }).unwrap();
        let s = ont.poll().unwrap();
        assert_eq!(s.model.as_deref(), Some("HG-TEST"));
        assert_eq!(s.wan_ip.as_deref(), Some("203.0.113.9"));
        assert_eq!((s.uptime_s, s.wan_rx_bytes, s.wan_tx_bytes), (Some(3600), Some(500), Some(70)));
        assert!(s.extra.contains(&("Optical signal received", "-19.5 dBm".to_string())), "{:?}", s.extra);
        let c = s.clients.unwrap();
        assert_eq!((c.len(), c[0].name.as_str(), c[0].ip.as_str(), c[0].mac.as_str()), (1, "pc, (old)", "192.0.2.10", "02:00:00:00:00:01"));
        ont.poll().unwrap();
        assert_eq!(seen.lock().unwrap().iter().filter(|r| r.as_str() == "POST /login.cgi").count(), 1);
    }

    #[test]
    fn a_failed_reading_never_borrows_the_other_counter() {
        let (none, zero) = ((None, None), (Some(0), Some(0)));
        let (wan, port) = ((Some(500), Some(70)), (Some(9_000_000), Some(8_000_000)));
        let mut c = Counters::default();
        assert_eq!(c.pick(none, none), none);
        assert_eq!(c.pick(wan, port), wan);
        assert_eq!(c.pick(none, port), none);
        assert_eq!(c.pick(zero, port), zero, "a counter that started again");
        assert_eq!((c.pick(none, port), c.pick(none, port), c.pick(none, port)), (none, none, none));
        assert_eq!(c.pick(none, port), port, "gone for good: the other source, after a gap");
        assert_eq!(c.pick(wan, port), port);
        // firmware that lists the connection without counting it
        assert_eq!(Counters::default().pick(zero, port), port);
    }

    #[test]
    fn a_refused_password_is_tried_only_once() {
        let (host, seen) = serve(|method, path, _| match (method, path) {
            ("GET", "/") => (200, "", LOGIN.into()),
            ("POST", "/asp/GetRandCount.asp") => (200, "", "0123456789abcdef".into()),
            _ => (200, "", LOGIN.into()),
        });
        let mut ont = Ont::new(&Config { host, user: "root".into(), password: "wrong".into() }).unwrap();
        assert!(ont.poll().is_err() && ont.poll().is_err());
        assert_eq!(seen.lock().unwrap().iter().filter(|r| r.as_str() == "POST /login.cgi").count(), 1);
    }
}
