//! The head of an HTTP/1 message.
use super::{clean, Parser, MAX_NAME, MAX_TEXT};
use crate::traffic::Proto;

/// Headers shown as they are. `Host` is handled apart: it names the server.
const SHOWN: [(&str, &str); 6] = [
    ("user-agent", "User-Agent"),
    ("content-type", "Content-Type"),
    ("content-length", "Content-Length"),
    ("server", "Server"),
    ("location", "Location"),
    ("referer", "Referer"),
];
/// Headers that carry secrets: only that they are there.
const SECRET: [(&str, &str); 3] = [("authorization", "Authorization"), ("cookie", "Cookie"), ("set-cookie", "Set-Cookie")];

impl Parser<'_> {
    pub(super) fn http(&mut self, at: usize, request: bool) {
        let data = self.rest(at);
        let head = data.get(..data.len().min(8192)).unwrap_or(data);
        let mut lines = head.split(|&b| b == b'\n').take(64).map(|l| l.strip_suffix(b"\r").unwrap_or(l));
        let Some(first) = lines.next() else { return };
        // Not every "GET " is HTTP.
        if request && !first.windows(7).any(|w| w == b"HTTP/1.") {
            return;
        }
        self.d.proto = Proto::Http;
        self.layer("HTTP", at, self.f.len());
        let line = clean(first, MAX_TEXT);
        self.field(if request { "Request line" } else { "Status line" }, &line, at, at + first.len());
        let mut words = line.split(' ');
        let (a, b) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
        if request {
            self.field("Method", a, at, at + a.len());
            self.field("URI", b, at + a.len() + 1, at + a.len() + 1 + b.len());
        } else {
            let code: Option<u16> = b.parse().ok().filter(|c| (100..600).contains(c));
            if let Some(code) = code {
                self.field("Status code", code, at + a.len() + 1, at + a.len() + 4);
                self.d.problem = code >= 400;
            }
        }
        self.d.info = line;
        let mut pos = at;
        let mut length = first.len();
        for header in lines {
            // Skip the previous line and its line break.
            pos += length + if self.u8(pos + length) == Some(b'\r') { 2 } else { 1 };
            length = header.len();
            if header.is_empty() {
                break;
            }
            let Some(colon) = header.iter().position(|&b| b == b':') else { continue };
            let (key, value) = header.split_at(colon);
            // A line without its end may be cut short, and half a name is a wrong name.
            if !matches!(self.u8(pos + length), Some(b'\r' | b'\n')) {
                continue;
            }
            let value = value.get(1..).unwrap_or_default().trim_ascii();
            let is = |name: &str| key.eq_ignore_ascii_case(name.as_bytes());
            if let Some((_, name)) = SHOWN.iter().find(|h| is(h.0)) {
                self.field(name, clean(value, MAX_TEXT), pos, pos + length);
            } else if let Some((_, name)) = SECRET.iter().find(|h| is(h.0)) {
                self.field(name, "present (not shown)", pos, pos + length);
            } else if request && is("host") {
                let host = clean(value, MAX_NAME).to_ascii_lowercase();
                self.field("Host", &host, pos, pos + length);
                let name = match host.strip_prefix('[') {
                    Some(v6) => v6.split(']').next(),
                    None => host.split(':').next(),
                };
                self.d.server_name = name.filter(|n| !n.is_empty()).map(str::to_string);
            }
        }
    }

    /// The first line both ends of an SSH connection send.
    pub(super) fn ssh(&mut self, at: usize) {
        let data = self.rest(at);
        let line = data.split(|&b| b == b'\r' || b == b'\n').next().unwrap_or_default();
        self.d.proto = Proto::Ssh;
        self.layer("SSH", at, self.f.len());
        let banner = clean(line, MAX_TEXT);
        self.field("Banner", &banner, at, at + line.len());
        self.d.info = banner;
    }
}
