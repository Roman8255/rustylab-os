//! Classic pcap files (the format `tcpdump -w` writes).
use super::{RawPacket, LINK_ETHERNET};
use std::io::{ErrorKind, Read};

/// No Ethernet capture has records longer than this; a bigger one means a broken file.
const MAX_RECORD: u32 = 262_144;
const MAGIC_US: u32 = 0xa1b2_c3d4;
const MAGIC_NS: u32 = 0xa1b2_3c4d;
const MAGIC_NG: u32 = 0x0a0d_0d0a;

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
            return Err("This is a pcapng file. Save it as pcap and open it again".into());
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

/// Reads all packets of a pcap file kept in memory, at most `max`.
pub fn from_bytes(data: &[u8], max: usize) -> Result<Vec<RawPacket>, String> {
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
        assert!(err(&[0x0a, 0x0d, 0x0d, 0x0a, 1, 2]).contains("Save it as pcap"));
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
}
