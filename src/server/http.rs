//! The small HTTP/1.1 server side: requests, answers, the password.

use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;

pub(super) struct Request {
    pub(super) method: String,
    pub(super) path: String,
    pub(super) auth: Option<String>,
    pub(super) json: bool,
    pub(super) body: Vec<u8>,
}

pub(super) fn read_request(stream: &TcpStream) -> Option<Request> {
    let mut r = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    r.by_ref().take(4096).read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next()?.to_string(), parts.next()?.to_string());
    let (mut auth, mut json_ct, mut len) = (None, false, 0usize);
    for _ in 0..64 {
        let mut h = String::new();
        r.by_ref().take(8192).read_line(&mut h).ok()?;
        let h = h.trim_end();
        if h.is_empty() {
            let mut body = vec![0u8; len.min(8192)];
            if len > 8192 {
                return None;
            }
            r.read_exact(&mut body).ok()?;
            return Some(Request { method, path, auth, json: json_ct, body });
        }
        let (k, v) = h.split_once(':')?;
        let v = v.trim();
        match k.to_lowercase().as_str() {
            "authorization" => auth = Some(v.to_string()),
            "content-type" => json_ct = v.to_lowercase().starts_with("application/json"),
            "content-length" => len = v.parse().ok()?,
            _ => {}
        }
    }
    None
}

pub(super) fn respond(mut s: &TcpStream, code: u16, ctype: &str, body: &[u8], extra: &str) {
    let reason = match code { 200 => "OK", 400 => "Bad Request", 401 => "Unauthorized", 404 => "Not Found", 415 => "Unsupported Media Type", 500 => "Internal Server Error", _ => "Error" };
    let head = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nContent-Security-Policy: default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self'; img-src 'self' data:\r\nConnection: close\r\n{extra}\r\n",
        body.len()
    );
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body);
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
    pub(super) const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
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
