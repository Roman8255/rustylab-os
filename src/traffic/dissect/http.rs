//! The head of an HTTP/1 message.
use super::{clean, Parser, MAX_NAME, MAX_TEXT};
use crate::traffic::Proto;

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
            let whole = matches!(self.u8(pos + length), Some(b'\r' | b'\n'));
            if !request || !whole || !key.eq_ignore_ascii_case(b"host") {
                continue;
            }
            let host = clean(value.get(1..).unwrap_or_default().trim_ascii(), MAX_NAME).to_ascii_lowercase();
            self.field("Host", &host, pos, pos + length);
            let name = match host.strip_prefix('[') {
                Some(v6) => v6.split(']').next(),
                None => host.split(':').next(),
            };
            self.d.server_name = name.filter(|n| !n.is_empty()).map(str::to_string);
        }
    }
}
