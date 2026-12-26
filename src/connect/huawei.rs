//! Huawei connector for the HiLink XML API (`http://<router>/api/...`), read-only.
//!
//! Expected to work with Huawei LTE/5G routers and HiLink-mode USB sticks whose web page
//! lives on `192.168.8.1` (B3xx, B5xx, B6xx and older 5G CPE families, E5xxx pocket
//! routers, E3xxx sticks). Nothing has been tried on real hardware: the protocol comes
//! from public descriptions and recollection of them, and the fake router in the tests
//! shares those assumptions.
//!
//! Not covered: fibre units (see `huawei_ont.rs`), DSL units, AX / WS / Mesh home routers,
//! firmware that only speaks HTTPS, and firmware that logs in with the SCRAM challenge
//! (`/api/user/challenge_login`, seen on newer 5G CPEs).
//!
//! The only POSTs are log in and log out; no setting is ever written.

use std::time::Duration;

use super::{Client, Config, Connector, Status};

/// No HiLink page comes near this; anything longer is cut off.
const MAX_BODY: u64 = 1 << 20;

/// Errors that mean "this session or token is no good any more".
const STALE: [u32; 3] = [125001, 125002, 125003];
/// "No rights": the page needs a login.
const NO_RIGHTS: u32 = 100003;
/// "Not supported" by this firmware.
const UNSUPPORTED: u32 = 100002;

pub fn connect(config: &Config) -> Result<Box<dyn Connector>, String> {
    Ok(Box::new(Huawei::new(config)?))
}

enum Fail {
    /// The router answered `<error><code>`.
    Api(u32),
    Other(String),
}

impl Fail {
    fn text(&self) -> String {
        match self {
            Fail::Api(NO_RIGHTS) => "the router wants a login (set a user and password)".into(),
            Fail::Api(UNSUPPORTED) => "the router does not support this request (not a HiLink device?)".into(),
            Fail::Api(c) => format!("the router answered error {c}"),
            Fail::Other(s) => s.clone(),
        }
    }
}

struct Huawei {
    agent: crate::http::Agent,
    base: String,
    user: String,
    password: String,
    /// A session was started; some firmware hands out no cookie at all.
    session: bool,
    cookie: String,
    token: String,
    logged_in: bool,
    /// Set after the router refused the password. No further attempts: the router locks
    /// the account after a few wrong ones.
    refused: Option<String>,
}

impl Huawei {
    fn new(config: &Config) -> Result<Self, String> {
        let host = config.host.trim();
        let host = host.strip_prefix("http://").unwrap_or(host).trim_end_matches('/');
        if host.starts_with("https://") {
            return Err("HTTPS routers are not supported".into());
        }
        if host.is_empty() || host.contains(|c: char| c.is_whitespace() || "/\\@?#".contains(c)) {
            return Err("the router address is not valid".into());
        }
        // Redirects are not followed, so the login never travels to another address.
        let agent = crate::http::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(8)).build();
        let user = if config.user.is_empty() { "admin".into() } else { config.user.clone() };
        Ok(Huawei {
            agent,
            base: format!("http://{host}"),
            user,
            password: config.password.clone(),
            session: false,
            cookie: String::new(),
            token: String::new(),
            logged_in: false,
            refused: None,
        })
    }

    /// Sends a request and returns the response body, keeping cookie and token up to date.
    fn send(&mut self, path: &str, body: Option<&str>) -> Result<String, Fail> {
        let url = format!("{}{path}", self.base);
        let mut req = if body.is_some() { self.agent.post(&url) } else { self.agent.get(&url) };
        if !self.cookie.is_empty() {
            req = req.set("Cookie", &self.cookie);
        }
        if !self.token.is_empty() {
            req = req.set("__RequestVerificationToken", &self.token);
        }
        let result = match body {
            Some(b) => req.set("Content-Type", "application/xml; charset=UTF-8").send_string(b),
            None => req.call(),
        };
        let response = match result {
            Ok(r) if r.status() == 200 => r,
            Ok(r) => return Err(Fail::Other(format!("the router answered HTTP {} (HTTPS only, or not a HiLink device?)", r.status()))),
            // Firmware without a page may say so with 404 instead of an error document.
            Err(crate::http::Error::Status(404, _)) => return Err(Fail::Api(UNSUPPORTED)),
            Err(crate::http::Error::Status(code, _)) => return Err(Fail::Other(format!("the router answered HTTP {code} (not a HiLink device?)"))),
            Err(e) => return Err(Fail::Other(format!("cannot reach the router: {e}"))),
        };
        self.keep_cookie(&response);
        // After a login the router hands out new tokens, sometimes several joined by '#'.
        let token = response
            .header("__RequestVerificationTokenone")
            .or_else(|| response.header("__RequestVerificationToken"))
            .and_then(|t| t.split('#').find(|t| !t.is_empty()));
        if let Some(t) = token {
            self.token = t.to_string();
        }
        // A device name in another encoding must not cost the whole reading.
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(response.into_reader(), MAX_BODY), &mut bytes)
            .map_err(|e| Fail::Other(format!("cannot read the answer: {e}")))?;
        let text = String::from_utf8_lossy(&bytes);
        if text.contains("<error>") {
            let code = field(&text, "code").and_then(|c| c.parse().ok()).unwrap_or(0);
            return Err(Fail::Api(code));
        }
        if !text.contains("<response") {
            return Err(Fail::Other("the answer is not HiLink XML (not a HiLink device?)".into()));
        }
        Ok(text.into_owned())
    }

    fn keep_cookie(&mut self, response: &crate::http::Response) {
        for c in response.all("Set-Cookie") {
            if let Some(c) = c.split(';').next().filter(|c| c.starts_with("SessionID=")) {
                self.cookie = c.to_string();
            }
        }
    }

    fn start_session(&mut self) -> Result<(), Fail> {
        self.session = false;
        self.cookie.clear();
        self.token.clear();
        self.logged_in = false;
        match self.send("/api/webserver/SesTokInfo", None) {
            Ok(xml) => {
                let session = field(&xml, "SesInfo").unwrap_or_default();
                self.token = field(&xml, "TokInfo").unwrap_or_default();
                if !session.is_empty() {
                    self.cookie = if session.starts_with("SessionID=") { session } else { format!("SessionID={session}") };
                }
            }
            Err(Fail::Api(UNSUPPORTED)) => self.old_session()?,
            Err(e) => return Err(e),
        }
        self.session = true;
        Ok(())
    }

    /// Older firmware: the cookie comes with the web page, the token (if any) on its own.
    fn old_session(&mut self) -> Result<(), Fail> {
        // Not XML, so not through `send`. A missing page is fine.
        match self.agent.get(&format!("{}/html/index.html", self.base)).call() {
            Ok(page) => self.keep_cookie(&page),
            Err(crate::http::Error::Status(..)) => {}
            Err(e) => return Err(Fail::Other(format!("cannot reach the router: {e}"))),
        }
        match self.send("/api/webserver/token", None) {
            Ok(xml) => self.token = field(&xml, "token").unwrap_or_default(),
            Err(Fail::Api(UNSUPPORTED)) => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }

    /// Logs in when a password is set and the router says nobody is logged in.
    fn login(&mut self) -> Result<(), Fail> {
        if self.password.is_empty() {
            return Ok(());
        }
        let state = match self.send("/api/user/state-login", None) {
            Ok(x) => x,
            // Sticks without a login page do not have this call.
            Err(Fail::Api(UNSUPPORTED)) => return Ok(()),
            Err(e) => return Err(e),
        };
        if field(&state, "State").as_deref() == Some("0") {
            return Ok(());
        }
        if let Some(e) = &self.refused {
            return Err(Fail::Other(e.clone()));
        }
        // Such firmware wants a challenge login, even when it also names password_type 4.
        let scram = field(&state, "extern_password_type").as_deref() == Some("1");
        let kind = field(&state, "password_type").unwrap_or_default();
        let unsupported = || Fail::Other("this router uses a login method that is not supported yet".into());
        if scram {
            return Err(unsupported());
        }
        // A dropped login leaves a used-up token behind.
        if self.logged_in {
            self.start_session()?;
        }
        let encoded = match kind.as_str() {
            "" | "0" | "3" => base64(self.password.as_bytes()),
            "4" => {
                let inner = base64(hex(&sha256(self.password.as_bytes())).as_bytes());
                let outer = format!("{}{inner}{}", self.user, self.token);
                base64(hex(&sha256(outer.as_bytes())).as_bytes())
            }
            _ => return Err(unsupported()),
        };
        let kind = if kind.is_empty() { "0" } else { kind.as_str() };
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><request><Username>{}</Username><Password>{encoded}</Password><password_type>{kind}</password_type></request>",
            escape(&self.user)
        );
        match self.send("/api/user/login", Some(&body)) {
            Ok(_) => {
                self.logged_in = true;
                Ok(())
            }
            Err(Fail::Api(108003)) => Err(Fail::Other("someone else is logged in to the router; try again later".into())),
            Err(Fail::Api(code)) if !STALE.contains(&code) => {
                // Any other refusal counts: trying again could lock the account.
                let why = match code {
                    108001 | 108002 | 108006 => "wrong user or password".to_string(),
                    108007 => "too many attempts, wait before trying again".to_string(),
                    c => format!("error {c}"),
                };
                let e = format!("the router refused the login: {why}");
                self.refused = Some(e.clone());
                Err(Fail::Other(e))
            }
            Err(e) => Err(e),
        }
    }

    fn read(&mut self) -> Result<Status, Fail> {
        // Each page may be missing or closed; only a stale session or a dead router stops us.
        let mut refusal = None;
        let info = self.optional("/api/device/information", &mut refusal)?;
        let basic = match info {
            Some(_) => None,
            None => self.optional("/api/device/basic_information", &mut refusal)?,
        };
        let monitoring = self.optional("/api/monitoring/status", &mut refusal)?;
        let traffic = self.optional("/api/monitoring/traffic-statistics", &mut refusal)?;
        // The LAN list has wired and wireless hosts; older devices only know the Wi-Fi one.
        let mut hosts = self.optional("/api/lan/HostInfo", &mut refusal)?;
        if hosts.is_none() {
            hosts = self.optional("/api/wlan/host-list", &mut refusal)?;
        }

        let get = |page: &Option<String>, tag: &str| page.as_deref().and_then(|x| field(x, tag)).filter(|v| !v.is_empty());
        let number = |tag: &str| get(&traffic, tag).and_then(|v| v.parse::<u64>().ok());
        let status = Status {
            model: get(&info, "DeviceName").or_else(|| get(&basic, "devicename")),
            uptime_s: get(&info, "uptime").and_then(|v| v.parse().ok()),
            wan_ip: get(&monitoring, "WanIPAddress").or_else(|| get(&info, "WanIPAddress")).filter(|ip| ip != "0.0.0.0"),
            // Totals survive a reconnect; the "Current" counters start again each time.
            wan_rx_bytes: number("TotalDownload").or_else(|| number("CurrentDownload")),
            wan_tx_bytes: number("TotalUpload").or_else(|| number("CurrentUpload")),
            clients: hosts.as_deref().map(clients),
            ..Status::default()
        };
        if status == Status::default() {
            return Err(refusal.map(Fail::Api).unwrap_or_else(|| Fail::Other("the router reported nothing".into())));
        }
        Ok(status)
    }

    fn optional(&mut self, path: &str, refusal: &mut Option<u32>) -> Result<Option<String>, Fail> {
        match self.send(path, None) {
            Ok(x) => Ok(Some(x)),
            Err(Fail::Api(c)) if !STALE.contains(&c) => {
                // "No rights" tells the user more than "not supported".
                if *refusal != Some(NO_RIGHTS) {
                    *refusal = Some(c);
                }
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    fn attempt(&mut self) -> Result<Status, Fail> {
        if !self.session {
            self.start_session()?;
        }
        // Asked every time: the router may have dropped the login while keeping the session.
        self.login()?;
        self.read()
    }
}

impl Connector for Huawei {
    fn poll(&mut self) -> Result<Status, String> {
        let had_session = self.session;
        match self.attempt() {
            Ok(s) => Ok(s),
            // The session ran out between two polls: start over once.
            Err(Fail::Api(c)) if had_session && (STALE.contains(&c) || c == NO_RIGHTS) => {
                self.session = false;
                self.logged_in = false;
                self.attempt().map_err(|e| e.text())
            }
            Err(e) => {
                self.session = false;
                self.logged_in = false;
                Err(e.text())
            }
        }
    }
}

impl Drop for Huawei {
    /// Frees the session, so the router's own web page does not stay blocked.
    fn drop(&mut self) {
        if self.logged_in {
            let _ = self.send("/api/user/logout", Some("<?xml version=\"1.0\" encoding=\"UTF-8\"?><request><Logout>1</Logout></request>"));
        }
    }
}

/// Text of the first `<tag>` element, unescaped. `<tag/>` gives an empty string.
fn field(xml: &str, tag: &str) -> Option<String> {
    if let Some(start) = xml.find(&format!("<{tag}>")) {
        let rest = &xml[start + tag.len() + 2..];
        let end = rest.find(&format!("</{tag}>"))?;
        return Some(unescape(rest[..end].trim()));
    }
    (xml.contains(&format!("<{tag}/>")) || xml.contains(&format!("<{tag} />"))).then(String::new)
}

fn clients(xml: &str) -> Vec<Client> {
    xml.split("<Host>")
        .skip(1)
        .filter_map(|block| {
            let block = block.split("</Host>").next()?;
            if field(block, "Active").as_deref() == Some("0") {
                return None;
            }
            let get = |tag| field(block, tag).unwrap_or_default();
            let mac = get("MacAddress").to_ascii_lowercase().replace('-', ":");
            // Several addresses may share one field: "192.0.2.5;2001:db8::5".
            let ips = get("IpAddress");
            let ips: Vec<&str> = ips.split([';', ',']).map(str::trim).filter(|s| !s.is_empty()).collect();
            let ip = ips.iter().find(|s| !s.contains(':')).or(ips.first()).unwrap_or(&"").to_string();
            let name = Some(get("ActualName")).filter(|n| !n.is_empty()).unwrap_or_else(|| get("HostName"));
            (!mac.is_empty() || !ip.is_empty()).then_some(Client { name, ip, mac, rx_bytes: None, tx_bytes: None, link: String::new() })
        })
        .collect()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let entity = rest.find(';').filter(|&end| end <= 10).and_then(|end| {
            let c = match &rest[1..end] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                n => {
                    let n = n.strip_prefix('#')?;
                    let code = match n.strip_prefix('x') {
                        Some(h) => u32::from_str_radix(h, 16).ok()?,
                        None => n.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, end + 1))
        });
        let (c, len) = entity.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[len..];
    }
    out.push_str(rest);
    out
}

fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { ABC[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

/// SHA-256 (FIPS 180-4). The login needs only this, so no extra dependency.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    for block in msg.chunks(64) {
        let mut w = [0u32; 64];
        for (i, word) in block.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let [a, b, c, d, e, f, g, last] = v;
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let t1 = last.wrapping_add(s1).wrapping_add((e & f) ^ (!e & g)).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let t2 = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
            v = [t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g];
        }
        for (h, v) in h.iter_mut().zip(v) {
            *h = h.wrapping_add(v);
        }
    }
    let mut out = [0u8; 32];
    for (o, h) in out.chunks_mut(4).zip(h) {
        o.copy_from_slice(&h.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};

    const PASSWORD: &str = "made-up-secret";

    /// What the fake router does and what it has seen.
    struct Fake {
        password_type: &'static str,
        /// The password the router accepts.
        password: &'static str,
        /// Pages answer "no rights" until a login.
        protected: bool,
        lan_hosts: bool,
        /// Answer a missing page with HTTP 404 instead of an error document.
        not_found: bool,
        /// Old firmware: no SesTokInfo, cookie from the web page, token on its own page.
        old: bool,
        scram: bool,
        /// Send `lamp` as `lampé` in Latin-1, which is not valid UTF-8.
        latin1: bool,
        session: u32,
        logged_in: bool,
        /// Keep accepting the cookie given at login although nobody is logged in.
        session_cookie_is_login: bool,
        logins: u32,
        requests: Vec<String>,
    }

    impl Default for Fake {
        fn default() -> Self {
            Fake { password_type: "4", password: PASSWORD, protected: true, lan_hosts: true, not_found: false, old: false, scram: false, latin1: false, session: 0, logged_in: false, session_cookie_is_login: false, logins: 0, requests: Vec::new() }
        }
    }

    impl Fake {
        fn token(&self) -> String {
            format!("token{}", self.session)
        }

        fn answer(&mut self, method: &str, path: &str, cookie: &str, token: &str, body: &str) -> (String, String) {
            self.requests.push(format!("{method} {path}"));
            let ok = |x: &str| (String::new(), format!("<?xml version=\"1.0\"?><response>{x}</response>"));
            let error = |c: u32| (String::new(), format!("<error><code>{c}</code><message/></error>"));
            if self.old && path == "/html/index.html" {
                self.session += 1;
                self.logged_in = false;
                return (format!("Set-Cookie: SessionID=s{}; path=/\r\n", self.session), "<html></html>".into());
            }
            if path == "/api/webserver/SesTokInfo" {
                if self.old {
                    return error(UNSUPPORTED);
                }
                self.session += 1;
                self.logged_in = false;
                self.session_cookie_is_login = false;
                return ok(&format!("<SesInfo>SessionID=s{}</SesInfo><TokInfo>{}</TokInfo>", self.session, self.token()));
            }
            let expected = if self.logged_in || self.session_cookie_is_login { format!("SessionID=in{}", self.session) } else { format!("SessionID=s{}", self.session) };
            if cookie != expected {
                return error(125002);
            }
            match path {
                "/api/webserver/token" => ok(&format!("<token>{}</token>", self.token())),
                "/api/user/state-login" => {
                    let state = if self.logged_in { "0" } else { "-1" };
                    let scram = if self.scram { "<extern_password_type>1</extern_password_type>" } else { "" };
                    ok(&format!("<State>{state}</State><password_type>{}</password_type>{scram}", self.password_type))
                }
                "/api/user/login" => {
                    self.logins += 1;
                    if token != self.token() {
                        return error(125003);
                    }
                    let proof = if self.password_type == "4" {
                        let inner = base64(hex(&sha256(self.password.as_bytes())).as_bytes());
                        base64(hex(&sha256(format!("admin{inner}{token}").as_bytes())).as_bytes())
                    } else {
                        base64(self.password.as_bytes())
                    };
                    if field(body, "Username").as_deref() != Some("admin") || field(body, "Password") != Some(proof) {
                        return error(108006);
                    }
                    self.logged_in = true;
                    self.session_cookie_is_login = false;
                    let headers = format!("Set-Cookie: SessionID=in{}; path=/; HttpOnly\r\n__RequestVerificationTokenone: after\r\n", self.session);
                    (headers, "<response>OK</response>".into())
                }
                "/api/user/logout" => {
                    if token != "after" {
                        return error(125003);
                    }
                    self.logged_in = false;
                    ok("OK")
                }
                _ if self.protected && !self.logged_in => error(NO_RIGHTS),
                "/api/device/information" => ok("<DeviceName>B000-test</DeviceName><uptime>3600</uptime><WanIPAddress></WanIPAddress>"),
                "/api/monitoring/status" => ok("<WanIPAddress>203.0.113.7</WanIPAddress>"),
                "/api/monitoring/traffic-statistics" => ok(
                    "<CurrentDownload>10</CurrentDownload><CurrentUpload>5</CurrentUpload><TotalDownload>5000000000</TotalDownload><TotalUpload>700</TotalUpload>",
                ),
                "/api/lan/HostInfo" if self.lan_hosts => ok("<Hosts>\
                    <Host><Active>1</Active><IpAddress>192.0.2.10;2001:db8::10</IpAddress><MacAddress>00-00-5E-00-53-01</MacAddress><HostName>desk &amp; &lt;lamp&gt;</HostName></Host>\
                    <Host><Active>0</Active><IpAddress>192.0.2.11</IpAddress><MacAddress>00:00:5E:00:53:02</MacAddress><HostName>gone</HostName></Host>\
                    </Hosts>"),
                "/api/wlan/host-list" => ok("<Hosts><Host><ID>1</ID><MacAddress>00:00:5E:00:53:03</MacAddress><IpAddress>192.0.2.12</IpAddress><HostName/></Host></Hosts>"),
                _ => error(UNSUPPORTED),
            }
        }
    }

    fn serve(stream: TcpStream, fake: &Mutex<Fake>) {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let mut words = line.split_whitespace();
        let (method, path) = (words.next().unwrap_or("").to_string(), words.next().unwrap_or("").to_string());
        let (mut cookie, mut token, mut length) = (String::new(), String::new(), 0);
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                break;
            }
            let Some((name, value)) = header.split_once(':') else { continue };
            match name.to_ascii_lowercase().as_str() {
                "cookie" => cookie = value.trim().into(),
                "__requestverificationtoken" => token = value.trim().into(),
                "content-length" => length = value.trim().parse().unwrap_or(0),
                _ => {}
            }
        }
        let mut body = vec![0; length];
        if reader.read_exact(&mut body).is_err() {
            return;
        }
        let (headers, text) = fake.lock().unwrap().answer(&method, &path, &cookie, &token, &String::from_utf8_lossy(&body));
        let missing = fake.lock().unwrap().not_found && text.contains(&format!("<code>{UNSUPPORTED}</code>"));
        let status = if missing { "404 Not Found" } else { "200 OK" };
        let mut bytes = text.into_bytes();
        if let Some(at) = bytes.windows(4).position(|w| w == b"lamp").filter(|_| fake.lock().unwrap().latin1) {
            bytes.insert(at + 4, 0xe9);
        }
        let _ = write!(reader.get_mut(), "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n", bytes.len());
        let _ = reader.get_mut().write_all(&bytes);
    }

    fn start(fake: Fake) -> (Arc<Mutex<Fake>>, Config) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let fake = Arc::new(Mutex::new(fake));
        let shared = fake.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                serve(stream, &shared);
            }
        });
        (fake, Config { host, user: String::new(), password: PASSWORD.into() })
    }

    #[test]
    fn known_hashes_and_base64() {
        assert_eq!(hex(&sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            hex(&sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        for (plain, coded) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(plain.as_bytes()), coded);
        }
    }

    #[test]
    fn reads_after_a_hashed_login_and_logs_out() {
        let (fake, config) = start(Fake::default());
        let mut router = connect(&config).unwrap();
        let s = router.poll().unwrap();
        assert_eq!(s.model.as_deref(), Some("B000-test"));
        assert_eq!(s.uptime_s, Some(3600));
        assert_eq!(s.wan_ip.as_deref(), Some("203.0.113.7"));
        assert_eq!((s.wan_rx_bytes, s.wan_tx_bytes), (Some(5_000_000_000), Some(700)));
        assert_eq!((s.load1, s.mem_total, s.mem_free), (None, None, None));
        let want = Client { name: "desk & <lamp>".into(), ip: "192.0.2.10".into(), mac: "00:00:5e:00:53:01".into(), ..Client::default() };
        assert_eq!(s.clients, Some(vec![want]));
        router.poll().unwrap();
        drop(router);
        let fake = fake.lock().unwrap();
        assert_eq!(fake.logins, 1);
        assert!(!fake.logged_in);
        let posts: Vec<_> = fake.requests.iter().filter(|r| r.starts_with("POST")).collect();
        assert_eq!(posts, ["POST /api/user/login", "POST /api/user/logout"]);
    }

    #[test]
    fn plain_login_and_wifi_only_host_list() {
        let (_fake, config) = start(Fake { password_type: "0", lan_hosts: false, ..Fake::default() });
        let clients = connect(&config).unwrap().poll().unwrap().clients.unwrap();
        assert_eq!(clients.len(), 1);
        assert_eq!((clients[0].mac.as_str(), clients[0].name.as_str()), ("00:00:5e:00:53:03", ""));
    }

    #[test]
    fn open_router_needs_no_password() {
        let (fake, mut config) = start(Fake { protected: false, ..Fake::default() });
        config.password.clear();
        assert!(connect(&config).unwrap().poll().is_ok());
        assert_eq!(fake.lock().unwrap().logins, 0);
    }

    #[test]
    fn closed_router_without_password_says_so() {
        let (_fake, mut config) = start(Fake::default());
        config.password.clear();
        let error = connect(&config).unwrap().poll().unwrap_err();
        assert!(error.contains("login"), "{error}");
    }

    #[test]
    fn expired_session_is_renewed() {
        let (fake, config) = start(Fake::default());
        let mut router = connect(&config).unwrap();
        router.poll().unwrap();
        {
            let mut fake = fake.lock().unwrap();
            fake.session += 1;
            fake.logged_in = false;
        }
        assert!(router.poll().is_ok());
        assert_eq!(fake.lock().unwrap().logins, 2);
    }

    #[test]
    fn dropped_login_is_noticed() {
        let (fake, config) = start(Fake::default());
        let mut router = connect(&config).unwrap();
        router.poll().unwrap();
        {
            let mut fake = fake.lock().unwrap();
            // The session cookie stays valid, only the login is gone.
            fake.logged_in = false;
            fake.session_cookie_is_login = true;
        }
        assert!(router.poll().unwrap().clients.is_some());
        assert_eq!(fake.lock().unwrap().logins, 2);
    }

    #[test]
    fn wrong_password_is_tried_once_and_never_shown() {
        let (fake, config) = start(Fake { password: "something else", ..Fake::default() });
        let mut router = connect(&config).unwrap();
        for _ in 0..3 {
            let error = router.poll().unwrap_err();
            assert!(error.contains("refused") && !error.contains(PASSWORD), "{error}");
        }
        assert_eq!(fake.lock().unwrap().logins, 1);
    }

    #[test]
    fn unknown_login_method_sends_no_password() {
        let (fake, config) = start(Fake { password_type: "9", ..Fake::default() });
        assert!(connect(&config).unwrap().poll().unwrap_err().contains("not supported"));
        assert_eq!(fake.lock().unwrap().logins, 0);
    }

    #[test]
    fn a_name_in_another_encoding_costs_only_that_letter() {
        let (_fake, config) = start(Fake { latin1: true, ..Fake::default() });
        let s = connect(&config).unwrap().poll().unwrap();
        assert_eq!(s.wan_rx_bytes, Some(5_000_000_000));
        assert_eq!(s.clients.unwrap()[0].name, "desk & <lamp\u{fffd}>");
    }

    #[test]
    fn missing_page_as_404_is_skipped() {
        let (_fake, config) = start(Fake { lan_hosts: false, not_found: true, ..Fake::default() });
        let s = connect(&config).unwrap().poll().unwrap();
        assert_eq!(s.model.as_deref(), Some("B000-test"));
        assert_eq!(s.clients.map(|c| c.len()), Some(1));
    }

    #[test]
    fn old_firmware_without_sestokinfo() {
        for not_found in [false, true] {
            let (fake, config) = start(Fake { old: true, not_found, ..Fake::default() });
            let mut router = connect(&config).unwrap();
            assert!(router.poll().unwrap().clients.is_some());
            router.poll().unwrap();
            assert_eq!(fake.lock().unwrap().logins, 1);
        }
    }

    #[test]
    fn challenge_login_firmware_gets_no_password() {
        let (fake, config) = start(Fake { scram: true, ..Fake::default() });
        assert!(connect(&config).unwrap().poll().unwrap_err().contains("not supported"));
        assert_eq!(fake.lock().unwrap().logins, 0);
    }

    #[test]
    fn rejects_odd_addresses() {
        for host in ["", "https://192.0.2.1", "admin@192.0.2.1", "192.0.2.1/x", "a b"] {
            assert!(connect(&Config { host: host.into(), ..Config::default() }).is_err(), "{host}");
        }
    }
}
