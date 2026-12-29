//! Turns the bytes of one Ethernet frame into [`Decoded`]. Never panics, whatever the input.
//!
//! All offsets are positions in the frame, so field ranges are right by construction.
//! `Parser::f` is cut to the IP and UDP lengths as they become known, which keeps the
//! Ethernet padding out of the payload. A header that is cut short ends the parsing
//! (`?`) and leaves everything understood up to there.
//!
//! `server_name` is set from the question of unicast DNS (queries and responses), the
//! TLS ClientHello and the HTTP Host header. mDNS questions are service discovery, not
//! places somebody visits, so they do not count.
//!
//! [`dissect`] gives the summary that is kept with every packet. The layer tree of the
//! detail view is large, so it is not kept: [`layers`] reads the frame again.
//! Each protocol family is a file of its own with further `impl Parser` blocks.
mod dhcp;
mod dns;
mod http;
mod igmp;
mod ip;
mod ja4;
mod link;
mod mqtt;
mod nbns;
mod ndp;
mod ntp;
mod quic;
mod ssdp;
mod stun;
mod tls;
mod transport;
mod x509;

use super::{Decoded, Field, Layer};
use std::fmt::Display;
use std::net::{Ipv4Addr, Ipv6Addr};

const MAX_NAME: usize = 253;
const MAX_TEXT: usize = 120;
/// Longest text of a list field (cipher suites, extensions, names).
const MAX_LIST: usize = 1000;

/// Items joined with `, `; what does not fit in [`MAX_LIST`] is left out and marked.
fn join(items: impl IntoIterator<Item = String>) -> String {
    let mut out = String::new();
    for item in items {
        if out.len() + item.len() + 2 > MAX_LIST {
            out.push_str(", ...");
            break;
        }
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str(&item);
    }
    out
}

/// What the frame is, without the layer tree.
pub fn dissect(frame: &[u8]) -> Decoded {
    parse(frame, None).d
}

/// The layers of the frame with their fields, for the detail view.
pub fn layers(frame: &[u8]) -> Vec<Layer> {
    parse(frame, Some(Vec::new())).layers.unwrap_or_default()
}

/// The server name in the start of a TCP stream: a ClientHello that is one TLS record,
/// or the head of an HTTP request. Half a name is never returned.
pub(crate) fn server_name(stream: &[u8]) -> Option<String> {
    let mut p = Parser { f: stream, ip_end: None, d: Decoded::default(), layers: None, over_quic: false };
    if stream.first() == Some(&22) {
        let _ = p.tls(0);
    } else {
        p.http(0, true);
    }
    p.d.server_name
}

fn parse(frame: &[u8], layers: Option<Vec<Layer>>) -> Parser<'_> {
    let mut p = Parser { f: frame, ip_end: None, d: Decoded::default(), layers, over_quic: false };
    // `None` only means "the frame ended early".
    let _ = p.ethernet();
    p
}

/// Printable ASCII only, at most `max` characters.
fn clean(b: &[u8], max: usize) -> String {
    b.iter().take(max).map(|&c| if (0x20..0x7f).contains(&c) { c as char } else { '.' }).collect()
}

fn mac(b: [u8; 6]) -> String {
    let [a, b1, c, d, e, f] = b;
    format!("{a:02X}:{b1:02X}:{c:02X}:{d:02X}:{e:02X}:{f:02X}")
}

fn hex(b: &[u8]) -> String {
    b.iter().take(20).map(|c| format!("{c:02x}")).collect()
}

struct Parser<'a> {
    f: &'a [u8],
    /// Where the IP packet ends on the wire, which a short capture may not reach.
    ip_end: Option<usize>,
    d: Decoded,
    /// `None` when nobody asked for the layer tree.
    layers: Option<Vec<Layer>>,
    /// The handshake came out of QUIC, not over TCP.
    over_quic: bool,
}

impl<'a> Parser<'a> {
    fn bytes(&self, at: usize, n: usize) -> Option<&'a [u8]> {
        self.f.get(at..at.checked_add(n)?)
    }
    fn arr<const N: usize>(&self, at: usize) -> Option<[u8; N]> {
        self.bytes(at, N)?.try_into().ok()
    }
    fn u8(&self, at: usize) -> Option<u8> {
        self.f.get(at).copied()
    }
    fn u16(&self, at: usize) -> Option<u16> {
        self.arr(at).map(u16::from_be_bytes)
    }
    fn u32(&self, at: usize) -> Option<u32> {
        self.arr(at).map(u32::from_be_bytes)
    }
    fn ip4(&self, at: usize) -> Option<Ipv4Addr> {
        self.arr::<4>(at).map(Ipv4Addr::from)
    }
    fn ip6(&self, at: usize) -> Option<Ipv6Addr> {
        self.arr::<16>(at).map(Ipv6Addr::from)
    }
    fn rest(&self, at: usize) -> &'a [u8] {
        self.f.get(at..).unwrap_or_default()
    }
    /// Nothing past `end` belongs to the packet.
    fn cut(&mut self, end: usize) {
        if let Some(f) = self.f.get(..end) {
            self.f = f;
        }
    }
    fn range(&self, a: usize, b: usize) -> (usize, usize) {
        let b = b.min(self.f.len());
        (a.min(b), b)
    }
    fn layer(&mut self, name: &'static str, a: usize, b: usize) {
        let range = self.range(a, b);
        if let Some(l) = &mut self.layers {
            l.push(Layer { name, range, fields: Vec::new() });
        }
    }
    /// Adds a field to the newest layer.
    fn field(&mut self, name: &'static str, value: impl Display, a: usize, b: usize) {
        let range = self.range(a, b);
        if let Some(l) = self.layers.as_mut().and_then(|l| l.last_mut()) {
            l.fields.push(Field { name, value: value.to_string(), range });
        }
    }
    /// Sets where the newest layer ends, once its header length is known.
    fn extend(&mut self, a: usize, b: usize) {
        let range = self.range(a, b);
        if let Some(l) = self.layers.as_mut().and_then(|l| l.last_mut()) {
            l.range = range;
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
