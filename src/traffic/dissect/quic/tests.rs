//! The example of RFC 9001, Appendix A, and hellos split over packets.
use super::*;
use crate::traffic::dissect::{dissect, layers};
use crate::traffic::flows::Store;
use crate::traffic::streams::tests::{client_hello, raw};

const DCID: [u8; 8] = [0x83, 0x94, 0xc8, 0xf0, 0x3e, 0x51, 0x57, 0x08];

fn unhex(s: &str) -> Vec<u8> {
    let digits: Vec<u8> = s.chars().filter(|c| !c.is_whitespace()).map(|c| c.to_digit(16).expect("hex") as u8).collect();
    digits.chunks(2).map(|c| c[0] << 4 | c[1]).collect()
}

/// The CRYPTO frame of A.2.
fn rfc_frame() -> Vec<u8> {
    unhex(
        "060040f1010000ed0303ebf8fa56f129 39b9584a3896472ec40bb863cfd3e868
         04fe3a47f06a2b69484c000004130113 02010000c000000010000e00000b6578
         616d706c652e636f6dff01000100000a 00080006001d00170018001000070005
         04616c706e0005000501000000000033 00260024001d00209370b2c9caa47fba
         baf4559fedba753de171fa71f50f1ce1 5d43e994ec74d748002b000302030400
         0d0010000e0403050306030203080408 050806002d00020101001c0002400100
         3900320408ffffffffffffffff050480 00ffff07048000ffff08011001048000
         75300901100f088394c8f03e51570806 048000ffff",
    )
}

/// An Initial packet of the client as it goes over the wire, with a 4-byte packet number.
pub(crate) fn initial(number: u32, frames: &[u8]) -> Vec<u8> {
    let mut payload = frames.to_vec();
    payload.resize(payload.len().max(1162), 0);
    let mut header = unhex("c3 00000001 08 8394c8f03e515708 00 00");
    header.extend((0x4000 | (payload.len() + 4 + 16) as u16).to_be_bytes());
    let number_at = header.len();
    header.extend(number.to_be_bytes());
    let keys = Keys::client(&DCID);
    let cipher = Aes128Gcm::new(&keys.key.into());
    let sealed = cipher.encrypt(&keys.nonce(number).into(), Payload { msg: &payload, aad: &header }).expect("encrypts");
    let mask = keys.mask(&sealed[..16]).expect("sample");
    header[0] ^= mask[0] & 0x0f;
    for i in 0..4 {
        header[number_at + i] ^= mask[1 + i];
    }
    header.extend(sealed);
    header
}

/// The datagram in an Ethernet frame, from the home device to port 443.
pub(crate) fn udp(datagram: &[u8]) -> Vec<u8> {
    let mut f = vec![2, 0, 0, 0, 0, 1, 2, 0, 0, 0, 0, 2, 8, 0, 0x45, 0];
    f.extend((28 + datagram.len() as u16).to_be_bytes());
    f.extend([0, 1, 0x40, 0, 64, 17, 0, 0, 10, 0, 0, 20, 192, 0, 2, 7]);
    f.extend(51000u16.to_be_bytes());
    f.extend(443u16.to_be_bytes());
    f.extend((8 + datagram.len() as u16).to_be_bytes());
    f.extend([0, 0]);
    f.extend_from_slice(datagram);
    f
}

/// A CRYPTO frame with a 2-byte position and length.
fn piece(at: usize, data: &[u8]) -> Vec<u8> {
    let mut f = vec![6];
    f.extend((0x4000 | at as u16).to_be_bytes());
    f.extend((0x4000 | data.len() as u16).to_be_bytes());
    f.extend_from_slice(data);
    f
}

#[test]
fn keys_and_packet_of_the_rfc() {
    let keys = Keys::client(&DCID);
    assert_eq!(keys.key.to_vec(), unhex("1f369613dd76d5467730efcbe3b1a22d"));
    assert_eq!(keys.iv.to_vec(), unhex("fa044b2f42a3fd3b46fb255c"));
    assert_eq!(keys.hp.to_vec(), unhex("9f50449e04a0e810283a1e9933adedd2"));
    let packet = initial(2, &rfc_frame());
    assert_eq!(packet.len(), 1200);
    assert_eq!(packet[..32], unhex("c000000001088394c8f03e5157080000 449e7b9aec34d1b1c98dd7689fb8ec11"));
    assert_eq!(packet[1184..], unhex("e221af44860018ab0856972e194cd934"));
}

#[test]
fn a_server_name_is_read_from_an_initial_packet() {
    let frame = udp(&initial(2, &rfc_frame()));
    let d = dissect(&frame);
    assert_eq!(d.proto, Proto::Quic);
    assert_eq!(d.server_name.as_deref(), Some("example.com"));
    assert!(d.info.starts_with("Initial (SNI=example.com), DCID=8394"), "{}", d.info);
    assert!(d.quic.is_none());
    let tree = layers(&frame);
    let tls = tree.iter().find(|l| l.name == "TLS").expect("a TLS layer");
    let value = |name: &str| tls.fields.iter().find(|f| f.name == name).map(|f| f.value.as_str());
    assert_eq!(value("Server name (SNI)"), Some("example.com"));
    assert_eq!(value("ALPN"), Some("alpn"));
    assert!(value("JA4").is_some_and(|j| j.starts_with("q13d")), "{:?}", value("JA4"));
    assert!(tls.fields.iter().all(|f| f.range.0 >= 42 && f.range.1 <= frame.len()));
}

#[test]
fn a_hello_over_two_packets_in_any_order() {
    let record = client_hello(Some("split.example.net"));
    let message = &record[5..];
    let (a, b) = (udp(&initial(0, &piece(0, &message[..1000]))), udp(&initial(1, &piece(1000, &message[1000..]))));
    assert_eq!(dissect(&a).server_name, None);
    // some clients also send the pieces of one packet back to front
    let turned = udp(&initial(0, &[piece(500, &message[500..1000]), piece(0, &message[..500])].concat()));
    for frames in [[&a, &b], [&b, &a], [&turned, &b]] {
        let mut s = Store::default();
        for f in frames {
            s.push(raw(f.clone()));
        }
        assert_eq!(s.flows()[0].name.as_deref(), Some("split.example.net"));
        assert!(s.packets().iter().all(|p| p.d.quic.is_none()));
    }
}

#[test]
fn changed_and_cut_packets_stay_headers() {
    let good = udp(&initial(2, &rfc_frame()));
    let mut bad = good.clone();
    *bad.last_mut().expect("bytes") ^= 1;
    let d = dissect(&bad);
    assert_eq!((d.proto, d.server_name), (Proto::Quic, None));
    assert!(layers(&bad).iter().all(|l| l.name != "TLS"));
    for n in 0..good.len() {
        assert_eq!(dissect(&good[..n]).server_name, None, "{n}");
        layers(&good[..n]);
    }
    // frames that are cut off or unknown end the reading
    for frames in [&[6u8, 0x40][..], &[6, 0, 0x7f, 0xff, 1], &[2, 1, 0, 0xbf, 0xff, 0xff, 0xff], &[0xff; 9]] {
        assert_eq!(dissect(&udp(&initial(3, frames))).server_name, None);
    }
}
