//! TP-Link consumer routers (Archer and relatives), read through the router's own web interface.
//!
//! TP-Link does not document this interface, and it differs between models and firmware. This is
//! the most common variant: the web page under `/cgi-bin/luci/;stok=` with an encrypted login
//! (a 1024-bit RSA key for the password, a second key for signatures, AES-128-CBC for the data).
//! It is meant for the Archer C6U family and the Archer AX55 v2; other AX models may use it
//! too, but that is not confirmed, and nothing has been tried on a real router. Other variants (plain or unsigned logins, 2048-bit keys, the newer
//! "SG", GCM and ECIES schemes, HTTPS only) are reported as unsupported.
//!
//! Only reads are made, plus login and logout. A login is never repeated after the router
//! refused it, because routers lock the account after a few wrong passwords. The router allows
//! one administrator at a time, so reading may sign out whoever has its web page open.

use std::collections::HashSet;
use std::time::Duration;

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use md5::{Digest, Md5};
use num_bigint::BigUint;
use serde_json::Value;

use super::{Client, Config, Connector, Status};

const TIMEOUT: Duration = Duration::from_secs(8);
const UNSUPPORTED: &str = "this TP-Link firmware uses a login this connector does not support";

pub fn connect(config: &Config) -> Result<Box<dyn Connector>, String> {
    Ok(Box::new(TpLink::new(config)?))
}

struct RsaKey {
    n: BigUint,
    e: BigUint,
    /// Length of the modulus in bytes.
    len: usize,
}

impl RsaKey {
    /// Reads the `[modulus, exponent]` pair of hex strings the router sends.
    fn parse(value: &Value) -> Option<RsaKey> {
        let number = |i: usize| BigUint::parse_bytes(value.get(i)?.as_str()?.as_bytes(), 16);
        let (n, e) = (number(0)?, number(1)?);
        let len = n.bits().div_ceil(8) as usize;
        (len >= 64 && e > BigUint::from(1u8)).then_some(RsaKey { n, e, len })
    }

    /// The longest message that fits one PKCS#1 v1.5 block.
    fn max_message(&self) -> usize {
        self.len - 11
    }

    /// PKCS#1 v1.5 encryption, as lowercase hex.
    fn encrypt(&self, message: &[u8]) -> Result<String, String> {
        if message.len() > self.max_message() {
            return Err("the password is too long for this router's key".into());
        }
        let mut block = vec![0u8, 2];
        let padding = self.len - 3 - message.len();
        while block.len() < 2 + padding {
            let mut random = [0u8; 64];
            fill_random(&mut random)?;
            let wanted = 2 + padding - block.len();
            block.extend(random.iter().filter(|b| **b != 0).take(wanted));
        }
        block.push(0);
        block.extend_from_slice(message);
        let number = BigUint::from_bytes_be(&block).modpow(&self.e, &self.n);
        Ok(format!("{:0>width$}", number.to_str_radix(16), width = self.len * 2))
    }
}

fn fill_random(buf: &mut [u8]) -> Result<(), String> {
    getrandom::fill(buf).map_err(|_| "the system gave no random numbers".to_string())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// AES key and IV: 16 text characters each, used as bytes.
#[derive(Clone, Copy)]
struct AesKey {
    key: [u8; 16],
    iv: [u8; 16],
}

impl AesKey {
    fn random() -> Result<AesKey, String> {
        let mut seed = [0u8; 16];
        fill_random(&mut seed)?;
        let text = hex(&seed);
        let mut aes = AesKey { key: [0; 16], iv: [0; 16] };
        aes.key.copy_from_slice(&text.as_bytes()[..16]);
        aes.iv.copy_from_slice(&text.as_bytes()[16..]);
        Ok(aes)
    }

    fn encrypt(&self, plain: &str) -> String {
        let out = cbc::Encryptor::<aes::Aes128>::new(&self.key.into(), &self.iv.into()).encrypt_padded_vec_mut::<Pkcs7>(plain.as_bytes());
        B64.encode(out)
    }

    fn decrypt(&self, data: &str) -> Option<String> {
        let raw = B64.decode(data.trim()).ok()?;
        let out = cbc::Decryptor::<aes::Aes128>::new(&self.key.into(), &self.iv.into()).decrypt_padded_vec_mut::<Pkcs7>(&raw).ok()?;
        String::from_utf8(out).ok()
    }
}

struct Session {
    aes: AesKey,
    signing: RsaKey,
    seq: u64,
    /// md5 of user name and password, sent inside every signature.
    hash: String,
    stok: String,
    sysauth: String,
}

impl Session {
    /// The `sign` field for a request whose `data` field is `data`.
    /// The login also hands the router the AES key and IV here.
    fn sign(&self, data: &str, with_key: bool) -> Result<String, String> {
        let mut text = String::new();
        if with_key {
            text = format!("k={}&i={}&", String::from_utf8_lossy(&self.aes.key), String::from_utf8_lossy(&self.aes.iv));
        }
        text += &format!("h={}&s={}", self.hash, self.seq + data.len() as u64);
        // The text is longer than one RSA block, so it goes in pieces.
        text.as_bytes().chunks(self.signing.max_message()).map(|c| self.signing.encrypt(c)).collect()
    }
}

struct Reply {
    body: Value,
    cookies: Vec<String>,
    status: u16,
}

/// Why a read failed: an ended session is worth one new login, nothing else is.
enum ReadError {
    Expired,
    Other(String),
}

struct TpLink {
    base: String,
    user: String,
    password: String,
    http: crate::http::Agent,
    session: Option<Session>,
    model: Option<String>,
    /// The model is asked for only once.
    model_tried: bool,
    /// Set when the router refused the password; no further login is tried.
    refused: Option<String>,
}

impl TpLink {
    fn new(config: &Config) -> Result<TpLink, String> {
        let host = config.host.trim();
        if host.starts_with("https://") {
            return Err("HTTPS is not supported for TP-Link yet; give the address without https://".into());
        }
        let host = host.strip_prefix("http://").unwrap_or(host).trim_end_matches('/');
        if host.is_empty() || host.chars().any(|c| c.is_whitespace() || "/?#@".contains(c)) {
            return Err("the router address is not valid".into());
        }
        if config.password.is_empty() {
            return Err("the router password is missing".into());
        }
        let user = if config.user.is_empty() { "admin".into() } else { config.user.clone() };
        Ok(TpLink {
            base: format!("http://{host}"),
            user,
            password: config.password.clone(),
            http: crate::http::AgentBuilder::new().timeout(TIMEOUT).redirects(0).build(),
            session: None,
            model: None,
            model_tried: false,
            refused: None,
        })
    }

    /// One POST. Error texts never carry the address path, which holds the session token.
    fn post(&self, path: &str, cookie: Option<&str>, form: &[(&str, &str)]) -> Result<Reply, String> {
        let mut request = self
            .http
            .post(&format!("{}/cgi-bin/luci/;stok={path}", self.base))
            .set("Referer", &format!("{}/webpages/index.html", self.base))
            .set("Origin", &self.base);
        if let Some(cookie) = cookie {
            request = request.set("Cookie", &format!("sysauth={cookie}"));
        }
        let response = match request.send_form(form) {
            Ok(r) | Err(crate::http::Error::Status(_, r)) => r,
            Err(crate::http::Error::Transport(t)) => return Err(format!("cannot reach the router: {t}")),
        };
        let status = response.status();
        if (300..400).contains(&status) {
            return Err(if response.header("location").is_some_and(|l| l.starts_with("https:")) {
                "the router's web page only answers over HTTPS, which is not supported yet".into()
            } else {
                UNSUPPORTED.into()
            });
        }
        let cookies = response.all("set-cookie").into_iter().map(str::to_string).collect();
        let text = response.into_string().map_err(|_| "the router's answer could not be read".to_string())?;
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        Ok(Reply { body, cookies, status })
    }

    fn login(&mut self) -> Result<Session, String> {
        if let Some(why) = &self.refused {
            return Err(why.clone());
        }
        let keys = self.post("/login?form=keys&operation=read", None, &[])?;
        let password_key = RsaKey::parse(&keys.body["data"]["password"]).ok_or(UNSUPPORTED)?;
        if password_key.len >= 256 {
            return Err(format!("{UNSUPPORTED} (2048-bit key)"));
        }
        let auth = self.post("/login?form=auth&operation=read", None, &[])?;
        let data = &auth.body["data"];
        let signing = RsaKey::parse(&data["key"]).ok_or(UNSUPPORTED)?;
        let seq = data["seq"].as_u64().or_else(|| data["seq"].as_str()?.parse().ok()).ok_or(UNSUPPORTED)?;

        let mut session = Session {
            aes: AesKey::random()?,
            signing,
            seq,
            hash: hex(&Md5::digest(format!("{}{}", self.user, self.password))),
            stok: String::new(),
            sysauth: String::new(),
        };
        let password = password_key.encrypt(self.password.as_bytes())?;
        let data = session.aes.encrypt(&format!("operation=login&password={password}&confirm=true"));
        let sign = session.sign(&data, true)?;
        let reply = self.post("/login?form=login", None, &[("sign", &sign), ("data", &data)])?;

        let body = decrypted(&session.aes, &reply.body);
        let stok = body["data"]["stok"].as_str().filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()));
        let sysauth = reply.cookies.iter().find_map(|c| c.split(';').find_map(|p| p.trim().strip_prefix("sysauth=")));
        match (stok, sysauth) {
            (Some(stok), Some(sysauth)) => {
                session.stok = stok.to_string();
                session.sysauth = sysauth.to_string();
                Ok(session)
            }
            _ => {
                let code = error_code(&body).unwrap_or_default();
                let why = if code.eq_ignore_ascii_case("login failed") {
                    let mut why = "the router refused the login: check the password".to_string();
                    if let Some(left) = body["data"]["attemptsAllowed"].as_u64() {
                        why += &format!(" ({left} attempts left)");
                    }
                    why
                } else {
                    // Some other answer, for example another administrator or an unknown format.
                    format!("the router did not accept the login; {UNSUPPORTED}, or someone else is signed in")
                };
                self.refused = Some(why.clone());
                Err(why)
            }
        }
    }

    /// One signed and encrypted read in the open session.
    fn read_once(&self, path: &str) -> Result<Value, ReadError> {
        let Some(session) = &self.session else { return Err(ReadError::Expired) };
        let data = session.aes.encrypt("operation=read");
        let sign = session.sign(&data, false).map_err(ReadError::Other)?;
        let reply = self
            .post(&format!("{}/{path}", session.stok), Some(&session.sysauth), &[("sign", &sign), ("data", &data)])
            .map_err(ReadError::Other)?;
        let body = decrypted(&session.aes, &reply.body);
        if reply.status == 403 || error_code(&body).is_some_and(|c| c == "timeout") {
            return Err(ReadError::Expired);
        }
        if body["success"].as_bool() != Some(true) || !body["data"].is_object() {
            return Err(ReadError::Other("the router did not answer the request".into()));
        }
        Ok(body["data"].clone())
    }

    /// A read that signs in again, once, if the session has ended.
    fn read(&mut self, path: &str) -> Result<Value, String> {
        match self.read_once(path) {
            Ok(v) => return Ok(v),
            Err(ReadError::Other(e)) => return Err(e),
            Err(ReadError::Expired) => {}
        }
        self.session = None;
        self.session = Some(self.login()?);
        self.read_once(path).map_err(|e| match e {
            ReadError::Expired => "the router ended the session again; is someone else signed in?".into(),
            ReadError::Other(e) => e,
        })
    }
}

impl Connector for TpLink {
    fn poll(&mut self) -> Result<Status, String> {
        let status = self.read("admin/status?form=all&operation=read")?;
        if !self.model_tried {
            // Nice to have: a router that refuses this still reports everything else. It is
            // never a reason to sign in again, which `read` would do.
            self.model_tried = true;
            self.model = self.read_once("admin/firmware?form=upgrade&operation=read").ok().and_then(|f| model_name(&f));
        }
        Ok(Status {
            model: self.model.clone(),
            wan_ip: wan_ip(&status),
            clients: clients(&status),
            // The router reports the WAN link's uptime, CPU and memory as percentages and no
            // byte counters. None of those is what `Status` asks for, so they stay unknown.
            ..Status::default()
        })
    }
}

impl Drop for TpLink {
    /// Frees the router's only administrator slot. Changes no settings, although the
    /// interface calls this a "write".
    fn drop(&mut self) {
        let Some(session) = &self.session else { return };
        let data = session.aes.encrypt("operation=write");
        if let Ok(sign) = session.sign(&data, false) {
            let path = format!("{}/admin/system?form=logout", session.stok);
            let _ = self.post(&path, Some(&session.sysauth), &[("sign", &sign), ("data", &data)]);
        }
    }
}

/// The answer with its `data` field decrypted. Answers that are not encrypted stay as they are.
fn decrypted(aes: &AesKey, body: &Value) -> Value {
    let Some(data) = body["data"].as_str() else { return body.clone() };
    if data.is_empty() {
        let mut body = body.clone();
        body["data"] = serde_json::json!({});
        return body;
    }
    match aes.decrypt(data).and_then(|text| serde_json::from_str::<Value>(&text).ok()) {
        // The decrypted text is either the whole answer or just its data.
        Some(inner) if inner.get("success").is_some() => inner,
        Some(inner) => {
            let mut body = body.clone();
            body["data"] = inner;
            body
        }
        None => body.clone(),
    }
}

fn error_code(body: &Value) -> Option<String> {
    ["/errorcode", "/error_code", "/data/errorcode"].iter().find_map(|p| body.pointer(p)?.as_str()).map(str::to_string)
}

fn text(value: &Value) -> Option<String> {
    let clean: String = value.as_str()?.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_string())
}

fn model_name(firmware: &Value) -> Option<String> {
    let model = text(&firmware["model"])?;
    Some(match text(&firmware["hardware_version"]) {
        Some(version) => format!("{model} ({version})"),
        None => model,
    })
}

fn ipv4(value: &Value) -> Option<String> {
    let ip: std::net::Ipv4Addr = value.as_str()?.parse().ok()?;
    (!ip.is_unspecified()).then(|| ip.to_string())
}

fn wan_ip(status: &Value) -> Option<String> {
    ipv4(&status["wan_ipv4_ipaddr"])
}

/// `AA-BB-CC-DD-EE-FF` and friends as `AA:BB:CC:DD:EE:FF`.
fn mac(value: &Value) -> Option<String> {
    let digits: Vec<char> = value.as_str()?.chars().filter(|c| !matches!(c, ':' | '-' | '.')).collect();
    if digits.len() != 12 || !digits.iter().all(char::is_ascii_hexdigit) {
        return None;
    }
    Some(digits.chunks(2).map(|p| p.iter().collect::<String>().to_ascii_uppercase()).collect::<Vec<_>>().join(":"))
}

/// Wired, Wi-Fi and guest devices in one list. `None` if the router sends none of the lists.
fn clients(status: &Value) -> Option<Vec<Client>> {
    let lists: Vec<&Vec<Value>> = ["access_devices_wired", "access_devices_wireless_host", "access_devices_wireless_guest"]
        .iter()
        .filter_map(|key| status[*key].as_array())
        .collect();
    if lists.is_empty() {
        return None;
    }
    let mut seen = HashSet::new();
    let clients = lists.into_iter().flatten().filter_map(|d| {
        let mac = mac(&d["macaddr"])?;
        seen.insert(mac.clone()).then(|| Client {
            name: text(&d["hostname"]).unwrap_or_default(),
            ip: ipv4(&d["ipaddr"]).unwrap_or_default(),
            mac,
            rx_bytes: None,
            tx_bytes: None,
            link: String::new(),
        })
    });
    Some(clients.collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    // Throwaway keys made for these tests; they protect nothing.
    const SIGN_MODULUS: &str = "df254b8a36a28937927b9ea7527a541f65f9508b803ba85e8e8d3ab4771aa0d3f37f4bb8947af12d4a8aa8415a1311182f0a3cb527bf69651cf223b06d2717ab";
    const SIGN_PRIVATE: &str = "ac5e62bba0f86c8640e0bced0308fb7245931064b1e96365a737f0e0f61fdb9a6c7701218a24055559cfa94a6d4e44f9dd8ec99320342ffb05fb6bd631d99001";
    const PASS_MODULUS: &str = "b25127459c382aeab2714b2d36d0adc3273c9c71f38b858a1b8a4bfb320b058e4af20503a0fb39998b3b0e3ab58cc08a01b7278070f12d763441303f2c118ef253117ae09c59cf2dcee44f0c641130b5df8266c8ac11829ff11a8e039044a7d4c9da55b2d2051c2d28ea8d9f598b10bbeb2bb2adb6c224f5acbdfcf68c620503";
    const PASS_PRIVATE: &str = "a6e7dd2983eaf308d153c8391f08becc5f0a95a8f77c8dd752a5e52ecf8d8f7abbddc321bd69c96555f446025ff2ca39a3176b8b06ac48904ea301e4ef7bd3de9f56dd9f944704c17f70b37f66741d2cad7532b444f2ea6356026b3f946c816aa17a08e067f90682028c30eda09e5add8d183abcf7d1eb778ac5bcf91f9bda11";
    const PASSWORD: &str = "example-pass";
    const SEQ: u64 = 481_516_234;

    /// The router's side of RSA: decrypts hex blocks and removes the padding.
    fn rsa_open(hex_text: &str, modulus: &str, private: &str) -> Vec<u8> {
        let number = |s: &str| BigUint::parse_bytes(s.as_bytes(), 16).unwrap();
        let (n, d) = (number(modulus), number(private));
        let len = n.bits().div_ceil(8) as usize;
        let mut out = Vec::new();
        for block in hex_text.as_bytes().chunks(len * 2) {
            assert_eq!(block.len(), len * 2);
            let plain = BigUint::parse_bytes(block, 16).unwrap().modpow(&d, &n).to_bytes_be();
            assert_eq!((plain.len(), plain[0]), (len - 1, 2), "PKCS#1 v1.5 block");
            let zero = plain.iter().skip(1).position(|b| *b == 0).unwrap() + 1;
            assert!(zero > 8, "at least 8 padding bytes");
            out.extend_from_slice(&plain[zero + 1..]);
        }
        out
    }

    fn form_value(body: &str, key: &str) -> String {
        let raw = body.split('&').find_map(|p| p.strip_prefix(&format!("{key}="))).unwrap_or_default();
        let mut out = Vec::new();
        let mut bytes = raw.bytes();
        while let Some(b) = bytes.next() {
            match b {
                b'+' => out.push(b' '),
                b'%' => {
                    let pair = [bytes.next().unwrap(), bytes.next().unwrap()];
                    out.push(u8::from_str_radix(std::str::from_utf8(&pair).unwrap(), 16).unwrap());
                }
                _ => out.push(b),
            }
        }
        String::from_utf8(out).unwrap()
    }

    #[derive(Default)]
    struct Router {
        /// Every request path, in order.
        log: Vec<String>,
        aes: Option<([u8; 16], [u8; 16])>,
        logins: u32,
        /// Answer the next status read with "timeout".
        expire: bool,
        status: Value,
        firmware: Option<Value>,
        password_key: Option<String>,
        redirect: bool,
        forbid_firmware: bool,
    }

    impl Router {
        fn answer(&mut self, path: &str, cookie: &str, body: &str) -> (u16, String, Value) {
            let none = String::new();
            if self.redirect {
                return (301, "Location: https://192.0.2.1/\r\n".into(), Value::Null);
            }
            let rest = path.strip_prefix("/cgi-bin/luci/;stok=").expect("path");
            if rest == "/login?form=keys&operation=read" {
                let n = self.password_key.clone().unwrap_or(PASS_MODULUS.into());
                return (200, none, json!({"success": true, "data": {"password": [n, "010001"]}}));
            }
            if rest == "/login?form=auth&operation=read" {
                return (200, none, json!({"success": true, "data": {"seq": SEQ, "key": [SIGN_MODULUS, "010001"]}}));
            }

            let data = form_value(body, "data");
            let sign = String::from_utf8(rsa_open(&form_value(body, "sign"), SIGN_MODULUS, SIGN_PRIVATE)).unwrap();
            let fields: std::collections::HashMap<&str, &str> = sign.split('&').filter_map(|p| p.split_once('=')).collect();
            assert_eq!(fields["h"], hex(&Md5::digest(format!("admin{PASSWORD}"))), "hash");
            assert_eq!(fields["s"], (SEQ + data.len() as u64).to_string(), "sequence");

            if rest == "/login?form=login" {
                self.logins += 1;
                let aes = AesKey { key: fields["k"].as_bytes().try_into().unwrap(), iv: fields["i"].as_bytes().try_into().unwrap() };
                let plain = aes.decrypt(&data).expect("login data");
                assert_eq!(form_value(&plain, "operation"), "login");
                let password = rsa_open(&form_value(&plain, "password"), PASS_MODULUS, PASS_PRIVATE);
                assert_eq!(password, PASSWORD.as_bytes());
                self.aes = Some((aes.key, aes.iv));
                let inner = json!({"success": true, "data": {"stok": "0123abcd"}});
                let cookie = "Set-Cookie: sysauth=c00c1e; path=/cgi-bin/luci\r\n".to_string();
                return (200, cookie, json!({"data": aes.encrypt(&inner.to_string())}));
            }

            assert!(!fields.contains_key("k") && !fields.contains_key("i"), "key only at login");
            assert_eq!(cookie, "sysauth=c00c1e");
            let (key, iv) = self.aes.expect("logged in");
            let aes = AesKey { key, iv };
            let plain = aes.decrypt(&data).expect("request data");
            let sealed = |v: Value| (200, String::new(), json!({"success": true, "data": aes.encrypt(&v.to_string())}));
            match rest.strip_prefix("0123abcd/").expect("session token") {
                "admin/system?form=logout" => {
                    assert_eq!(plain, "operation=write");
                    sealed(json!({}))
                }
                "admin/status?form=all&operation=read" => {
                    assert_eq!(plain, "operation=read");
                    if std::mem::take(&mut self.expire) {
                        return (200, none, json!({"success": false, "errorcode": "timeout"}));
                    }
                    sealed(self.status.clone())
                }
                "admin/firmware?form=upgrade&operation=read" => {
                    assert_eq!(plain, "operation=read");
                    if self.forbid_firmware {
                        return (403, none, Value::Null);
                    }
                    match &self.firmware {
                        Some(f) => sealed(f.clone()),
                        None => (404, none, Value::Null),
                    }
                }
                other => panic!("unexpected request: {other}"),
            }
        }
    }

    fn sample() -> Router {
        Router {
            status: json!({
                "wan_ipv4_ipaddr": "203.0.113.7",
                "wan_ipv4_uptime": 5000,
                "cpu_usage": 0.07,
                "mem_usage": 0.41,
                "access_devices_wired": [{"macaddr": "02-00-5E-10-00-01", "ipaddr": "192.0.2.10", "hostname": "sample-desktop", "wire_type": "wired"}],
                "access_devices_wireless_host": [
                    {"macaddr": "02-00-5E-10-00-02", "ipaddr": "192.0.2.11", "hostname": "sample-phone"},
                    {"macaddr": "02:00:5e:10:00:01", "ipaddr": "192.0.2.10", "hostname": "listed twice"},
                    {"macaddr": "", "ipaddr": "192.0.2.12", "hostname": "no address"}
                ],
                "access_devices_wireless_guest": [{"macaddr": "02-00-5E-10-00-03", "ipaddr": "0.0.0.0"}]
            }),
            firmware: Some(json!({"model": "Sample AX", "hardware_version": "v1"})),
            ..Router::default()
        }
    }

    /// Runs the fake router on a free local port.
    fn serve(router: Router) -> (Config, Arc<Mutex<Router>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let router = Arc::new(Mutex::new(router));
        let shared = router.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line.split(' ').nth(1).unwrap_or_default().to_string();
                let (mut length, mut cookie) = (0, String::new());
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    let Some((name, value)) = header.trim_end().split_once(": ") else { break };
                    match name.to_ascii_lowercase().as_str() {
                        "content-length" => length = value.parse().unwrap(),
                        "cookie" => cookie = value.to_string(),
                        _ => {}
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let (status, headers, json) = {
                    let mut r = shared.lock().unwrap_or_else(|e| e.into_inner());
                    r.log.push(path.clone());
                    r.answer(&path, &cookie, &String::from_utf8(body).unwrap())
                };
                let text = json.to_string();
                let _ = write!(stream, "HTTP/1.1 {status} X\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
            }
        });
        (Config { host, user: String::new(), password: PASSWORD.into() }, router)
    }

    fn count(router: &Arc<Mutex<Router>>, part: &str) -> usize {
        router.lock().unwrap().log.iter().filter(|p| p.contains(part)).count()
    }

    #[test]
    fn reads_status_and_logs_out() {
        let (config, router) = serve(sample());
        let status = {
            let mut tp = connect(&config).unwrap();
            tp.poll().unwrap();
            tp.poll().unwrap()
        };
        assert_eq!(status.model.as_deref(), Some("Sample AX (v1)"));
        assert_eq!(status.wan_ip.as_deref(), Some("203.0.113.7"));
        assert_eq!((status.uptime_s, status.load1, status.mem_total, status.mem_free), (None, None, None, None));
        assert_eq!((status.wan_rx_bytes, status.wan_tx_bytes), (None, None));
        let clients = status.clients.unwrap();
        assert_eq!(clients.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["sample-desktop", "sample-phone", ""]);
        assert_eq!(clients[0], Client { name: "sample-desktop".into(), ip: "192.0.2.10".into(), mac: "02:00:5E:10:00:01".into(), ..Client::default() });
        assert_eq!(clients[2].ip, "");
        assert_eq!(router.lock().unwrap().logins, 1, "one session for all reads");
        assert_eq!(count(&router, "form=upgrade"), 1);
        assert_eq!(count(&router, "form=logout"), 1);
    }

    #[test]
    fn missing_values_stay_unknown() {
        let (config, _router) = serve(Router { status: json!({"wan_ipv4_ipaddr": "0.0.0.0"}), ..Router::default() });
        assert_eq!(connect(&config).unwrap().poll().unwrap(), Status::default());
    }

    #[test]
    fn empty_client_lists_are_not_unknown() {
        assert_eq!(clients(&json!({"access_devices_wired": []})), Some(vec![]));
        assert_eq!(clients(&json!({})), None);
    }

    #[test]
    fn signs_in_again_after_timeout() {
        let (config, router) = serve(sample());
        let mut tp = connect(&config).unwrap();
        assert!(tp.poll().is_ok());
        router.lock().unwrap().expire = true;
        assert!(tp.poll().is_ok());
        assert_eq!(router.lock().unwrap().logins, 2);
    }

    #[test]
    fn a_router_that_is_off_at_the_start_is_found_later() {
        let (config, router) = serve(Router { redirect: true, ..sample() });
        let mut tp = connect(&config).unwrap();
        assert!(tp.poll().is_err());
        router.lock().unwrap().redirect = false;
        assert!(tp.poll().is_ok());
        assert_eq!(router.lock().unwrap().logins, 1);
    }

    #[test]
    fn a_forbidden_model_read_does_not_sign_in_again() {
        let (config, router) = serve(Router { forbid_firmware: true, ..sample() });
        let mut tp = connect(&config).unwrap();
        assert_eq!(tp.poll().unwrap().model, None);
        assert!(tp.poll().is_ok());
        assert_eq!(router.lock().unwrap().logins, 1);
        assert_eq!(count(&router, "form=upgrade"), 1);
    }

    #[test]
    fn refused_password_is_tried_only_once() {
        refused_once(false);
        refused_once(true);
    }

    /// `sealed`: the refusal comes encrypted, as the other answers do.
    fn refused_once(sealed: bool) {
        // Answers like a router that rejects the password.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let logins = Arc::new(Mutex::new(0));
        let seen = logins.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let mut length = 0;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    if header.trim_end().is_empty() {
                        break;
                    }
                    if let Some(v) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap();
                    }
                }
                let mut request = vec![0; length];
                reader.read_exact(&mut request).unwrap();
                let body = if line.contains("form=keys") {
                    json!({"success": true, "data": {"password": [PASS_MODULUS, "010001"]}})
                } else if line.contains("form=auth") {
                    json!({"success": true, "data": {"seq": "7", "key": [SIGN_MODULUS, "010001"]}})
                } else {
                    *seen.lock().unwrap() += 1;
                    let sign = form_value(&String::from_utf8(request).unwrap(), "sign");
                    let sign = String::from_utf8(rsa_open(&sign, SIGN_MODULUS, SIGN_PRIVATE)).unwrap();
                    let field = |name: &str| -> [u8; 16] { form_value(&sign, name).as_bytes().try_into().unwrap() };
                    let aes = AesKey { key: field("k"), iv: field("i") };
                    let no = json!({"success": false, "errorcode": "login failed", "data": {"failureCount": 1, "attemptsAllowed": 9}});
                    if sealed {
                        json!({"data": aes.encrypt(&no.to_string())})
                    } else {
                        no
                    }
                };
                let text = body.to_string();
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
            }
        });
        let config = Config { host, user: String::new(), password: PASSWORD.into() };
        let mut tp = TpLink::new(&config).unwrap();
        for _ in 0..3 {
            let error = tp.poll().err().unwrap();
            assert!(error.contains("check the password") && error.contains("9 attempts"), "{error}");
            assert!(!error.contains(PASSWORD));
        }
        assert_eq!(*logins.lock().unwrap(), 1);
    }

    #[test]
    fn says_when_the_firmware_is_not_supported() {
        let error = |router| connect(&serve(router).0).unwrap().poll().err().unwrap();
        assert!(error(Router { password_key: Some("f".repeat(512)), ..Router::default() }).contains("2048-bit"));
        assert!(error(Router { password_key: Some("nonsense".into()), ..Router::default() }).contains("does not support"));
        assert!(error(Router { redirect: true, ..Router::default() }).contains("HTTPS"));
    }

    #[test]
    fn checks_the_config() {
        let config = |host: &str, password: &str| Config { host: host.into(), user: String::new(), password: password.into() };
        assert!(TpLink::new(&config("https://192.0.2.1", "x")).is_err());
        assert!(TpLink::new(&config("192.0.2.1/path", "x")).is_err());
        assert!(TpLink::new(&config("192.0.2.1", "")).is_err());
        assert_eq!(TpLink::new(&config("http://192.0.2.1/", "x")).unwrap().base, "http://192.0.2.1");
    }

    /// Fixed results from `openssl enc` and `md5`, so both ends here cannot share one mistake.
    #[test]
    fn matches_other_implementations() {
        let aes = AesKey { key: *b"0123456789abcdef", iv: *b"fedcba9876543210" };
        assert_eq!(aes.encrypt("operation=read"), "2cnBgf1bNqYcBaTkbS8xQw==");
        assert_eq!(hex(&Md5::digest("adminexample-pass")), "4daeaf1c941f1e63cab59bb1872aac34");
    }
}
