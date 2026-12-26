//! "Follow stream": one TCP connection put back together from the kept packets, and the
//! timings that come with it. Worked out on demand from the packets of that connection.
//!
//! The bytes of TLS are marked as such and are never offered as text.
use super::dissect::{layers, server_name};
use super::streams::{End, ACK, FIN, RST, SYN};
use super::{Packet, TcpSeg};
use std::collections::BTreeMap;

/// Most stream bytes put together for one connection.
pub const FOLLOW_BYTES: usize = 256 * 1024;
/// Most marked packets remembered; the counts go on.
pub const MAX_MARKS: usize = 500;
/// Ports that carry TLS from the first byte.
const TLS_PORTS: [u16; 5] = [443, 465, 853, 993, 995];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Retransmission,
    OutOfOrder,
    DuplicateAck,
    Reset,
}

impl Mark {
    pub fn label(self) -> &'static str {
        match self {
            Mark::Retransmission => "Retransmission",
            Mark::OutOfOrder => "Out of order",
            Mark::DuplicateAck => "Duplicate ACK",
            Mark::Reset => "Reset",
        }
    }
}

/// A packet that tells something about the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marked {
    pub seq: u64,
    pub mark: Mark,
    /// Sent by the client.
    pub client: bool,
    /// How many chunks there were when it came: it belongs right after them.
    pub at: usize,
}

/// The header of one TLS record; what is inside stays closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub kind: u8,
    /// Handshake message type, while the handshake is not yet encrypted.
    pub handshake: Option<u8>,
    pub len: u16,
}

impl Record {
    pub fn label(&self) -> &'static str {
        match (self.kind, self.handshake) {
            (_, Some(1)) => "Client Hello",
            (_, Some(2)) => "Server Hello",
            (_, Some(11)) => "Certificate",
            (_, Some(16)) => "Client Key Exchange",
            (20, _) => "Change Cipher Spec",
            (21, _) => "Alert",
            (22, _) => "Handshake",
            _ => "Application Data",
        }
    }
}

/// Bytes of one direction that arrived together.
#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    pub client: bool,
    /// Bytes of this direction missing right before these.
    pub gap: u64,
    pub data: Vec<u8>,
    pub tls: bool,
    /// TLS records that begin in this chunk.
    pub records: Vec<Record>,
    pub ts_us: u64,
}

/// Times seen at the capture point; `None` when they cannot be told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rtt {
    /// SYN to SYN-ACK: the way to the server and back.
    pub server_us: Option<u64>,
    /// SYN-ACK to ACK: the way to the device and back.
    pub device_us: Option<u64>,
}

impl Rtt {
    pub fn total_us(&self) -> Option<u64> {
        self.server_us?.checked_add(self.device_us?)
    }
}

#[derive(Clone, Debug)]
pub struct Conversation {
    pub client: End,
    pub server: End,
    pub chunks: Vec<Chunk>,
    pub marks: Vec<Marked>,
    pub retransmissions: usize,
    pub out_of_order: usize,
    pub duplicate_acks: usize,
    pub resets: usize,
    pub packets: usize,
    /// Time of the first packet.
    pub start_us: u64,
    /// Stream bytes seen on the wire, shown or not (client, server).
    pub wire: [u64; 2],
    pub rtt: Rtt,
    /// The handshake of a side that sent data is not among the kept packets.
    pub start_missing: bool,
    /// Chosen by the server in its TLS hello.
    pub tls_version: Option<String>,
    /// Bytes after the byte limit were left out.
    pub cut: bool,
    /// Bytes known to exist after the last ones shown (client, server).
    pub missing_end: [u64; 2],
    /// A side has said it is done, so the lengths are final (client, server).
    pub finished: [bool; 2],
}

impl Conversation {
    /// From the first bytes of the client to the first bytes that came back after them.
    pub fn first_answer_us(&self) -> Option<u64> {
        let asked = self.chunks.iter().position(|c| c.client)?;
        let (question, rest) = self.chunks.get(asked..)?.split_first()?;
        rest.iter().find(|c| !c.client)?.ts_us.checked_sub(question.ts_us)
    }

    /// The server name in the ClientHello, also when several packets carry it.
    pub fn tls_name(&self) -> Option<String> {
        self.chunks.iter().find(|c| c.tls && c.client).filter(|c| c.data.first() == Some(&22)).and_then(|c| server_name(&c.data))
    }
}

/// The TLS version the server chose, read from the packet with its hello. A hello that is
/// not all there tells nothing: the version may be in the missing part.
fn tls_version(items: &[Item], server: End) -> Option<String> {
    let whole = |b: &[u8]| match b {
        [22, 3, _, _, _, 2, x, y, z, rest @ ..] => rest.len() >= u32::from_be_bytes([0, *x, *y, *z]) as usize,
        _ => false,
    };
    items
        .iter()
        .filter(|(p, from, t)| *from == server && whole(payload(p, t)))
        .find_map(|(p, ..)| layers(&p.raw.data).into_iter().flat_map(|l| l.fields).find(|f| f.name == "Negotiated version"))
        .map(|f| f.value)
}

/// Whether `p` is a TCP packet between these two ends.
pub fn is_between(p: &Packet, a: End, b: End) -> bool {
    ends_of(p).is_some_and(|(from, to, _)| (from, to) == (a, b) || (from, to) == (b, a))
}

struct Dir<'a> {
    base: u32,
    /// Stream bytes handed out so far.
    next: u64,
    /// One past the highest byte seen on the wire.
    high: u64,
    seen: Vec<(u64, u64)>,
    /// Waiting for a gap before them: captured bytes and their time.
    pending: BTreeMap<u64, (&'a [u8], u64)>,
    /// Acknowledgment and window of the last segment from this side.
    last_ack: Option<(u32, u16)>,
}

impl Dir<'_> {
    fn offset(&self, seq: u32) -> i64 {
        i64::from(seq.wrapping_sub(self.base) as i32)
    }

    /// Whether any of `a..b` was there before; then remembers it.
    fn note(&mut self, a: u64, b: u64) -> bool {
        let old = self.seen.iter().any(|&(x, y)| a < y && x < b);
        let (mut from, mut to) = (a, b);
        self.seen.retain(|&(x, y)| {
            let touches = x <= to && from <= y;
            if touches {
                (from, to) = (from.min(x), to.max(y));
            }
            !touches
        });
        self.seen.push((from, to));
        old
    }
}

struct Out {
    chunks: Vec<Chunk>,
    left: usize,
    cut: bool,
}

impl Out {
    fn emit(&mut self, client: bool, gap: u64, data: &[u8], ts_us: u64) {
        let n = data.len().min(self.left);
        if n < data.len() {
            self.cut = true;
        }
        let Some(data) = data.get(..n).filter(|d| !d.is_empty()) else { return };
        self.left -= n;
        match self.chunks.last_mut() {
            Some(c) if c.client == client && gap == 0 => c.data.extend_from_slice(data),
            _ => self.chunks.push(Chunk { client, gap, data: data.to_vec(), tls: false, records: Vec::new(), ts_us }),
        }
    }

    /// Hands out the waiting pieces that start at or before `upto`; a hole before a
    /// piece becomes a gap.
    fn drain(&mut self, d: &mut Dir, client: bool, upto: u64) {
        while let Some((&off, &(data, ts))) = d.pending.first_key_value() {
            if off > d.next.max(upto) {
                break;
            }
            d.pending.pop_first();
            let end = off + data.len() as u64;
            if end <= d.next {
                continue;
            }
            let skip = usize::try_from(d.next.saturating_sub(off)).unwrap_or(usize::MAX);
            self.emit(client, off.saturating_sub(d.next), data.get(skip..).unwrap_or_default(), ts);
            d.next = end;
        }
    }
}

fn ends_of(p: &Packet) -> Option<(End, End, TcpSeg)> {
    Some(((p.d.src_ip?, p.d.src_port?), (p.d.dst_ip?, p.d.dst_port?), p.d.tcp?))
}

fn payload<'a>(p: &'a Packet, t: &TcpSeg) -> &'a [u8] {
    p.raw.data.get(t.data.0..t.data.1).unwrap_or_default()
}

type Item<'a> = (&'a Packet, End, TcpSeg);

/// The kept packets between `a` and `b`, of the one connection that `around` belongs to
/// (ports are used again).
fn connection<'a>(packets: impl Iterator<Item = &'a Packet>, a: End, b: End, around: u64) -> Vec<Item<'a>> {
    let mut chosen: Vec<Item> = Vec::new();
    let mut current: Vec<Item> = Vec::new();
    let mut isn = None;
    for p in packets {
        let Some((from, _, t)) = ends_of(p).filter(|_| is_between(p, a, b)) else { continue };
        if t.flags & (SYN | ACK) == SYN {
            if !current.is_empty() && isn != Some(t.seq) {
                if chosen.is_empty() || current.first().is_some_and(|c| c.0.seq <= around) {
                    chosen = std::mem::take(&mut current);
                }
                current.clear();
            }
            isn = Some(t.seq);
        }
        current.push((p, from, t));
    }
    if chosen.is_empty() || current.first().is_some_and(|c| c.0.seq <= around) {
        chosen = current;
    }
    chosen
}

/// Puts together the connection between `a` and `b` that packet `around` is part of.
pub fn follow<'a>(packets: impl Iterator<Item = &'a Packet>, a: End, b: End, around: u64) -> Option<Conversation> {
    let items = connection(packets, a, b, around);
    let (first, first_from, _) = *items.first()?;
    let other = |e: End| if e == a { b } else { a };
    // who opened the connection, or failing that who has the temporary port
    let client = items
        .iter()
        .find(|i| i.2.flags & (SYN | ACK) == SYN)
        .map(|i| i.1)
        .or_else(|| items.iter().find(|i| i.2.flags & SYN != 0).map(|i| other(i.1)))
        .unwrap_or_else(|| {
            let second = other(first_from);
            if second.1 > first_from.1 { second } else { first_from }
        });
    let server = other(client);

    let mut start_missing = false;
    let mut dirs = [client, server].map(|end| {
        let mine = || items.iter().filter(move |i| i.1 == end);
        let syn = mine().find(|i| i.2.flags & SYN != 0).map(|i| i.2.seq.wrapping_add(1));
        let base = syn.unwrap_or_else(|| {
            // the lowest number among the data, wherever it was in the capture
            let r = mine().next().map_or(0, |i| i.2.seq);
            let low = mine().map(|i| i.2.seq.wrapping_sub(r) as i32).min().unwrap_or(0);
            r.wrapping_add(low as u32)
        });
        start_missing |= syn.is_none() && mine().any(|i| i.2.wire_len > 0);
        Dir { base, next: 0, high: 0, seen: Vec::new(), pending: BTreeMap::new(), last_ack: None }
    });

    let mut c = Conversation {
        client,
        server,
        chunks: Vec::new(),
        marks: Vec::new(),
        retransmissions: 0,
        out_of_order: 0,
        duplicate_acks: 0,
        resets: 0,
        packets: items.len(),
        start_us: first.raw.ts_us,
        wire: [0; 2],
        rtt: Rtt::default(),
        start_missing,
        tls_version: None,
        cut: false,
        missing_end: [0; 2],
        finished: [false; 2],
    };
    let mut out = Out { chunks: Vec::new(), left: FOLLOW_BYTES, cut: false };
    // (time of the SYN, of the SYN-ACK, how often each was sent, ACK taken)
    let (mut syn_at, mut synack_at, mut syns, mut synacks, mut acked) = (None, None, 0, 0, false);

    for &(p, from, t) in &items {
        let side = usize::from(from != client);
        let [d0, d1] = &mut dirs;
        let (d, peer) = if side == 0 { (d0, d1) } else { (d1, d0) };
        let ts = p.raw.ts_us;
        let mut mark = None;

        if t.flags & (SYN | ACK) == SYN && side == 0 {
            syns += 1;
            syn_at.get_or_insert(ts);
            if syns > 1 {
                mark = Some(Mark::Retransmission);
            }
        } else if t.flags & (SYN | ACK) == (SYN | ACK) && side == 1 {
            synacks += 1;
            synack_at.get_or_insert(ts);
            if synacks > 1 {
                mark = Some(Mark::Retransmission);
            }
        } else if side == 0 && !acked && t.flags & (SYN | ACK | RST) == ACK {
            if let Some(at) = synack_at {
                acked = true;
                if synacks == 1 && syns == 1 {
                    c.rtt.device_us = ts.checked_sub(at);
                }
            }
        }

        // an acknowledgment past a hole means the capture missed it, not the receiver
        if t.flags & ACK != 0 {
            if let Ok(acked_to) = u64::try_from(peer.offset(t.ack)) {
                if peer.pending.first_key_value().is_some_and(|(&o, _)| o < acked_to) {
                    out.drain(peer, side != 0, acked_to.saturating_sub(1));
                }
            }
        }

        let data = payload(p, &t);
        if t.wire_len > 0 {
            let seq = t.seq.wrapping_add(u32::from(t.flags & SYN != 0));
            let offset = d.offset(seq);
            let skip = usize::try_from(-offset).unwrap_or(0);
            let off = u64::try_from(offset).unwrap_or(0);
            let end = u64::try_from(offset.saturating_add(i64::from(t.wire_len))).unwrap_or(0);
            let keep_alive = t.wire_len <= 1 && off.checked_add(1) == Some(d.high);
            if end > off && !keep_alive {
                let below = off < d.high;
                if d.note(off, end) {
                    mark = Some(Mark::Retransmission);
                } else if below {
                    mark = Some(Mark::OutOfOrder);
                }
                d.high = d.high.max(end);
                let data = data.get(skip..).unwrap_or_default();
                if off + data.len() as u64 > d.next && d.pending.get(&off).is_none_or(|x| x.0.len() < data.len()) {
                    d.pending.insert(off, (data, ts));
                }
                out.drain(d, side == 0, 0);
            }
        } else if t.flags & (SYN | FIN | RST | ACK) == ACK && d.last_ack == Some((t.ack, t.window)) {
            // nothing new to say while the other side has sent more
            if u64::try_from(peer.offset(t.ack)).is_ok_and(|a| a < peer.high) {
                mark = Some(Mark::DuplicateAck);
            }
        }
        d.last_ack = Some((t.ack, t.window));
        if t.flags & FIN != 0 {
            if let Some(f) = c.finished.get_mut(side) {
                *f = true;
            }
        }
        if t.flags & RST != 0 {
            mark = Some(Mark::Reset);
        }
        if let Some(m) = mark {
            match m {
                Mark::Retransmission => c.retransmissions += 1,
                Mark::OutOfOrder => c.out_of_order += 1,
                Mark::DuplicateAck => c.duplicate_acks += 1,
                Mark::Reset => c.resets += 1,
            }
            if c.marks.len() < MAX_MARKS {
                c.marks.push(Marked { seq: p.seq, mark: m, client: side == 0, at: out.chunks.len() });
            }
        }
    }
    if syns == 1 && synacks == 1 {
        c.rtt.server_us = syn_at.zip(synack_at).and_then(|(a, b): (u64, u64)| b.checked_sub(a));
    }

    // what still waits behind a hole, oldest first
    loop {
        let waiting = dirs.iter().enumerate().filter_map(|(i, d)| d.pending.first_key_value().map(|(&o, v)| (v.1, o, i))).min();
        let Some((_, off, side)) = waiting else { break };
        if let Some(d) = dirs.get_mut(side) {
            out.drain(d, side == 0, off);
        }
    }
    for (missing, d) in c.missing_end.iter_mut().zip(&dirs) {
        *missing = d.high.saturating_sub(d.next);
    }
    for (wire, d) in c.wire.iter_mut().zip(&dirs) {
        *wire = d.high;
    }
    c.cut = out.cut;
    c.chunks = out.chunks;
    mark_tls(&mut c, items.iter().any(|(p, _, t)| record_header(payload(p, t))));
    if c.chunks.iter().any(|x| x.tls) {
        c.tls_version = tls_version(&items, server);
    }
    Some(c)
}

fn record_header(b: &[u8]) -> bool {
    matches!(b, [20..=23, 3, 0..=4, ..])
}

/// Where TLS begins in the bytes of one chunk.
fn tls_start(b: &[u8]) -> Option<usize> {
    if record_header(b) {
        return Some(0);
    }
    // a hello glued to something else, as after a proxy's CONNECT
    b.windows(6).position(|w| matches!(w, [22, 3, 0..=4, _, _, 1]))
}

/// Whether two records follow each other somewhere in `b`, which may begin inside one.
fn has_records(b: &[u8]) -> bool {
    b.windows(5).enumerate().any(|(i, w)| {
        let &[_, _, _, hi, lo] = w else { return false };
        let next = i + 5 + usize::from(u16::from_be_bytes([hi, lo]));
        record_header(w) && b.get(next..next.saturating_add(3)).is_some_and(record_header)
    })
}

/// Flags the TLS part of the stream: everything from where it begins, in both directions.
/// `segment`: some packet begins with a record, which a chunk picked up half way hides.
fn mark_tls(c: &mut Conversation, segment: bool) {
    let by_port = TLS_PORTS.contains(&c.server.1);
    let found = c.chunks.iter().enumerate().find_map(|(i, ch)| {
        // after a hole the hello may be what is missing
        let inside = ch.gap > 0 && has_records(&ch.data);
        if inside { Some((i, 0)) } else { tls_start(&ch.data).map(|at| (i, at)) }
    });
    let from = match found {
        // the earlier bytes of a stream picked up half way are TLS as well
        _ if by_port || (c.start_missing && (segment || found.is_some() || c.chunks.iter().any(|ch| has_records(&ch.data)))) => 0,
        None => return,
        Some((i, 0)) => i,
        Some((i, at)) => {
            if let Some(ch) = c.chunks.get_mut(i) {
                let rest = Chunk { data: ch.data.split_off(at.min(ch.data.len())), gap: 0, records: Vec::new(), ..*ch };
                c.chunks.insert(i + 1, rest);
                for m in c.marks.iter_mut().filter(|m| m.at > i) {
                    m.at += 1;
                }
            }
            i + 1
        }
    };
    // (header bytes so far, body bytes still to come, in step, encrypted) per side
    let mut state = [(Vec::new(), 0usize, true, false), (Vec::new(), 0usize, true, false)];
    for ch in c.chunks.iter_mut().skip(from) {
        ch.tls = true;
        let [a, b] = &mut state;
        let (head, body, in_step, encrypted) = if ch.client { a } else { b };
        if ch.gap > 0 || !*in_step {
            head.clear();
            *body = 0;
            *in_step = record_header(&ch.data);
        }
        if !*in_step {
            continue;
        }
        let mut rest = ch.data.as_slice();
        while !rest.is_empty() {
            if *body > 0 {
                let n = (*body).min(rest.len());
                *body -= n;
                rest = rest.get(n..).unwrap_or_default();
                continue;
            }
            // header, then the first body byte for the handshake type
            let n = 5usize.saturating_sub(head.len()).min(rest.len());
            head.extend_from_slice(rest.get(..n).unwrap_or_default());
            rest = rest.get(n..).unwrap_or_default();
            let Some(&[kind, version, _, hi, lo]) = head.get(..5) else { break };
            if !(20..=23).contains(&kind) || version != 3 {
                *in_step = false;
                break;
            }
            let len = u16::from_be_bytes([hi, lo]);
            let handshake = rest.first().copied().filter(|_| kind == 22 && !*encrypted);
            *encrypted |= kind == 20;
            ch.records.push(Record { kind, handshake, len });
            *body = usize::from(len);
            head.clear();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::traffic::flows::Store;
    use crate::traffic::streams::tests::{client_hello, frame, raw, AWAY, HOME};
    use crate::traffic::RawPacket;
    use std::net::IpAddr;

    pub const PSH: u8 = 0x18;

    /// A connection being written down, sequence numbers and all.
    pub struct Talk {
        pub store: Store,
        ports: (u16, u16),
        /// Next sequence number of the client and of the server.
        pub seq: [u32; 2],
        pub now: u64,
    }

    impl Talk {
        pub fn new(port: u16) -> Talk {
            Talk { store: Store::default(), ports: (51000, port), seq: [u32::MAX - 5, 700], now: 1_000_000 }
        }

        /// A segment with its own sequence number; does not move on.
        pub fn raw_at(&mut self, up: bool, seq: u32, flags: u8, data: &[u8]) {
            let ack = self.seq[usize::from(up)];
            self.now += 1000;
            let f = frame(up, self.ports, seq, if flags & ACK != 0 { ack } else { 0 }, flags, 1000, data);
            self.store.push(RawPacket { ts_us: self.now, ..raw(f) });
        }

        pub fn send(&mut self, up: bool, flags: u8, data: &[u8]) {
            let i = usize::from(!up);
            self.raw_at(up, self.seq[i], flags, data);
            self.seq[i] = self.seq[i].wrapping_add(data.len() as u32 + u32::from(flags & (SYN | FIN) != 0));
        }

        pub fn open(&mut self) {
            self.send(true, SYN, &[]);
            self.send(false, SYN | ACK, &[]);
            self.send(true, ACK, &[]);
        }

        pub fn follow(&self) -> Conversation {
            let a = (IpAddr::from(HOME), self.ports.0);
            let b = (IpAddr::from(AWAY), self.ports.1);
            follow(self.store.packets().iter(), a, b, u64::MAX).unwrap()
        }
    }

    fn stream(c: &Conversation, client: bool) -> Vec<u8> {
        c.chunks.iter().filter(|x| x.client == client).flat_map(|x| x.data.clone()).collect()
    }

    #[test]
    fn both_directions_are_put_together_across_the_wrap() {
        let mut t = Talk::new(8080);
        t.open();
        t.send(true, PSH, b"hello ");
        t.send(true, PSH, b"server\n");
        t.send(false, PSH, b"hi device\n");
        t.send(true, FIN | ACK, &[]);
        let c = t.follow();
        assert_eq!((c.client.1, c.server.1, c.packets), (51000, 8080, 7));
        assert_eq!((stream(&c, true), stream(&c, false)), (b"hello server\n".to_vec(), b"hi device\n".to_vec()));
        assert_eq!(c.chunks.len(), 2);
        assert!(!c.start_missing && !c.cut && c.marks.is_empty() && c.chunks.iter().all(|x| !x.tls && x.gap == 0));
        assert_eq!((c.rtt.server_us, c.rtt.device_us, c.rtt.total_us()), (Some(1000), Some(1000), Some(2000)));
        assert_eq!(c.finished, [true, false]);
        assert_eq!((c.wire, c.start_us, c.first_answer_us()), ([13, 10], 1_001_000, Some(2000)));
    }

    #[test]
    fn order_is_repaired_and_retransmissions_are_told_apart() {
        let mut t = Talk::new(8080);
        t.open();
        let s = t.seq[0];
        t.raw_at(true, s.wrapping_add(6), PSH, b"world!");
        t.raw_at(true, s, PSH, b"hello ");
        t.raw_at(true, s, PSH, b"hello ");
        // overlaps the old bytes and brings new ones
        t.raw_at(true, s.wrapping_add(9), PSH, b"ld! again");
        let c = t.follow();
        assert_eq!(stream(&c, true), b"hello world! again");
        assert_eq!((c.out_of_order, c.retransmissions), (1, 2));
        assert_eq!(c.marks.iter().map(|m| m.mark).collect::<Vec<_>>(), [Mark::OutOfOrder, Mark::Retransmission, Mark::Retransmission]);
    }

    #[test]
    fn a_hole_is_shown_as_a_gap_in_the_right_place() {
        let mut t = Talk::new(8080);
        t.open();
        t.send(true, PSH, b"one ");
        t.seq[0] = t.seq[0].wrapping_add(10);
        t.send(true, PSH, b"three");
        // the server has it all, so the capture missed it
        t.send(false, PSH, b"ok");
        let c = t.follow();
        let got: Vec<_> = c.chunks.iter().map(|x| (x.client, x.gap, x.data.clone())).collect();
        assert_eq!(got, [(true, 0, b"one ".to_vec()), (true, 10, b"three".to_vec()), (false, 0, b"ok".to_vec())]);
        // a short capture at the very end
        let mut t = Talk::new(8080);
        t.open();
        let mut f = frame(true, (51000, 8080), t.seq[0], t.seq[1], PSH, 1000, &[b'a'; 100]);
        f.truncate(64);
        t.store.push(raw(f));
        let c = t.follow();
        assert_eq!((stream(&c, true).len(), c.missing_end), (10, [90, 0]));
    }

    #[test]
    fn duplicate_acks_resets_and_keep_alives() {
        let mut t = Talk::new(8080);
        t.open();
        t.send(false, PSH, b"abc");
        t.send(false, PSH, b"def");
        let acked = t.seq[1].wrapping_sub(3);
        let up = |t: &mut Talk, window: u16| {
            let f = frame(true, (51000, 8080), t.seq[0], acked, ACK, window, &[]);
            t.store.push(raw(f));
        };
        up(&mut t, 500);
        up(&mut t, 500);
        up(&mut t, 500);
        up(&mut t, 900); // a window update, not a duplicate
        let s = t.seq[1];
        t.raw_at(false, s.wrapping_sub(1), ACK, b"f");
        t.send(false, RST, &[]);
        let c = t.follow();
        assert_eq!((c.duplicate_acks, c.resets, c.retransmissions), (2, 1, 0));
    }

    #[test]
    fn a_resent_syn_gives_no_round_trip_time() {
        let mut t = Talk::new(8080);
        let isn = t.seq[0];
        t.raw_at(true, isn, SYN, &[]);
        t.open();
        let c = t.follow();
        assert_eq!((c.rtt, c.retransmissions), (Rtt::default(), 1));
        assert_eq!(c.rtt.total_us(), None);
    }

    #[test]
    fn a_reused_port_gives_two_connections_and_a_missing_start_is_said() {
        let mut t = Talk::new(8080);
        t.open();
        t.send(true, PSH, b"first");
        t.seq = [5000, 9000];
        t.open();
        t.send(true, PSH, b"second");
        assert_eq!(stream(&t.follow(), true), b"second");
        let a = (IpAddr::from(HOME), 51000);
        let b = (IpAddr::from(AWAY), 8080);
        assert_eq!(stream(&follow(t.store.packets().iter(), a, b, 4).unwrap(), true), b"first");

        let mut t = Talk::new(8080);
        t.send(false, PSH, b"tail of a page");
        let c = t.follow();
        assert!(c.start_missing);
        assert_eq!((c.client.1, c.chunks.len()), (51000, 1));
        assert!(follow(t.store.packets().iter(), a, (a.0, 1), 1).is_none());
    }

    #[test]
    fn tls_is_flagged_and_only_its_record_headers_are_read() {
        let mut t = Talk::new(443);
        t.open();
        let hello = client_hello(Some("secret.example.net"));
        t.send(true, PSH, &hello[..100]);
        t.send(true, PSH, &hello[100..]);
        t.send(false, PSH, &[22, 3, 3, 0, 2, 2, 0, 20, 3, 3, 0, 1, 1, 22, 3, 3, 0, 1, 11, 23, 3]);
        t.send(false, PSH, &[3, 0, 2, 9, 9]);
        let c = t.follow();
        assert!(c.chunks.iter().all(|x| x.tls));
        let records: Vec<_> = c.chunks.iter().flat_map(|x| x.records.iter().map(Record::label)).collect();
        assert_eq!(records, ["Client Hello", "Server Hello", "Change Cipher Spec", "Handshake", "Application Data"]);
    }

    #[test]
    fn tls_after_a_plain_beginning_is_flagged_from_there_on() {
        // a proxy: CONNECT in the clear, then TLS; also with the hello glued to the request
        for glued in [false, true] {
            let mut t = Talk::new(3128);
            t.open();
            let hello = client_hello(Some("secret.example.net"));
            let connect = b"CONNECT secret.example.net:443 HTTP/1.1\r\n\r\n";
            if glued {
                t.send(true, PSH, &[connect.as_slice(), &hello[..200]].concat());
                t.send(true, PSH, &hello[200..]);
            } else {
                t.send(true, PSH, connect);
                t.send(false, PSH, b"HTTP/1.1 200 OK\r\n\r\n");
                t.send(true, PSH, &hello);
            }
            t.send(false, PSH, b"certificate of secret.example.net");
            let c = t.follow();
            let plain: Vec<u8> = c.chunks.iter().filter(|x| !x.tls).flat_map(|x| x.data.clone()).collect();
            assert!(plain.starts_with(connect), "{glued}");
            assert!(!plain.windows(11).any(|w| w == b"certificate"), "{glued}");
            assert!(plain.len() < 70, "{glued} {}", plain.len());
            assert_eq!(c.tls_name().as_deref(), Some("secret.example.net"), "{glued}");
        }
        // picked up half way: nothing before the first record header is shown as text either
        let mut t = Talk::new(8443);
        t.send(false, PSH, b"tail of a certificate");
        t.send(true, PSH, &[23, 3, 3, 0, 1, 0]);
        assert!(t.follow().chunks.iter().all(|x| x.tls));
        // only the server is heard, from the middle of a record: a later packet begins with a
        // record, or records begin inside the packets
        for body in [&b"rest"[..], b"rest\x17\x03\x03\x00\x02ab"] {
            let mut t = Talk::new(8443);
            t.send(false, PSH, body);
            t.send(false, PSH, b"\x17\x03\x03\x00\x03abc");
            assert!(t.follow().chunks.iter().all(|x| x.tls));
        }
        let mut t = Talk::new(8443);
        t.send(false, PSH, b"rest\x17\x03\x03\x00\x02ab\x17\x03\x03\x00\x09abc");
        assert!(t.follow().chunks.iter().all(|x| x.tls));
        // the hello is missing in the middle of a connection seen from its start
        let mut t = Talk::new(8443);
        t.open();
        t.seq[1] = t.seq[1].wrapping_add(500);
        t.send(false, PSH, b"rest\x17\x03\x03\x00\x02ab\x17\x03\x03\x00\x09abc");
        assert!(t.follow().chunks.iter().all(|x| x.tls));
        // plain text picked up half way stays text
        let mut t = Talk::new(8080);
        t.send(false, PSH, b"tail of a page");
        assert!(t.follow().chunks.iter().all(|x| !x.tls));
    }

    #[test]
    fn a_hello_that_is_cut_short_tells_no_version() {
        // TLS 1.3 says so in an extension at the very end
        let mut hello = vec![22, 3, 3, 0, 50, 2, 0, 0, 46, 3, 3];
        hello.extend([9; 32]);
        hello.extend([0, 0x13, 1, 0, 0, 6, 0, 43, 0, 2, 3, 4]);
        for (cut, want) in [(0, Some("TLS 1.3 (0x0304)")), (6, None)] {
            let mut t = Talk::new(443);
            t.open();
            t.send(false, PSH, &hello[..hello.len() - cut]);
            assert_eq!(t.follow().tls_version.as_deref(), want, "{cut}");
        }
    }

    #[test]
    fn the_byte_limit_cuts_and_says_so() {
        let mut t = Talk::new(8080);
        t.open();
        for _ in 0..200 {
            t.send(false, PSH, &[b'x'; 1400]);
        }
        let c = t.follow();
        assert!(c.cut);
        assert_eq!(stream(&c, false).len(), FOLLOW_BYTES);
    }

    #[test]
    fn damaged_streams_never_panic() {
        let mut state = 7u64;
        let mut next = move || {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (state >> 33) as u32
        };
        for round in 0..300 {
            let mut t = Talk::new(if round % 2 == 0 { 443 } else { 80 });
            for _ in 0..30 {
                let up = next() % 2 == 0;
                let flags = [PSH, ACK, SYN, SYN | ACK, FIN | ACK, RST][next() as usize % 6];
                let seq = [t.seq[0], t.seq[1], 0, u32::MAX, next()][next() as usize % 5].wrapping_add(next() % 3000);
                let mut data: Vec<u8> = (0..next() % 40).map(|_| next() as u8).collect();
                if next() % 3 == 0 {
                    data.splice(0..0, [22, 3, 3, 0, 9, 1]);
                }
                t.raw_at(up, seq, flags, &data);
            }
            let c = t.follow();
            crate::traffic::exchanges::exchanges(&c);
        }
    }
}
