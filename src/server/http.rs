//! The small HTTP/1.1 server side: requests, answers, the password.

use serde_json::Value;
use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Connections handled at once; more are turned away. Each one costs a thread, and all this
/// happens before the password is known.
pub(super) const MAX_OPEN: usize = 32;
pub(super) const MAX_OPEN_EACH: usize = 16;
/// A whole request has to arrive within this time, however slowly it trickles.
pub(super) const READ_TIME: Duration = Duration::from_secs(10);
/// A whole answer has to be taken within this time (a capture download is up to 8 MB), and
/// each piece of it within `WRITE_STALL`.
const WRITE_TIME: Duration = Duration::from_secs(60);
const WRITE_STALL: Duration = Duration::from_secs(10);
/// The console is a few megabytes and also has to get through a weak Wi-Fi.
const FILE_TIME: Duration = Duration::from_secs(300);

/// What a page may run: scripts only as files of our own.
const SCRIPTS: &str = "'self'";
/// The console besides needs WebAssembly. This does not allow `eval` of text.
const SCRIPTS_AND_WASM: &str = "'self' 'wasm-unsafe-eval'";
const NOT_KEPT: &str = "no-store";
/// For addresses that carry a version: another content has another address.
const KEPT: &str = "private, max-age=31536000, immutable";
const MAX_BODY: usize = 8192;
/// Lists of file names are longer; read only after the password was checked (`server::mod`).
pub(super) const MAX_LIST_BODY: usize = 256 << 10;
/// An upload may take long, but never stand still.
const UPLOAD_TIME: Duration = Duration::from_secs(6 * 3600);
const UPLOAD_STALL: Duration = Duration::from_secs(30);
/// The LAN speed test sends data only to be counted: read in pieces and thrown away.
pub(super) const LAN_UP: &str = "/api/lan-speed/up";
pub(super) const LAN_UP_MAX: u64 = 4 << 20;

pub(super) struct Request {
    pub(super) method: String,
    pub(super) path: String,
    pub(super) auth: Option<String>,
    pub(super) host: Option<String>,
    pub(super) origin: Option<String>,
    pub(super) json: bool,
    /// `Content-Type: application/octet-stream`, what an upload has to say. No web page of
    /// another origin can send it without asking first.
    pub(super) binary: bool,
    pub(super) range: Option<String>,
    /// `Content-Length`.
    pub(super) len: u64,
    /// Empty while the body is longer than `MAX_BODY`: see `Incoming`.
    pub(super) body: Vec<u8>,
}

/// Counts open connections, all and per address, so that one device cannot take every place.
/// A place is given back when its `Slot` is dropped, whatever happens.
#[derive(Default)]
pub(super) struct Slots(Arc<Mutex<HashMap<IpAddr, usize>>>);

pub(super) struct Slot(Arc<Mutex<HashMap<IpAddr, usize>>>, IpAddr);

impl Slots {
    pub(super) fn take(&self, from: IpAddr) -> Option<Slot> {
        let from = from.to_canonical();
        let mut open = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mine = open.get(&from).copied().unwrap_or(0);
        // a proxy on the router itself speaks for many devices
        let most = if from.is_loopback() { MAX_OPEN } else { MAX_OPEN_EACH };
        if mine >= most || open.values().sum::<usize>() >= MAX_OPEN {
            return None;
        }
        open.insert(from, mine + 1);
        Some(Slot(self.0.clone(), from))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut open = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match open.get_mut(&self.1) {
            Some(n) if *n > 1 => *n -= 1,
            _ => {
                open.remove(&self.1);
            }
        }
    }
}

/// A connection that is given up at one moment, not after each read or write anew.
struct Until<'a> {
    stream: &'a TcpStream,
    end: Instant,
    /// Longest wait for a single piece.
    stall: Duration,
}

impl Until<'_> {
    fn left(&self) -> std::io::Result<Option<Duration>> {
        let left = self.end.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(std::io::ErrorKind::TimedOut.into()) } else { Ok(Some(left.min(self.stall))) }
    }
}

impl Read for Until<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.stream.set_read_timeout(self.left()?)?;
        let mut stream = self.stream;
        stream.read(buf)
    }
}

impl Write for Until<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.stream.set_write_timeout(self.left()?)?;
        let mut stream = self.stream;
        stream.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// One line without its end. `None` when it is too long, cut off or not text.
fn line(r: &mut impl BufRead, max: u64) -> Option<String> {
    let mut l = String::new();
    r.take(max).read_line(&mut l).ok()?;
    l.ends_with('\n').then(|| l.trim_end().to_string())
}

/// What of a request is still on the wire.
pub(super) struct Incoming<'a>(BufReader<Until<'a>>);

impl Incoming<'_> {
    /// Reads a long body that was not read with the head.
    pub(super) fn body(&mut self, req: &mut Request) -> bool {
        if req.len <= MAX_BODY as u64 {
            return true;
        }
        if req.len > MAX_LIST_BODY as u64 {
            return false;
        }
        req.body = vec![0; req.len as usize];
        self.0.read_exact(&mut req.body).is_ok()
    }

    /// Reads `len` bytes and throws them away (the LAN speed test).
    pub(super) fn discard(&mut self, len: u64) -> bool {
        std::io::copy(&mut (&mut self.0 as &mut dyn Read).take(len), &mut std::io::sink()).is_ok_and(|got| got == len)
    }

    /// The body as a stream of at most `Content-Length` bytes, for an upload. The caller has to
    /// compare the count: a connection that ends early looks like the end of the body.
    pub(super) fn upload(&mut self, len: u64) -> std::io::Take<&mut dyn Read> {
        let until = self.0.get_mut();
        (until.end, until.stall) = (Instant::now() + UPLOAD_TIME, UPLOAD_STALL);
        // never read with the head, see `read_request`
        (&mut self.0 as &mut dyn Read).take(len)
    }
}

/// Takes what a refused upload still sends, so that the answer is not lost with the connection.
pub(super) fn swallow(stream: &TcpStream) {
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut s = Until { stream, end: Instant::now() + READ_TIME, stall: Duration::from_secs(2) };
    let _ = std::io::copy(&mut Read::take(&mut s, 64 << 20), &mut std::io::sink());
}

pub(super) fn read_request(stream: &TcpStream, time: Duration) -> Option<(Request, Incoming<'_>)> {
    let mut r = BufReader::new(Until { stream, end: Instant::now() + time, stall: time });
    // a deep folder's name is long once it is percent-encoded
    let first = line(&mut r, 8192)?;
    let mut parts = first.split_whitespace();
    let (method, path) = (parts.next()?.to_string(), parts.next()?.to_string());
    let (mut auth, mut host, mut origin, mut json, mut len) = (None, None, None, false, None);
    let (mut binary, mut range) = (false, None);
    for _ in 0..64 {
        let h = line(&mut r, 8192)?;
        if h.is_empty() {
            let len: u64 = len.unwrap_or(0);
            let mut body = Vec::new();
            if len <= MAX_BODY as u64 && !binary {
                body = vec![0u8; len as usize];
                r.read_exact(&mut body).ok()?;
            }
            // an upload stays on the wire, however short, until the password was checked
            let req = Request { method, path, auth, host, origin, json, binary, range, len, body };
            return Some((req, Incoming(r)));
        }
        let (k, v) = h.split_once(':')?;
        let v = v.trim();
        // two different answers to "who is asked" or "who asks" are no answer
        let once = |slot: &mut Option<String>| slot.replace(v.to_string()).is_none().then_some(());
        match k.to_lowercase().as_str() {
            "authorization" => auth = Some(v.to_string()),
            "host" => once(&mut host)?,
            "origin" => once(&mut origin)?,
            "content-type" => {
                let v = v.to_lowercase();
                (json, binary) = (v.starts_with("application/json"), v.starts_with("application/octet-stream"));
            }
            "content-length" => {
                if len.replace(v.parse().ok()?).is_some() {
                    return None;
                }
            }
            // not spoken here, and guessing where such a body ends would be worse
            "transfer-encoding" => return None,
            "range" => range = Some(v.to_string()),
            _ => {}
        }
    }
    None
}

/// Whether a request names this very machine: `localhost`, `127.0.0.1` or `[::1]`, any port.
/// A web page that points its own name at 127.0.0.1 (DNS rebinding) still sends its own name.
pub(super) fn is_loopback_name(host: Option<&str>) -> bool {
    let Some(host) = host else { return false };
    let port = |p: &str| p.is_empty() || p.strip_prefix(':').is_some_and(|p| p.parse::<u16>().is_ok());
    let host = host.to_ascii_lowercase();
    ["localhost", "127.0.0.1", "[::1]"].iter().any(|n| host.strip_prefix(n).is_some_and(port))
}

/// Whether a POST comes from our own page. Programs send no Origin; browsers always do.
/// The scheme is not compared: a TLS proxy in front makes it `https`.
pub(super) fn same_origin(origin: Option<&str>, host: Option<&str>) -> bool {
    let Some(origin) = origin else { return true };
    let name = origin.strip_prefix("http://").or_else(|| origin.strip_prefix("https://"));
    name.zip(host).is_some_and(|(o, h)| !o.is_empty() && o.eq_ignore_ascii_case(h))
}

fn head(code: u16, ctype: &str, len: usize, extra: &str) -> String {
    head_with(code, ctype, len as u64, extra, NOT_KEPT, SCRIPTS)
}

fn head_with(code: u16, ctype: &str, len: u64, extra: &str, cache: &str, scripts: &str) -> String {
    let reason = match code { 200 => "OK", 202 => "Accepted", 206 => "Partial Content", 409 => "Conflict", 413 => "Content Too Large", 416 => "Range Not Satisfiable", 400 => "Bad Request", 401 => "Unauthorized", 403 => "Forbidden", 404 => "Not Found", 415 => "Unsupported Media Type", 429 => "Too Many Requests", 500 => "Internal Server Error", 503 => "Service Unavailable", _ => "Error" };
    format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {len}\r\nCache-Control: {cache}\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nContent-Security-Policy: default-src 'self'; style-src 'self' 'unsafe-inline'; script-src {scripts}; img-src 'self' data:\r\nConnection: close\r\n{extra}\r\n"
    )
}

pub(super) fn respond(stream: &TcpStream, code: u16, ctype: &str, body: &[u8], extra: &str) {
    let mut s = Until { stream, end: Instant::now() + WRITE_TIME, stall: WRITE_STALL };
    let _ = s.write_all(head(code, ctype, body.len(), extra).as_bytes()).and_then(|()| s.write_all(body));
}

/// A file of the console, sent piece by piece: it is never whole in the memory of the router.
pub(super) fn respond_file(stream: &TcpStream, ctype: &str, file: std::fs::File, len: u64, zipped: bool, keep: bool) {
    let mut s = Until { stream, end: Instant::now() + FILE_TIME, stall: WRITE_STALL };
    let extra = if zipped { "Content-Encoding: gzip\r\n" } else { "" };
    let head = head_with(200, ctype, len, extra, if keep { KEPT } else { NOT_KEPT }, SCRIPTS_AND_WASM);
    // a file that is being replaced ends the connection early, which the browser notices
    let _ = s.write_all(head.as_bytes()).and_then(|()| std::io::copy(&mut file.take(len), &mut s));
}

/// One part of a file: `bytes=a-b`, `bytes=a-` or `bytes=-n` of `len` bytes, as (first, count).
/// `Ok(None)`: send all of it (no range, or several, which we need not serve). `Err`: outside.
pub(super) fn byte_range(header: Option<&str>, len: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(spec) = header.and_then(|h| h.strip_prefix("bytes=")).filter(|s| !s.contains(',')) else { return Ok(None) };
    let Some((a, b)) = spec.split_once('-') else { return Ok(None) };
    let digits = |s: &str| s.parse::<u64>().ok();
    let (first, last) = match (a.trim(), b.trim()) {
        ("", n) => match digits(n) {
            Some(n) if n > 0 && len > 0 => (len.saturating_sub(n), len - 1),
            Some(_) => return Err(()),
            None => return Ok(None),
        },
        (a, b) => match (digits(a), if b.is_empty() { Some(u64::MAX) } else { digits(b) }) {
            (Some(a), Some(b)) if a <= b => {
                if a >= len {
                    return Err(());
                }
                (a, b.min(len - 1))
            }
            _ => return Ok(None),
        },
    };
    Ok(Some((first, last - first + 1)))
}

/// A file of a share as a download, the whole of it or one range; `head_only` for `HEAD`.
/// `name` is only used percent-encoded.
pub(super) fn respond_download(stream: &TcpStream, mut file: std::fs::File, len: u64, name: &str, range: Option<&str>, head_only: bool) {
    let (code, first, count) = match byte_range(range, len) {
        Ok(None) => (200, 0, len),
        Ok(Some((first, count))) => (206, first, count),
        Err(()) => return respond(stream, 416, "text/plain", b"", &format!("Content-Range: bytes */{len}\r\n")),
    };
    let encoded: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"._-".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let mut extra = format!("Accept-Ranges: bytes\r\nContent-Disposition: attachment; filename*=UTF-8''{encoded}\r\n");
    if code == 206 {
        extra.push_str(&format!("Content-Range: bytes {first}-{}/{len}\r\n", first + count - 1));
    }
    // no deadline for the whole of it, a large file takes long; standing still ends it
    let mut s = Until { stream, end: Instant::now() + UPLOAD_TIME, stall: UPLOAD_STALL };
    let head = head_with(code, "application/octet-stream", count, &extra, NOT_KEPT, "'none'");
    if s.write_all(head.as_bytes()).is_ok() && !head_only && file.seek(SeekFrom::Start(first)).is_ok() {
        let _ = std::io::copy(&mut file.take(count), &mut s);
    }
}

/// Turns a connection away without reading it and without waiting for it.
pub(super) fn turn_away(stream: TcpStream) {
    let body = br#"{"error":"too many open connections, try again"}"#;
    let mut answer = head(503, "application/json", body.len(), "Retry-After: 1\r\n").into_bytes();
    answer.extend_from_slice(body);
    if stream.set_nonblocking(true).is_ok() {
        let _ = (&stream).write(&answer);
    }
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

pub fn b64_encode(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for ch in data.chunks(3) {
        let n = (ch[0] as u32) << 16 | (*ch.get(1).unwrap_or(&0) as u32) << 8 | *ch.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= ch.len() { out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char) } else { out.push('=') }
        }
    }
    out
}

/// Compares without stopping at the first difference.
pub(super) fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

pub fn authorized(header: Option<&str>, password: &str) -> bool {
    if password.is_empty() {
        return true;
    }
    let Some(h) = header.and_then(|h| h.strip_prefix("Basic ")) else { return false };
    let Some(raw) = b64_decode(h.trim()) else { return false };
    let text = String::from_utf8_lossy(&raw).into_owned();
    match text.split_once(':') {
        Some((_, pw)) => same(pw.as_bytes(), password.as_bytes()),
        None => false,
    }
}

/// What to do with the password of a request.
#[derive(Debug, PartialEq)]
pub(super) enum Verdict {
    Right,
    Wrong,
    /// Not even looked at: this address guessed too often. Seconds to wait.
    Wait(u64),
}

/// Wrong passwords that cost nothing, the longest wait, and when an address is forgiven.
const FREE_GUESSES: u32 = 3;
pub(super) const MAX_WAIT: Duration = Duration::from_secs(30);
pub(super) const FORGIVE: Duration = Duration::from_secs(600);
pub(super) const MAX_GUESSERS: usize = 64;

struct Guesser {
    wrong: u32,
    last: Instant,
    not_before: Instant,
    /// Fingerprint of the latest wrong header.
    tried: u64,
}

/// Slows down guessing, for each address on its own. Nobody sleeps here: a guess that comes too
/// early is answered at once, so it holds no thread.
///
/// The same wrong password again is no new guess (a window left open with an old password asks
/// every second). A right password does not clear the count: behind a proxy everybody has one
/// address, and the owner's open page would give a guesser endless free tries.
#[derive(Default)]
pub(super) struct Guard {
    /// Whole addresses, not IPv6 networks: the devices of a home share one network, and one of
    /// them must not lock out the others.
    seen: HashMap<IpAddr, Guesser>,
    key: RandomState,
}

impl Guard {
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.seen.len()
    }

    /// The second value is true once per address, when it starts to be slowed down.
    pub(super) fn check(&mut self, from: IpAddr, header: Option<&str>, password: &str, now: Instant) -> (Verdict, bool) {
        if password.is_empty() {
            return (Verdict::Right, false);
        }
        // browsers always ask once without a password first
        let Some(header) = header else { return (Verdict::Wrong, false) };
        let from = from.to_canonical();
        let tried = self.key.hash_one(header);
        self.seen.retain(|_, g| now.saturating_duration_since(g.last) < FORGIVE);
        if let Some(g) = self.seen.get(&from) {
            if g.tried == tried {
                return (Verdict::Wrong, false);
            }
            let left = g.not_before.saturating_duration_since(now);
            if !left.is_zero() {
                return (Verdict::Wait(left.as_secs() + 1), false);
            }
        }
        if authorized(Some(header), password) {
            return (Verdict::Right, false);
        }
        if self.seen.len() >= MAX_GUESSERS && !self.seen.contains_key(&from) {
            // the one that guessed least, and of those the one quiet for longest
            if let Some(ip) = self.seen.iter().min_by_key(|(_, g)| (g.wrong, g.last)).map(|(ip, _)| *ip) {
                self.seen.remove(&ip);
            }
        }
        let g = self.seen.entry(from).or_insert(Guesser { wrong: 0, last: now, not_before: now, tried });
        g.wrong = g.wrong.saturating_add(1);
        (g.last, g.tried) = (now, tried);
        if g.wrong >= FREE_GUESSES {
            let wait = Duration::from_secs(1 << (g.wrong - FREE_GUESSES).min(5)).min(MAX_WAIT);
            g.not_before = now + wait;
        }
        (Verdict::Wrong, g.wrong == FREE_GUESSES)
    }
}

/// Decodes `%xx` and `+`. `None` for a broken escape or bytes that are not UTF-8.
pub(super) fn percent_decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    let hex = |b: Option<u8>| (b? as char).to_digit(16);
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'+' => b' ',
            b'%' => (hex(bytes.next())? * 16 + hex(bytes.next())?) as u8,
            b => b,
        });
    }
    String::from_utf8(out).ok()
}

pub(super) fn parse_query(q: &str) -> Option<HashMap<String, String>> {
    q.split('&')
        .filter(|p| !p.is_empty())
        .take(16)
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            Some((percent_decode(k)?, percent_decode(v)?))
        })
        .collect()
}

pub(super) fn number<T: std::str::FromStr>(q: &HashMap<String, String>, key: &str) -> Result<Option<T>, (u16, String)> {
    match q.get(key) {
        None => Ok(None),
        Some(v) => v.parse().map(Some).map_err(|_| (400, format!("bad {key}"))),
    }
}

pub(super) struct Reply {
    pub(super) ctype: &'static str,
    pub(super) body: Vec<u8>,
    pub(super) extra: String,
}

impl Reply {
    pub(super) fn json(v: Value) -> Reply {
        Reply { ctype: "application/json", body: v.to_string().into_bytes(), extra: String::new() }
    }
}
