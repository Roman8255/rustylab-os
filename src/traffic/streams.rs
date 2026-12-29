//! TCP streams.
//!
//! [`Heads`] puts together the first bytes of each stream while packets arrive, so a
//! server name split over several segments (a ClientHello with a post-quantum key share
//! does not fit into one) is still found. It is small and bounded whatever arrives.
use super::dissect::server_name;
use super::{CryptoParts, TcpSeg};
use std::collections::HashMap;
use std::net::IpAddr;

pub const FIN: u8 = 0x01;
pub const SYN: u8 = 0x02;
pub const RST: u8 = 0x04;
pub const ACK: u8 = 0x10;

/// Streams watched at once; the one watched longest makes room.
pub const MAX_HEADS: usize = 128;
/// Most bytes looked at from the start of a stream.
pub const HEAD_BYTES: usize = 16 * 1024;
/// Most bytes held for all streams together.
pub const HEADS_BYTES: usize = 512 * 1024;
/// Separate pieces one stream may wait with.
const MAX_SPANS: usize = 16;
/// The same for a QUIC handshake, which some clients cut up on purpose.
const MAX_QUIC_SPANS: usize = 48;

pub type End = (IpAddr, u16);

/// The start of one direction of a connection.
struct Head {
    /// Sequence number of the first byte of the stream.
    base: u32,
    buf: Vec<u8>,
    /// Which parts of `buf` have arrived: sorted, not touching.
    have: Vec<(usize, usize)>,
    age: u64,
}

#[derive(Default)]
pub struct Heads {
    map: HashMap<(End, End), Head>,
    /// Bytes allocated by all buffers.
    bytes: usize,
    clock: u64,
}

/// What the start of a stream says.
#[derive(Debug, PartialEq)]
enum Verdict {
    Name(String),
    /// There is no name to find.
    Never,
    More,
}

const METHODS: [&[u8]; 8] = [b"GET ", b"POST ", b"HEAD ", b"PUT ", b"DELETE ", b"OPTIONS ", b"PATCH ", b"CONNECT "];

/// Could be the beginning of an HTTP request, as far as it goes.
fn may_be_request(b: &[u8]) -> bool {
    METHODS.iter().any(|m| m.iter().zip(b).all(|(a, b)| a == b))
}

/// Looks like a ClientHello record or an HTTP request from its first byte on.
fn starts_a_stream(b: &[u8]) -> bool {
    matches!(b, [22, 3, 0..=4, _, _, 1, ..]) || METHODS.iter().any(|m| b.starts_with(m))
}

/// The ClientHello of the records at the start of `b`, as far as it has arrived.
fn hello(b: &[u8]) -> Verdict {
    let mut message = Vec::new();
    let mut rest = b;
    let mut other = false;
    while let [kind, _, _, hi, lo, body @ ..] = rest {
        if *kind != 22 {
            other = true;
            break;
        }
        let n = usize::from(u16::from_be_bytes([*hi, *lo]));
        message.extend_from_slice(body.get(..n).unwrap_or(body));
        rest = body.get(n..).unwrap_or_default();
    }
    if message.first().is_some_and(|&t| t != 1) {
        return Verdict::Never;
    }
    let Some(&[_, a, b1, c]) = message.get(..4) else { return if other { Verdict::Never } else { Verdict::More } };
    let total = 4 + (usize::from(a) << 16 | usize::from(b1) << 8 | usize::from(c));
    let whole = message.len() >= total;
    message.truncate(total);
    // Back into one record, which is what the dissector reads.
    let length = u16::try_from(message.len()).unwrap_or(u16::MAX).to_be_bytes();
    let mut record = vec![22, 3, 1, length[0], length[1]];
    record.append(&mut message);
    match server_name(&record) {
        Some(name) => Verdict::Name(name),
        None if whole || other => Verdict::Never,
        None => Verdict::More,
    }
}

fn verdict(prefix: &[u8]) -> Verdict {
    match prefix {
        [] => Verdict::More,
        [22] | [22, 3, ..] => hello(prefix),
        _ if may_be_request(prefix) => match server_name(prefix) {
            Some(name) => Verdict::Name(name),
            // The dissector reads no further than this either.
            None if prefix.len() >= 8192 || prefix.windows(4).any(|w| w == b"\r\n\r\n") || prefix.windows(2).any(|w| w == b"\n\n") => Verdict::Never,
            None => Verdict::More,
        },
        _ => Verdict::Never,
    }
}

impl Head {
    /// Keeps the bytes of `data` at `at` that have not arrived before.
    fn add(&mut self, at: usize, data: &[u8]) {
        let end = at.saturating_add(data.len()).min(HEAD_BYTES);
        if at >= end {
            return;
        }
        if self.buf.len() < end {
            self.buf.reserve_exact(end - self.buf.len());
            self.buf.resize(end, 0);
        }
        let mut pos = at;
        let (mut from, mut to) = (at, end);
        let mut kept = Vec::with_capacity(self.have.len() + 1);
        for &(a, b) in &self.have {
            if b < at || a > end {
                kept.push((a, b));
                continue;
            }
            // the gap before this piece
            fill(&mut self.buf, data, at, pos, a.min(end));
            pos = pos.max(b);
            (from, to) = (from.min(a), to.max(b));
        }
        fill(&mut self.buf, data, at, pos, end);
        kept.push((from, to));
        kept.sort_unstable();
        self.have = kept;
    }

    /// The bytes without a gap from the start of the stream.
    fn prefix(&self) -> &[u8] {
        match self.have.first() {
            Some(&(0, n)) => self.buf.get(..n).unwrap_or_default(),
            _ => &[],
        }
    }
}

/// Copies stream positions `a..b` from `data`, which starts at position `at`.
fn fill(buf: &mut [u8], data: &[u8], at: usize, a: usize, b: usize) {
    if a >= b {
        return;
    }
    let src = a.checked_sub(at).zip(b.checked_sub(at)).and_then(|(x, y)| data.get(x..y));
    if let (Some(dst), Some(src)) = (buf.get_mut(a..b), src) {
        dst.copy_from_slice(src);
    }
}

impl Heads {
    /// Takes in one segment; returns the server name once it can be read.
    pub fn push(&mut self, from: End, to: End, seg: &TcpSeg, payload: &[u8]) -> Option<String> {
        let key = (from, to);
        if seg.flags & RST != 0 {
            self.remove(&key);
            self.remove(&(to, from));
            return None;
        }
        let mut seq = seg.seq;
        if seg.flags & SYN != 0 {
            seq = seq.wrapping_add(1);
            // Only the side that opens the connection says a server name.
            if seg.flags & ACK != 0 {
                return None;
            }
            // The same number again is the same connection; another one starts over.
            if self.map.get(&key).is_none_or(|h| h.base != seq) {
                self.start(key, seq);
            }
        }
        if payload.is_empty() {
            return None;
        }
        if !self.map.contains_key(&key) {
            // The SYN was not seen.
            if !starts_a_stream(payload) {
                return None;
            }
            self.start(key, seq);
        }
        let head = self.map.get_mut(&key)?;
        // Sequence numbers wrap; the difference read as signed says before or after.
        let offset = seq.wrapping_sub(head.base) as i32;
        let (at, data) = match usize::try_from(offset) {
            Ok(at) => (at, payload),
            Err(_) => (0, payload.get(offset.unsigned_abs() as usize..).unwrap_or_default()),
        };
        let before = head.buf.capacity();
        head.add(at, data);
        self.bytes = self.bytes.saturating_add(head.buf.capacity().saturating_sub(before));
        let found = match verdict(head.prefix()) {
            Verdict::More if head.have.len() <= MAX_SPANS && head.prefix().len() < HEAD_BYTES => {
                self.shrink(&key);
                return None;
            }
            Verdict::Name(name) => Some(name),
            _ => None,
        };
        self.remove(&key);
        found
    }

    /// Takes in the handshake pieces of one QUIC Initial packet; returns the server name
    /// once it can be read.
    pub fn push_crypto(&mut self, from: End, to: End, crypto: &CryptoParts) -> Option<String> {
        let key = (from, to);
        if self.map.get(&key).is_none_or(|h| h.base != crypto.connection) {
            self.start(key, crypto.connection);
        }
        let head = self.map.get_mut(&key)?;
        let before = head.buf.capacity();
        crypto.parts.iter().for_each(|(at, data)| head.add(*at, data));
        self.bytes = self.bytes.saturating_add(head.buf.capacity().saturating_sub(before));
        let message = head.prefix();
        let verdict = match (message.first(), u16::try_from(message.len())) {
            (None, _) => Verdict::More,
            // as one TLS record, which is what `hello` reads
            (Some(1), Ok(n)) => hello(&[&[22, 3, 1][..], &n.to_be_bytes(), message].concat()),
            _ => Verdict::Never,
        };
        let found = match verdict {
            Verdict::More if head.have.len() <= MAX_QUIC_SPANS && message.len() < HEAD_BYTES => {
                self.shrink(&key);
                return None;
            }
            Verdict::Name(name) => Some(name),
            _ => None,
        };
        self.remove(&key);
        found
    }

    fn start(&mut self, key: (End, End), base: u32) {
        self.remove(&key);
        if self.map.len() >= MAX_HEADS {
            self.evict(&key);
        }
        self.clock += 1;
        self.map.insert(key, Head { base, buf: Vec::new(), have: Vec::new(), age: self.clock });
    }

    fn remove(&mut self, key: &(End, End)) {
        if let Some(h) = self.map.remove(key) {
            self.bytes = self.bytes.saturating_sub(h.buf.capacity());
        }
    }

    /// Forgets the oldest stream other than `keep`.
    fn evict(&mut self, keep: &(End, End)) -> bool {
        let oldest = self.map.iter().filter(|(k, _)| *k != keep).min_by_key(|(_, h)| h.age).map(|(k, _)| *k);
        if let Some(k) = oldest {
            self.remove(&k);
        }
        oldest.is_some()
    }

    fn shrink(&mut self, keep: &(End, End)) {
        while self.bytes > HEADS_BYTES && self.evict(keep) {}
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.bytes = 0;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::traffic::flows::Store;
    use crate::traffic::RawPacket;

    pub const HOME: [u8; 4] = [10, 0, 0, 20];
    pub const AWAY: [u8; 4] = [192, 0, 2, 7];

    /// An Ethernet frame with one TCP segment; `up` goes from the home device.
    pub fn frame(up: bool, ports: (u16, u16), seq: u32, ack: u32, flags: u8, window: u16, data: &[u8]) -> Vec<u8> {
        let (src, dst) = if up { (HOME, AWAY) } else { (AWAY, HOME) };
        let (sp, dp) = if up { ports } else { (ports.1, ports.0) };
        let mut f = vec![2, 0, 0, 0, 0, 1, 2, 0, 0, 0, 0, 2, 8, 0, 0x45, 0];
        f.extend((40 + data.len() as u16).to_be_bytes());
        f.extend([0, 1, 0x40, 0, 64, 6, 0, 0]);
        f.extend(src);
        f.extend(dst);
        f.extend(sp.to_be_bytes());
        f.extend(dp.to_be_bytes());
        f.extend(seq.to_be_bytes());
        f.extend(ack.to_be_bytes());
        f.extend([0x50, flags]);
        f.extend(window.to_be_bytes());
        f.extend([0; 4]);
        f.extend_from_slice(data);
        f
    }

    pub fn raw(data: Vec<u8>) -> RawPacket {
        RawPacket { ts_us: 0, orig_len: data.len() as u32, data }
    }

    fn extension(kind: u16, body: &[u8]) -> Vec<u8> {
        let mut e = kind.to_be_bytes().to_vec();
        e.extend((body.len() as u16).to_be_bytes());
        e.extend_from_slice(body);
        e
    }

    /// A ClientHello record with a large key share before the server name.
    pub fn client_hello(name: Option<&str>) -> Vec<u8> {
        let mut ext = extension(51, &[0x5a; 1216]);
        if let Some(name) = name {
            let mut sni = (name.len() as u16 + 3).to_be_bytes().to_vec();
            sni.push(0);
            sni.extend((name.len() as u16).to_be_bytes());
            sni.extend(name.bytes());
            ext.extend(extension(0, &sni));
        }
        let mut body = vec![3, 3];
        body.extend([7; 32]);
        body.extend([0, 0, 2, 0x13, 0x01, 1, 0]);
        body.extend((ext.len() as u16).to_be_bytes());
        body.extend(ext);
        let mut hs = vec![1, 0];
        hs.extend((body.len() as u16).to_be_bytes());
        hs.extend(body);
        let mut record = vec![22, 3, 1];
        record.extend((hs.len() as u16).to_be_bytes());
        record.extend(hs);
        record
    }

    const NAME: &str = "split.example.net";
    const PORTS: (u16, u16) = (51000, 443);

    /// The stream cut at `cuts`, each piece with its sequence number.
    fn pieces(isn: u32, data: &[u8], cuts: &[usize]) -> Vec<Vec<u8>> {
        let mut at = 0;
        cuts.iter()
            .copied()
            .chain([data.len()])
            .map(|end| {
                let f = frame(true, PORTS, isn.wrapping_add(1).wrapping_add(at as u32), 1, 0x18, 1000, &data[at..end]);
                at = end;
                f
            })
            .collect()
    }

    fn syn(isn: u32) -> Vec<u8> {
        frame(true, PORTS, isn, 0, SYN, 1000, &[])
    }

    fn name_after(frames: &[Vec<u8>]) -> Option<String> {
        let mut s = Store::default();
        for f in frames {
            s.push(raw(f.clone()));
        }
        s.flows().first().and_then(|f| f.name.clone())
    }

    #[test]
    fn a_name_in_the_second_segment_reaches_the_flow() {
        let hello = client_hello(Some(NAME));
        let p = pieces(100, &hello, &[1200]);
        // without reassembly there is nothing to see in either half
        assert!(crate::traffic::dissect::dissect(&p[0]).server_name.is_none());
        assert!(crate::traffic::dissect::dissect(&p[1]).server_name.is_none());
        assert_eq!(name_after(&[syn(100), p[0].clone()]), None);
        assert_eq!(name_after(&[syn(100), p[0].clone(), p[1].clone()]).as_deref(), Some(NAME));
        // the SYN may have been missed
        assert_eq!(name_after(&p).as_deref(), Some(NAME));
    }

    #[test]
    fn every_split_order_and_overlap() {
        let hello = client_hello(Some(NAME));
        for isn in [100, u32::MAX - 600, u32::MAX] {
            for cut in (1..hello.len()).step_by(7).chain([1, 5, 6, hello.len() - 1]) {
                let p = pieces(isn, &hello, &[cut]);
                assert_eq!(name_after(&[syn(isn), p[0].clone(), p[1].clone()]).as_deref(), Some(NAME), "{isn} {cut}");
                assert_eq!(name_after(&[syn(isn), p[1].clone(), p[0].clone()]).as_deref(), Some(NAME), "reversed {isn} {cut}");
            }
            let p = pieces(isn, &hello, &[300, 600, 900, 1200]);
            let mut mixed = vec![syn(isn), p[0].clone(), p[2].clone(), p[2].clone(), syn(isn), p[0].clone(), p[4].clone()];
            // a retransmission cut differently, overlapping what is there
            mixed.push(frame(true, PORTS, isn.wrapping_add(1 + 200), 1, 0x18, 1000, &hello[200..700]));
            mixed.push(p[3].clone());
            assert_eq!(name_after(&mixed).as_deref(), Some(NAME), "{isn}");
        }
    }

    #[test]
    fn a_hello_over_two_records_is_joined() {
        let one = client_hello(Some(NAME));
        let message = &one[5..];
        let mut two = Vec::new();
        for part in [&message[..700], &message[700..]] {
            two.extend([22, 3, 1]);
            two.extend((part.len() as u16).to_be_bytes());
            two.extend_from_slice(part);
        }
        let p = pieces(1, &two, &[705]);
        assert_eq!(name_after(&[syn(1), p[0].clone(), p[1].clone()]).as_deref(), Some(NAME));
    }

    #[test]
    fn a_host_header_split_over_segments() {
        let request = b"GET /a HTTP/1.1\r\nAccept: */*\r\nHost: split.example.org\r\n\r\n";
        for cut in 1..request.len() {
            let p = pieces(9, request, &[cut]);
            let got = name_after(&[syn(9), p[0].clone(), p[1].clone()]);
            assert_eq!(got.as_deref(), Some("split.example.org"), "{cut}");
        }
    }

    #[test]
    fn holes_and_other_connections_give_no_name() {
        let hello = client_hello(Some(NAME));
        let p = pieces(100, &hello, &[1200]);
        // a short capture leaves a hole, which is never joined across
        let mut cut = p[0].clone();
        cut.truncate(600);
        assert_eq!(name_after(&[syn(100), cut.clone(), p[1].clone()]), None);
        // ...until the bytes are sent again
        assert_eq!(name_after(&[syn(100), cut, p[1].clone(), p[0].clone()]).as_deref(), Some(NAME));
        // the port is used again: old bytes are not part of the new stream
        assert_eq!(name_after(&[syn(100), p[0].clone(), syn(9000), p[1].clone()]), None);
        // a reset ends it
        let reset = frame(false, PORTS, 1, 1, RST, 0, &[]);
        assert_eq!(name_after(&[syn(100), p[0].clone(), reset, p[1].clone()]), None);
        // cleared stores forget the half they had
        let mut s = Store::default();
        s.push(raw(p[0].clone()));
        s.clear();
        s.push(raw(p[1].clone()));
        assert_eq!(s.flows()[0].name, None);
    }

    #[test]
    fn verdicts_end_the_wait() {
        assert_eq!(verdict(b"SSH-2.0-x\r\n"), Verdict::Never);
        assert_eq!(verdict(b"GE"), Verdict::More);
        assert_eq!(verdict(b"GET / HTTP/1.1\r\n\r\n"), Verdict::Never);
        assert_eq!(verdict(&client_hello(None)), Verdict::Never);
        assert_eq!(verdict(&client_hello(None)[..900]), Verdict::More);
        assert_eq!(verdict(&[22, 3, 3, 0, 4, 2, 0, 0, 0]), Verdict::Never);
    }

    #[test]
    fn a_flood_stays_within_the_caps() {
        let mut heads = Heads::default();
        let a: IpAddr = "10.0.0.20".parse().unwrap();
        let b: IpAddr = "192.0.2.7".parse().unwrap();
        let mut start = client_hello(Some(NAME));
        start.truncate(40);
        start[3] = 0x7f;
        start[7] = 0x7f;
        let seg = |seq: u32| TcpSeg { seq, ack: 1, flags: ACK, ..TcpSeg::default() };
        for port in 0..400u16 {
            assert_eq!(heads.push((a, port), (b, 443), &seg(1), &start), None);
            // the far end of the window: the largest buffer a stream can ask for
            heads.push((a, port), (b, 443), &seg(HEAD_BYTES as u32), &[1]);
            assert!(heads.map.len() <= MAX_HEADS && heads.bytes <= HEADS_BYTES, "{} {}", heads.map.len(), heads.bytes);
            assert_eq!(heads.bytes, heads.map.values().map(|h| h.buf.capacity()).sum::<usize>());
        }
        assert!(heads.bytes > HEADS_BYTES / 2, "the flood did fill the buffers");
        // too many separate pieces: the stream is given up
        let mut heads = Heads::default();
        heads.push((a, 1), (b, 443), &seg(1), &start);
        for i in 0..40u32 {
            heads.push((a, 1), (b, 443), &seg(100 + i * 3), &[1]);
            assert!(heads.map.values().all(|h| h.have.len() <= MAX_SPANS));
        }
        heads.clear();
        assert_eq!((heads.map.len(), heads.bytes), (0, 0));
    }
}
