//! QUIC. The Initial packets of a client are encrypted with keys that anybody can derive
//! from the packet (RFC 9001, 5.2), so the ClientHello inside them, and with it the server
//! name, can be read. Everything after them is private and stays unread.
use super::{hex, ja4, Parser};
use crate::traffic::{streams, CryptoParts, Decoded, Proto};
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::aes::cipher::BlockEncrypt;
use aes_gcm::{aes::Aes128, Aes128Gcm};

/// RFC 9001, 5.2.
const SALT_V1: [u8; 20] = [
    0x38, 0x76, 0x2c, 0xf7, 0xf5, 0x59, 0x34, 0xb3, 0x4d, 0x17, 0x9a, 0xe6, 0xa4, 0xc8, 0x0c, 0xad, 0xcc, 0xbb, 0x7f, 0x0a,
];
/// Pieces of the ClientHello taken from one packet.
const MAX_PARTS: usize = 64;

/// HMAC-SHA256 with a key of at most one block.
fn hmac(key: &[u8], data: &[u8]) -> [u8; 32] {
    let pad = |x: u8| {
        let mut block = [x; 64];
        block.iter_mut().zip(key).for_each(|(b, k)| *b ^= k);
        block.to_vec()
    };
    let mut inner = pad(0x36);
    inner.extend_from_slice(data);
    let mut outer = pad(0x5c);
    outer.extend_from_slice(&ja4::sha256(&inner));
    ja4::sha256(&outer)
}

/// HKDF-Expand-Label of TLS 1.3 with an empty context, for at most 32 bytes.
fn expand<const N: usize>(secret: &[u8], label: &str) -> [u8; N] {
    let mut info = (N as u16).to_be_bytes().to_vec();
    info.push(6 + label.len() as u8);
    info.extend_from_slice(b"tls13 ");
    info.extend_from_slice(label.as_bytes());
    // no context, then the number of the only block
    info.extend([0, 1]);
    let mut out = [0; N];
    out.iter_mut().zip(hmac(secret, &info)).for_each(|(o, b)| *o = b);
    out
}

/// What protects the packets one side sends first.
pub(super) struct Keys {
    pub key: [u8; 16],
    pub iv: [u8; 12],
    pub hp: [u8; 16],
}

impl Keys {
    /// The client's keys, from the connection ID it chose for the server.
    pub fn client(dcid: &[u8]) -> Keys {
        let secret: [u8; 32] = expand(&hmac(&SALT_V1, dcid), "client in");
        Keys { key: expand(&secret, "quic key"), iv: expand(&secret, "quic iv"), hp: expand(&secret, "quic hp") }
    }

    /// The bytes that hide the first byte and the packet number.
    pub fn mask(&self, sample: &[u8]) -> Option<[u8; 5]> {
        let mut block: aes_gcm::aes::Block = <[u8; 16]>::try_from(sample).ok()?.into();
        Aes128::new(&self.hp.into()).encrypt_block(&mut block);
        let mut mask = [0; 5];
        mask.iter_mut().zip(block).for_each(|(m, b)| *m = b);
        Some(mask)
    }

    pub fn nonce(&self, number: u32) -> [u8; 12] {
        let mut nonce = self.iv;
        nonce.iter_mut().rev().zip(number.to_le_bytes()).for_each(|(n, b)| *n ^= b);
        nonce
    }
}

/// A variable length integer and the bytes it takes.
fn varint(b: &[u8]) -> Option<(usize, usize)> {
    let first = *b.first()?;
    let size = 1usize << (first >> 6);
    let value = b.get(1..size)?.iter().fold(u64::from(first & 0x3f), |v, &x| v << 8 | u64::from(x));
    Some((usize::try_from(value).ok()?, size))
}

fn take(b: &mut &[u8]) -> Option<usize> {
    let (value, size) = varint(b)?;
    *b = b.get(size..)?;
    Some(value)
}

/// The CRYPTO frames of a decrypted Initial packet; reading stops at a frame it may not hold.
fn crypto(mut b: &[u8]) -> Vec<(usize, Vec<u8>)> {
    let mut parts = Vec::new();
    let mut read = || -> Option<()> {
        while parts.len() < MAX_PARTS {
            match take(&mut b)? {
                // padding and ping
                0 | 1 => {}
                kind @ (2 | 3) => {
                    take(&mut b)?;
                    take(&mut b)?;
                    let ranges = take(&mut b)?;
                    take(&mut b)?;
                    for _ in 0..ranges.min(256).checked_mul(2)? {
                        take(&mut b)?;
                    }
                    if kind == 3 {
                        for _ in 0..3 {
                            take(&mut b)?;
                        }
                    }
                }
                6 => {
                    let at = take(&mut b)?;
                    let length = take(&mut b)?;
                    let data = b.get(..length)?;
                    b = b.get(length..)?;
                    if at.checked_add(length)? <= streams::HEAD_BYTES {
                        parts.push((at, data.to_vec()));
                    }
                }
                _ => return None,
            }
        }
        Some(())
    };
    let _ = read();
    parts
}

/// The bytes from the start of the ClientHello up to the first gap.
fn start_of(parts: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut sorted: Vec<&(usize, Vec<u8>)> = parts.iter().collect();
    sorted.sort_by_key(|p| p.0);
    let mut out = Vec::new();
    for (at, data) in sorted {
        match out.len().checked_sub(*at) {
            Some(known) => out.extend_from_slice(data.get(known..).unwrap_or_default()),
            None => break,
        }
    }
    out
}

impl Parser<'_> {
    /// Only long headers are recognised.
    pub(super) fn quic(&mut self, at: usize) -> Option<()> {
        let first = self.u8(at)?;
        if first & 0x80 == 0 {
            return Some(());
        }
        let version = self.u32(at + 1)?;
        let dcid_len = usize::from(self.u8(at + 5)?);
        // Version negotiation has version 0 and need not set the fixed bit.
        if version != 0 && (first & 0x40 == 0 || dcid_len > 20) {
            return Some(());
        }
        let dcid = self.bytes(at + 6, dcid_len)?;
        let scid_at = at + 6 + dcid_len;
        let scid_len = usize::from(self.u8(scid_at)?);
        let scid = self.bytes(scid_at + 1, scid_len)?;
        let kind = match (version, (first >> 4) & 3) {
            (0, _) => "Version negotiation",
            (1, 0) => "Initial",
            (1, 1) => "0-RTT",
            (1, 2) => "Handshake",
            (1, 3) => "Retry",
            _ => "Long header",
        };
        self.d.proto = Proto::Quic;
        self.layer("QUIC", at, self.f.len());
        self.field("Packet type", kind, at, at + 1);
        self.field("Version", format!("0x{version:08x}"), at + 1, at + 5);
        self.field("Destination connection ID", hex(dcid), at + 6, scid_at);
        self.field("Source connection ID", hex(scid), scid_at + 1, scid_at + 1 + scid_len);
        self.d.info = format!("{kind}, DCID={}", hex(dcid));
        if kind == "Initial" {
            let _ = self.quic_initial(at, scid_at + 1 + scid_len, dcid);
        }
        Some(())
    }

    /// Removes both protections and reads the ClientHello. Anything that does not fit, a
    /// server's packet or a cut one, fails the authentication and stays a header.
    fn quic_initial(&mut self, start: usize, mut at: usize, dcid: &[u8]) -> Option<()> {
        let (token, size) = varint(self.rest(at))?;
        at = at.checked_add(size)?.checked_add(token)?;
        let (length, size) = varint(self.rest(at))?;
        let number_at = at + size;
        let end = number_at.checked_add(length)?;
        let keys = Keys::client(dcid);
        let mask = keys.mask(self.bytes(number_at.checked_add(4)?, 16)?)?;
        let [m0, m1, m2, m3, m4] = mask;
        let first = self.u8(start)? ^ (m0 & 0x0f);
        let number_len = usize::from(first & 3) + 1;
        let mut header = self.bytes(start, number_at - start + number_len)?.to_vec();
        *header.first_mut()? = first;
        let mut number = 0u32;
        for (byte, m) in header.iter_mut().skip(number_at - start).zip([m1, m2, m3, m4]) {
            *byte ^= m;
            number = number << 8 | u32::from(*byte);
        }
        let payload = (number_at + number_len, end);
        let msg = self.bytes(payload.0, end.checked_sub(payload.0)?)?;
        let cipher = Aes128Gcm::new(&keys.key.into());
        let plain = cipher.decrypt(&keys.nonce(number).into(), Payload { msg, aad: &header }).ok()?;
        self.field("Packet number", number, number_at, payload.0);
        let parts = crypto(&plain);
        self.quic_hello(&start_of(&parts), payload);
        if self.d.server_name.is_none() && !parts.is_empty() {
            let connection = dcid.iter().fold(0x811c_9dc5u32, |h, &b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
            self.d.quic = Some(Box::new(CryptoParts { connection, parts }));
        }
        Some(())
    }

    /// Reads the handshake as TLS does. Its fields point at the encrypted bytes they came from.
    fn quic_hello(&mut self, message: &[u8], payload: (usize, usize)) {
        if message.first() != Some(&1) {
            return;
        }
        let layers = self.layers.is_some().then(Vec::new);
        let mut tls = Parser { f: message, ip_end: None, d: Decoded::default(), layers, over_quic: true };
        tls.layer("TLS", 0, message.len());
        let _ = tls.tls_handshake(0, message.len());
        if let (Some(all), Some(mut found)) = (&mut self.layers, tls.layers) {
            for layer in &mut found {
                layer.range = payload;
                layer.fields.iter_mut().for_each(|f| f.range = payload);
            }
            all.append(&mut found);
        }
        if let Some(name) = tls.d.server_name {
            self.d.info = self.d.info.replacen("Initial", &format!("Initial (SNI={name})"), 1);
            self.d.server_name = Some(name);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
