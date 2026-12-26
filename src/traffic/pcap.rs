//! Capture files: classic pcap (the format `tcpdump -w` writes) and, for files only,
//! pcapng (what Wireshark writes). Live capture streams classic pcap.
use super::{RawPacket, LINK_ETHERNET};
use std::io::{ErrorKind, Read};

/// No Ethernet capture has records longer than this; a bigger one means a broken file.
const MAX_RECORD: u32 = 262_144;
const MAGIC_US: u32 = 0xa1b2_c3d4;
const MAGIC_NS: u32 = 0xa1b2_3c4d;
const MAGIC_NG: u32 = 0x0a0d_0d0a;

// pcapng block types. `MAGIC_NG` is the section header; it reads the same in both byte orders.
const BYTE_ORDER: u32 = 0x1a2b_3c4d;
const INTERFACE: u32 = 1;
const OLD_PACKET: u32 = 2;
const SIMPLE_PACKET: u32 = 3;
const ENHANCED_PACKET: u32 = 6;
/// Most interfaces described in one section; a file with more is not a home capture.
const MAX_INTERFACES: usize = 256;

pub struct Reader<R: Read> {
    inner: R,
    big_endian: bool,
    nanos: bool,
}

/// `Ok(false)` when the stream ends before `buf` is full.
fn fill(r: &mut impl Read, buf: &mut [u8]) -> Result<bool, String> {
    match r.read_exact(buf) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(format!("Could not read the capture: {e}")),
    }
}

fn word(b: [u8; 4], big_endian: bool) -> u32 {
    if big_endian { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }
}

fn four(r: &mut impl Read) -> Result<Option<[u8; 4]>, String> {
    let mut b = [0u8; 4];
    Ok(fill(r, &mut b)?.then_some(b))
}

impl<R: Read> Reader<R> {
    /// Reads the file header. Refuses anything that is not Ethernet pcap.
    pub fn new(mut inner: R) -> Result<Self, String> {
        let short = || "Not a pcap file: it is too short".to_string();
        let magic = four(&mut inner)?.ok_or_else(short)?;
        let (le, be) = (u32::from_le_bytes(magic), u32::from_be_bytes(magic));
        if le == MAGIC_NG {
            return Err("Live capture must be classic pcap, not pcapng".into());
        }
        let (big_endian, nanos) = match (le, be) {
            (MAGIC_US, _) => (false, false),
            (MAGIC_NS, _) => (false, true),
            (_, MAGIC_US) => (true, false),
            (_, MAGIC_NS) => (true, true),
            _ => return Err("Not a pcap file".into()),
        };
        // Version, time zone, accuracy and snap length are not needed.
        for _ in 0..4 {
            four(&mut inner)?.ok_or_else(short)?;
        }
        let link = word(four(&mut inner)?.ok_or_else(short)?, big_endian);
        if link != LINK_ETHERNET {
            return Err(format!("Only Ethernet captures can be opened (this one has link type {link})"));
        }
        Ok(Reader { inner, big_endian, nanos })
    }

    /// `Ok(None)` at the end of the stream; a packet cut off by the end counts as the end.
    pub fn next_packet(&mut self) -> Result<Option<RawPacket>, String> {
        let mut head = [0u32; 4];
        for h in &mut head {
            match four(&mut self.inner)? {
                Some(b) => *h = word(b, self.big_endian),
                None => return Ok(None),
            }
        }
        let [secs, frac, incl, orig] = head;
        if incl > MAX_RECORD {
            return Err(format!("The capture is damaged: a packet claims to be {incl} bytes long"));
        }
        let mut data = vec![0u8; incl as usize];
        if !fill(&mut self.inner, &mut data)? {
            return Ok(None);
        }
        let micros = if self.nanos { frac / 1000 } else { frac };
        let ts_us = u64::from(secs).saturating_mul(1_000_000).saturating_add(u64::from(micros));
        Ok(Some(RawPacket { ts_us, orig_len: orig.max(incl), data }))
    }
}

/// A whole pcap file holding these packets.
pub fn to_bytes<'a>(packets: impl IntoIterator<Item = &'a RawPacket>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC_US.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes());
    for v in [0, 0, MAX_RECORD, LINK_ETHERNET] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for p in packets {
        let data = p.data.get(..p.data.len().min(MAX_RECORD as usize)).unwrap_or_default();
        let len = data.len() as u32;
        let secs = u32::try_from(p.ts_us / 1_000_000).unwrap_or(u32::MAX);
        for v in [secs, (p.ts_us % 1_000_000) as u32, len, p.orig_len.max(len)] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(data);
    }
    out
}

/// What a pcapng interface block says about the packets that name it.
#[derive(Clone, Copy)]
struct Interface {
    ethernet: bool,
    /// `if_snaplen`; 0 means no limit.
    snaplen: u32,
    /// `if_tsresol`: how many ticks make a second.
    per_second: u128,
    /// `if_tsoffset`: seconds to add to every time.
    offset: i64,
}

const BAD_NG: &str = "The pcapng file is damaged";

fn u16_at(data: &[u8], at: usize, big_endian: bool) -> Option<u16> {
    let b: [u8; 2] = data.get(at..at.checked_add(2)?)?.try_into().ok()?;
    Some(if big_endian { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) })
}

fn u32_at(data: &[u8], at: usize, big_endian: bool) -> Option<u32> {
    let b: [u8; 4] = data.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(word(b, big_endian))
}

/// The body of an interface description block.
fn interface(body: &[u8], be: bool) -> Option<Interface> {
    let mut i = Interface { ethernet: u32::from(u16_at(body, 0, be)?) == LINK_ETHERNET, snaplen: u32_at(body, 4, be)?, per_second: 1_000_000, offset: 0 };
    let mut at = 8;
    // Options: code, length, value padded to four bytes. Code 0 ends the list.
    while let (Some(code), Some(len)) = (u16_at(body, at, be), u16_at(body, at + 2, be)) {
        let len = usize::from(len);
        let Some(value) = body.get(at + 4..at + 4 + len) else { break };
        match (code, value) {
            (0, _) => break,
            (9, &[r, ..]) => {
                let exp = u32::from(r & 0x7f);
                let per = if r & 0x80 == 0 { 10u128.checked_pow(exp) } else { 1u128.checked_shl(exp) };
                // A resolution that does not fit is nonsense: the times come out as zero.
                i.per_second = per.unwrap_or(u128::MAX);
            }
            (14, v) if v.len() == 8 => {
                let b: [u8; 8] = v.try_into().ok()?;
                i.offset = if be { i64::from_be_bytes(b) } else { i64::from_le_bytes(b) };
            }
            _ => {}
        }
        at += 4 + len.div_ceil(4) * 4;
    }
    Some(i)
}

fn micros(i: &Interface, high: u32, low: u32) -> u64 {
    let ticks = u128::from(high) << 32 | u128::from(low);
    let us = ticks.saturating_mul(1_000_000) / i.per_second;
    let us = u64::try_from(us).unwrap_or(u64::MAX);
    us.saturating_add_signed(i.offset.saturating_mul(1_000_000))
}

/// The packet of a block, `None` for other blocks and for packets of non-Ethernet interfaces.
fn ng_packet(kind: u32, body: &[u8], be: bool, interfaces: &[Interface]) -> Result<Option<RawPacket>, String> {
    let get = |at| u32_at(body, at, be).ok_or(BAD_NG);
    let (id, ts, incl, orig, start) = match kind {
        ENHANCED_PACKET => (get(0)? as usize, Some((get(4)?, get(8)?)), Some(get(12)?), get(16)?, 20),
        // The obsolete packet block: a 16-bit interface and a drop count share the first word.
        OLD_PACKET => (usize::from(u16_at(body, 0, be).ok_or(BAD_NG)?), Some((get(4)?, get(8)?)), Some(get(12)?), get(16)?, 20),
        SIMPLE_PACKET => (0, None, None, get(0)?, 4),
        _ => return Ok(None),
    };
    let i = interfaces.get(id).ok_or(BAD_NG)?;
    if !i.ethernet {
        return Ok(None);
    }
    let rest = body.get(start..).unwrap_or_default();
    // A simple packet has no captured length: the snap length and the block give it.
    let incl = incl.unwrap_or_else(|| {
        let snap = if i.snaplen == 0 { u32::MAX } else { i.snaplen };
        orig.min(snap).min(u32::try_from(rest.len()).unwrap_or(u32::MAX))
    });
    if incl > MAX_RECORD {
        return Err(format!("The capture is damaged: a packet claims to be {incl} bytes long"));
    }
    let data = rest.get(..incl as usize).ok_or(BAD_NG)?.to_vec();
    let ts_us = ts.map_or(0, |(high, low)| micros(i, high, low));
    Ok(Some(RawPacket { ts_us, orig_len: orig.max(incl), data }))
}

/// Reads a whole pcapng file, at most `max` packets. A block cut off by the end counts
/// as the end.
fn pcapng(data: &[u8], max: usize) -> Result<Vec<RawPacket>, String> {
    let mut out = Vec::new();
    let mut interfaces: Vec<Interface> = Vec::new();
    let (mut at, mut big_endian) = (0usize, false);
    let (mut ethernet, mut other) = (false, false);
    while out.len() < max {
        let Some(kind) = u32_at(data, at, big_endian) else { break };
        if kind == MAGIC_NG {
            // A new section: its own byte order and its own interfaces.
            let Some(order) = u32_at(data, at + 8, false) else { break };
            big_endian = match order {
                BYTE_ORDER => false,
                x if x == BYTE_ORDER.swap_bytes() => true,
                _ => return Err(BAD_NG.into()),
            };
            interfaces.clear();
        }
        let Some(total) = u32_at(data, at + 4, big_endian) else { break };
        let total = total as usize;
        if total < 12 || total % 4 != 0 {
            return Err(BAD_NG.into());
        }
        let Some(block) = at.checked_add(total).and_then(|end| data.get(at..end)) else { break };
        if u32_at(block, total - 4, big_endian) != u32::try_from(total).ok() {
            return Err(BAD_NG.into());
        }
        let body = block.get(8..total - 4).unwrap_or_default();
        if kind == INTERFACE {
            if interfaces.len() >= MAX_INTERFACES {
                return Err(BAD_NG.into());
            }
            let i = interface(body, big_endian).ok_or(BAD_NG)?;
            ethernet |= i.ethernet;
            other |= !i.ethernet;
            interfaces.push(i);
        } else if let Some(p) = ng_packet(kind, body, big_endian, &interfaces)? {
            out.push(p);
        }
        at += total;
    }
    if other && !ethernet {
        return Err("Only Ethernet captures can be opened".into());
    }
    Ok(out)
}

/// Reads all packets of a pcap or pcapng file kept in memory, at most `max`.
pub fn from_bytes(data: &[u8], max: usize) -> Result<Vec<RawPacket>, String> {
    if data.starts_with(&MAGIC_NG.to_le_bytes()) {
        return pcapng(data, max);
    }
    let mut r = Reader::new(data)?;
    let mut out = Vec::new();
    while out.len() < max {
        match r.next_packet()? {
            Some(p) => out.push(p),
            None => break,
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two() -> Vec<RawPacket> {
        vec![
            RawPacket { ts_us: 1_700_000_000_123_456, orig_len: 60, data: vec![7; 60] },
            RawPacket { ts_us: 1_700_000_001_000_001, orig_len: 1500, data: vec![9; 96] },
        ]
    }

    /// A header and one record in the given byte order.
    fn file(be: bool, magic: u32, link: u32, frac: u32, incl: u32, body: &[u8]) -> Vec<u8> {
        let w = |v: u32| if be { v.to_be_bytes() } else { v.to_le_bytes() };
        let mut f = Vec::new();
        for v in [magic, 0x0004_0002, 0, 0, 65535, link, 5, frac, incl, incl] {
            f.extend(w(v));
        }
        f.extend_from_slice(body);
        f
    }

    #[test]
    fn round_trip() {
        let bytes = to_bytes(&two());
        assert_eq!(from_bytes(&bytes, 100).unwrap(), two());
        assert_eq!(from_bytes(&bytes, 1).unwrap().len(), 1);
    }

    #[test]
    fn both_byte_orders_and_time_units() {
        for be in [false, true] {
            for (magic, frac) in [(MAGIC_US, 250), (MAGIC_NS, 250_999)] {
                let p = from_bytes(&file(be, magic, 1, frac, 4, &[1, 2, 3, 4]), 10).unwrap();
                assert_eq!(p, vec![RawPacket { ts_us: 5_000_250, orig_len: 4, data: vec![1, 2, 3, 4] }]);
            }
        }
    }

    #[test]
    fn errors() {
        let err = |b: &[u8]| from_bytes(b, 10).unwrap_err();
        assert!(err(b"hello world, this is text....").contains("Not a pcap"));
        assert!(err(&[1, 2]).contains("too short"));
        assert!(err(&file(false, MAGIC_US, 113, 0, 0, &[])).contains("113"));
        assert!(err(&file(false, MAGIC_US, 1, 0, MAX_RECORD + 1, &[])).contains("damaged"));
        assert!(err(&file(true, MAGIC_US, 1, 0, u32::MAX, &[])).contains("damaged"));
    }

    #[test]
    fn every_truncation_ends_the_stream() {
        let bytes = to_bytes(&two());
        for n in 0..bytes.len() {
            match from_bytes(&bytes[..n], 10) {
                Ok(p) => assert!(n >= 24 && p.len() < 2),
                Err(_) => assert!(n < 24),
            }
        }
    }

    /// One pcapng block in the given byte order.
    fn block(be: bool, kind: u32, body: &[u8]) -> Vec<u8> {
        let w = |v: u32| if be { v.to_be_bytes() } else { v.to_le_bytes() };
        let mut body = body.to_vec();
        body.resize(body.len().div_ceil(4) * 4, 0);
        let total = body.len() as u32 + 12;
        [&w(kind)[..], &w(total), &body, &w(total)].concat()
    }

    fn words(be: bool, values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| if be { v.to_be_bytes() } else { v.to_le_bytes() }).collect()
    }

    fn half(be: bool, v: u16) -> [u8; 2] {
        if be { v.to_be_bytes() } else { v.to_le_bytes() }
    }

    fn section(be: bool) -> Vec<u8> {
        block(be, MAGIC_NG, &words(be, &[BYTE_ORDER, 1, u32::MAX, u32::MAX]))
    }

    fn iface(be: bool, link: u16, options: &[(u16, &[u8])]) -> Vec<u8> {
        let mut b = [&half(be, link)[..], &[0, 0], &words(be, &[0])].concat();
        for (code, value) in options {
            b.extend(half(be, *code));
            b.extend(half(be, value.len() as u16));
            b.extend_from_slice(value);
            b.resize(b.len().div_ceil(4) * 4, 0);
        }
        block(be, INTERFACE, &b)
    }

    fn enhanced(be: bool, id: u32, ticks: u64, data: &[u8]) -> Vec<u8> {
        let head = [id, (ticks >> 32) as u32, ticks as u32, data.len() as u32, 100];
        block(be, ENHANCED_PACKET, &[words(be, &head), data.to_vec()].concat())
    }

    #[test]
    fn pcapng_reads_both_byte_orders_and_block_kinds() {
        for be in [false, true] {
            let simple = block(be, SIMPLE_PACKET, &[words(be, &[3]), vec![7, 8, 9]].concat());
            let old = block(be, OLD_PACKET, &[half(be, 0).to_vec(), half(be, 0).to_vec(), words(be, &[0, 2_000_000, 2, 2]), vec![5, 6]].concat());
            let file = [section(be), iface(be, 1, &[]), block(be, 0x0bad, b"skip me"), enhanced(be, 0, 1_500_000, &[1, 2, 3, 4, 5]), simple, old].concat();
            let p = from_bytes(&file, 10).unwrap();
            assert_eq!(p, vec![
                RawPacket { ts_us: 1_500_000, orig_len: 100, data: vec![1, 2, 3, 4, 5] },
                RawPacket { ts_us: 0, orig_len: 3, data: vec![7, 8, 9] },
                RawPacket { ts_us: 2_000_000, orig_len: 2, data: vec![5, 6] },
            ]);
            assert_eq!(from_bytes(&file, 2).unwrap().len(), 2);
        }
    }

    #[test]
    fn pcapng_time_units_offset_sections_and_other_links() {
        // nanoseconds plus an offset of 10 s; then 2^-10 s in a new big-endian section
        let ten = 10i64.to_le_bytes();
        let file = [
            section(false),
            iface(false, 1, &[(9, &[9]), (14, &ten)]),
            enhanced(false, 0, 3_000_000_500, &[1]),
            section(true),
            iface(true, 101, &[]),
            iface(true, 1, &[(9, &[0x80 | 10])]),
            enhanced(true, 0, 0, &[9]),
            enhanced(true, 1, 2048, &[2]),
        ]
        .concat();
        let p = from_bytes(&file, 10).unwrap();
        assert_eq!(p.iter().map(|p| (p.ts_us, p.data[0])).collect::<Vec<_>>(), vec![(13_000_000, 1), (2_000_000, 2)]);
        // a silly resolution must not overflow
        let odd = [section(false), iface(false, 1, &[(9, &[127])]), enhanced(false, 0, u64::MAX, &[1])].concat();
        assert_eq!(from_bytes(&odd, 10).unwrap()[0].ts_us, 0);
        let raw = [section(false), iface(false, 113, &[]), enhanced(false, 0, 0, &[1])].concat();
        assert!(from_bytes(&raw, 10).unwrap_err().contains("Ethernet"));
    }

    #[test]
    fn damaged_and_truncated_pcapng() {
        let good = [section(false), iface(false, 1, &[(9, &[6])]), enhanced(false, 0, 1, &[1, 2, 3, 4])].concat();
        for n in 4..good.len() {
            assert!(from_bytes(&good[..n], 10).is_ok_and(|p| p.is_empty()), "{n}");
        }
        for (at, value) in [(4usize, 13u32), (4, 8), (good.len() - 4, 99), (8, 5)] {
            let mut bad = good.clone();
            bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert!(from_bytes(&bad, 10).is_err(), "{at} {value}");
        }
        // no such interface, a length beyond the block, a length beyond the limit
        let lost = [section(false), enhanced(false, 0, 1, &[1])].concat();
        assert!(from_bytes(&lost, 10).is_err());
        for incl in [64, u32::MAX] {
            let b = block(false, ENHANCED_PACKET, &words(false, &[0, 0, 0, incl, incl]));
            assert!(from_bytes(&[section(false), iface(false, 1, &[]), b].concat(), 10).is_err(), "{incl}");
        }
        let many = [section(false), iface(false, 1, &[]).repeat(MAX_INTERFACES + 1)].concat();
        assert!(from_bytes(&many, 10).is_err());
        // no byte sequence may panic
        for at in 0..good.len() {
            for byte in [0, 1, 0x80, 0xff] {
                let mut mutated = good.clone();
                mutated[at] = byte;
                let _ = from_bytes(&mutated, 10);
            }
        }
    }
}
