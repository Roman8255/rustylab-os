//! SSDP (UPnP discovery): HTTP-like text over UDP.
use super::{clean, Parser, MAX_TEXT};
use crate::traffic::Proto;

const HEADERS: [(&str, &str); 8] = [
    ("host", "Host"),
    ("man", "MAN"),
    ("st", "Search target"),
    ("nt", "Notification type"),
    ("nts", "Notification sub type"),
    ("usn", "USN"),
    ("server", "Server"),
    ("location", "Location"),
];

impl Parser<'_> {
    pub(super) fn ssdp(&mut self, at: usize) {
        let data = self.rest(at);
        let start = [&b"M-SEARCH "[..], b"NOTIFY ", b"HTTP/1.1 "].iter().any(|s| data.starts_with(s));
        if !start {
            return;
        }
        self.d.proto = Proto::Ssdp;
        self.layer("SSDP", at, self.f.len());
        let mut pos = at;
        for (i, raw) in data.split(|&b| b == b'\n').take(32).enumerate() {
            let line = raw.strip_suffix(b"\r").unwrap_or(raw);
            let end = pos + line.len();
            if i == 0 {
                let first = clean(line, MAX_TEXT);
                self.field("Start line", &first, pos, end);
                self.d.info = first;
            } else if let Some(colon) = line.iter().position(|&b| b == b':') {
                let (key, value) = line.split_at(colon);
                if let Some((_, name)) = HEADERS.iter().find(|h| key.eq_ignore_ascii_case(h.0.as_bytes())) {
                    let value = clean(value.get(1..).unwrap_or_default().trim_ascii(), MAX_TEXT);
                    if matches!(*name, "Search target" | "Notification type") && !value.is_empty() {
                        self.d.info = format!("{} {value}", self.d.info);
                    }
                    self.field(name, value, pos, end);
                }
            }
            pos += raw.len() + 1;
        }
    }
}
