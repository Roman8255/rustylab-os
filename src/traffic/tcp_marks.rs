//! Which TCP segments were sent again, came late or repeat an acknowledgment. The packet
//! list judges each segment as it arrives ([`Marks`]); "Follow stream" uses the same
//! rules ([`Track`]) on the packets of one connection, so the two agree.
use super::streams::{End, ACK, FIN, RST, SYN};
use super::TcpSeg;
use std::collections::{HashMap, VecDeque};

/// Directions of connections watched at once; the one watched longest makes room.
const MAX_TRACKS: usize = 2048;
/// Separate pieces one direction remembers; past that the two oldest become one.
const MAX_RANGES: usize = 32;
/// Room below the first number seen, for what was sent before it and arrives later.
const BEFORE: i64 = 1 << 30;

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

/// What has been seen of one direction.
pub struct Track {
    /// Sequence number of position 0.
    base: u32,
    /// One past the highest byte seen on the wire.
    pub high: i64,
    /// Sorted, not touching.
    seen: Vec<(i64, i64)>,
    /// Acknowledgment and window of the last segment.
    last_ack: Option<(u32, u16)>,
}

/// Where the data of a segment lies, and what that says.
pub struct Data {
    pub off: i64,
    pub end: i64,
    /// New or old bytes of the stream: not empty and not a keep-alive probe.
    pub counts: bool,
    pub mark: Option<Mark>,
}

impl Track {
    /// For a stream whose first byte has the number `base`.
    pub fn new(base: u32) -> Track {
        Track { base, high: 0, seen: Vec::new(), last_ack: None }
    }

    /// For a stream picked up at `seq`.
    fn picked_up(seq: u32) -> Track {
        Track { base: seq.wrapping_sub(BEFORE as u32), high: BEFORE, seen: Vec::new(), last_ack: None }
    }

    /// The position of a sequence number. They wrap, so it is read as near the highest seen.
    pub fn offset(&self, seq: u32) -> i64 {
        let high = self.base.wrapping_add(self.high as u32);
        self.high + i64::from(seq.wrapping_sub(high) as i32)
    }

    /// Takes in the payload of a segment that has some.
    pub fn data(&mut self, t: &TcpSeg) -> Data {
        let at = self.offset(t.seq.wrapping_add(u32::from(t.flags & SYN != 0)));
        let (off, end) = (at.max(0), at.saturating_add(i64::from(t.wire_len)).max(0));
        let keep_alive = t.wire_len <= 1 && off + 1 == self.high;
        let counts = end > off && !keep_alive;
        let mut mark = None;
        if counts {
            let below = off < self.high;
            if self.note(off, end) {
                mark = Some(Mark::Retransmission);
            } else if below {
                mark = Some(Mark::OutOfOrder);
            }
            self.high = self.high.max(end);
        }
        Data { off, end, counts, mark }
    }

    /// Whether an acknowledgment without data only repeats the one before, while `peer`
    /// has sent more than it acknowledges.
    pub fn duplicate_ack(&self, t: &TcpSeg, peer: Option<&Track>) -> bool {
        t.wire_len == 0
            && t.flags & (SYN | FIN | RST | ACK) == ACK
            && self.last_ack == Some((t.ack, t.window))
            && peer.is_some_and(|p| (0..p.high).contains(&p.offset(t.ack)))
    }

    /// Remembers the acknowledgment of a segment, whatever it was.
    pub fn acked(&mut self, t: &TcpSeg) {
        self.last_ack = Some((t.ack, t.window));
    }

    /// Whether any of `a..b` was there before; then remembers it.
    fn note(&mut self, a: i64, b: i64) -> bool {
        let old = self.seen.iter().any(|&(x, y)| a < y && x < b);
        let (mut from, mut to) = (a, b);
        self.seen.retain(|&(x, y)| {
            let touches = x <= to && from <= y;
            if touches {
                (from, to) = (from.min(x), to.max(y));
            }
            !touches
        });
        let at = self.seen.partition_point(|&(x, _)| x < from);
        self.seen.insert(at, (from, to));
        if self.seen.len() > MAX_RANGES {
            let (_, end) = self.seen.remove(1);
            if let Some(first) = self.seen.first_mut() {
                first.1 = end;
            }
        }
        old
    }
}

struct Watched {
    track: Track,
    /// The number of the SYN that opened this direction.
    syn: Option<u32>,
}

/// The directions of all connections seen lately.
#[derive(Default)]
pub struct Marks {
    map: HashMap<(End, End), Watched>,
    order: VecDeque<(End, End)>,
}

impl Marks {
    /// Takes in one segment and says what is special about it. A reset is not told here:
    /// the packet itself shows it.
    pub fn push(&mut self, from: End, to: End, t: &TcpSeg) -> Option<Mark> {
        let key = (from, to);
        let syn = (t.flags & SYN != 0).then_some(t.seq);
        let mut mark = None;
        match self.map.get_mut(&key) {
            Some(w) if syn.is_some() && w.syn == syn => mark = Some(Mark::Retransmission),
            // another number: the ports are used again
            Some(w) if syn.is_some() => *w = Watched { track: Track::new(t.seq.wrapping_add(1)), syn },
            Some(_) => {}
            None => {
                if self.map.len() >= MAX_TRACKS {
                    if let Some(old) = self.order.pop_front() {
                        self.map.remove(&old);
                    }
                }
                let track = if syn.is_some() { Track::new(t.seq.wrapping_add(1)) } else { Track::picked_up(t.seq) };
                self.map.insert(key, Watched { track, syn });
                self.order.push_back(key);
            }
        }
        let duplicate = self.map.get(&key).is_some_and(|w| w.track.duplicate_ack(t, self.map.get(&(to, from)).map(|p| &p.track)));
        let w = self.map.get_mut(&key)?;
        if t.wire_len > 0 {
            mark = w.track.data(t).mark.or(mark);
        }
        w.track.acked(t);
        mark.or(duplicate.then_some(Mark::DuplicateAck))
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traffic::flows::Store;
    use crate::traffic::streams::tests::{frame, raw};

    const PORTS: (u16, u16) = (51000, 443);

    fn marks(frames: &[Vec<u8>]) -> Vec<Option<Mark>> {
        let mut s = Store::default();
        frames.iter().for_each(|f| {
            s.push(raw(f.clone()));
        });
        s.packets().iter().map(|p| p.d.mark).collect()
    }

    #[test]
    fn again_late_and_repeated_are_told_apart() {
        for isn in [100, u32::MAX - 150] {
            let up = |at: u32| frame(true, PORTS, isn.wrapping_add(at), 500, ACK, 1000, &[1; 100]);
            let syn = frame(true, PORTS, isn, 0, SYN, 1000, &[]);
            let ack = frame(false, PORTS, 500, isn.wrapping_add(101), ACK, 900, &[]);
            let got = marks(&[syn.clone(), syn, up(1), up(201), ack.clone(), ack, up(101), up(1)]);
            use Mark::*;
            assert_eq!(got, [None, Some(Retransmission), None, None, None, Some(DuplicateAck), Some(OutOfOrder), Some(Retransmission)], "{isn}");
        }
    }

    #[test]
    fn a_capture_that_starts_late_and_a_keep_alive() {
        let up = |seq: u32, n: usize| frame(true, PORTS, seq, 500, ACK, 1000, &[1; 100][..n]);
        // the first segment seen is not the first sent
        assert_eq!(marks(&[up(1100, 100), up(1000, 100)]), [None, Some(Mark::OutOfOrder)]);
        // one old byte, sent to see whether the other side is there
        assert_eq!(marks(&[up(1000, 100), up(1099, 1), up(1100, 100)]), [None, None, None]);
        // the same ports again, with another number
        let syn = |seq| frame(true, PORTS, seq, 0, SYN, 1000, &[]);
        assert_eq!(marks(&[syn(1), up(2, 100), syn(9000), up(9001, 100)]), [None, None, None, None]);
    }

    #[test]
    fn floods_stay_bounded() {
        let mut m = Marks::default();
        let a: std::net::IpAddr = "10.0.0.20".parse().unwrap();
        for port in 0..3 * MAX_TRACKS as u32 {
            let t = TcpSeg { seq: port * 7, wire_len: 10, ..TcpSeg::default() };
            m.push((a, port as u16), (a, 80), &t);
        }
        assert!(m.map.len() <= MAX_TRACKS && m.order.len() == m.map.len());
        let mut track = Track::new(0);
        for i in 0..500i64 {
            track.note(i * 10, i * 10 + 1);
        }
        assert!(track.seen.len() <= MAX_RANGES);
    }
}
