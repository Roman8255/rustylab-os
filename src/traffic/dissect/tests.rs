//! Whole frames through [`dissect`] and [`layers`].
use super::*;
use crate::traffic::{Proto, Transport};

/// Every range lies inside the frame and no string can upset a terminal or a page.
pub fn check(frame: &[u8]) -> Decoded {
    let d = dissect(frame);
    let tree = layers(frame);
    // building the tree must not change what is understood about the frame
    assert_eq!(format!("{d:?}"), format!("{:?}", parse(frame, Some(Vec::new())).d));
    let mut texts = vec![&d.info, &d.src_mac, &d.dst_mac];
    texts.extend(d.server_name.as_ref());
    texts.extend(d.names.iter().map(|n| &n.1));
    for l in &tree {
        assert!(l.range.0 <= l.range.1 && l.range.1 <= frame.len(), "{l:?}");
        for f in &l.fields {
            assert!(f.range.0 <= f.range.1 && f.range.1 <= frame.len(), "{f:?}");
            texts.push(&f.value);
        }
    }
    for t in texts {
        assert!(t.len() <= 1200 && !t.chars().any(char::is_control), "{t:?}");
    }
    d
}

/// Every length of a good frame. A cut frame never names a different server.
pub fn truncate(frame: &[u8]) {
    let whole = check(frame).server_name;
    for n in 0..frame.len() {
        let part = check(&frame[..n]).server_name;
        assert!(part.is_none() || part == whole, "{n}: {part:?} {whole:?}");
    }
}

/// Frames with the same key are decoded along the same path.
pub fn shape(frame: &[u8]) -> (&'static str, Vec<&'static str>, bool) {
    let d = dissect(frame);
    let fields = layers(frame).iter().flat_map(|l| l.fields.iter().map(|f| f.name)).collect();
    (d.proto.label(), fields, d.src_port < d.dst_port)
}

fn eth(kind: u16, body: &[u8]) -> Vec<u8> {
    let mut f = vec![2, 0x4c, 0xab, 0, 0, 1, 2, 0x4c, 0xab, 0, 0, 10];
    f.extend(kind.to_be_bytes());
    f.extend_from_slice(body);
    f
}

fn ip4(proto: u8, frag: u16, body: &[u8]) -> Vec<u8> {
    let mut p = vec![0x45, 0];
    p.extend((20 + body.len() as u16).to_be_bytes());
    p.extend([0, 1]);
    p.extend(frag.to_be_bytes());
    p.extend([64, proto, 0, 0, 10, 0, 0, 10, 192, 0, 2, 7]);
    p.extend_from_slice(body);
    p
}

fn ip6(next: u8, body: &[u8]) -> Vec<u8> {
    let mut p = vec![0x60, 0, 0, 0];
    p.extend((body.len() as u16).to_be_bytes());
    p.extend([next, 64]);
    for last in [1u8, 2] {
        p.extend([0xfd, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, last]);
    }
    p.extend_from_slice(body);
    p
}

fn udp(sp: u16, dp: u16, body: &[u8]) -> Vec<u8> {
    let mut u = Vec::new();
    for v in [sp, dp, 8 + body.len() as u16, 0] {
        u.extend(v.to_be_bytes());
    }
    u.extend_from_slice(body);
    u
}

fn tcp(sp: u16, dp: u16, body: &[u8]) -> Vec<u8> {
    let mut t = Vec::new();
    t.extend(sp.to_be_bytes());
    t.extend(dp.to_be_bytes());
    t.extend([0, 0, 0, 1, 0, 0, 0, 2, 0x50, 0x18, 1, 0, 0, 0, 0, 0]);
    t.extend_from_slice(body);
    t
}

fn name(n: &str) -> Vec<u8> {
    let mut v = Vec::new();
    for l in n.split('.') {
        v.push(l.len() as u8);
        v.extend(l.bytes());
    }
    v.push(0);
    v
}

/// shop.example.com, CNAME edge.example.net, A 192.0.2.9
fn dns_answer() -> Vec<u8> {
    let mut m = vec![0x12, 0x34, 0x81, 0x80, 0, 1, 0, 2, 0, 0, 0, 0];
    m.extend(name("Shop.example.com"));
    m.extend([0, 1, 0, 1]);
    let target = name("edge.example.net");
    m.extend([0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, target.len() as u8]);
    let at = m.len() as u8;
    m.extend(target);
    m.extend([0xc0, at, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, 9]);
    m
}

fn odd_frames() -> Vec<Vec<u8>> {
    let echo = [8u8, 0, 0, 0, 0, 1, 0, 2, 1, 2, 3, 4];
    let mut vlan = vec![0x00, 0x05, 0x08, 0x00];
    vlan.extend(ip4(1, 0, &echo));
    let mut hop = vec![58, 0, 1, 4, 0, 0, 0, 0];
    hop.extend([135, 0, 0, 0, 0, 0, 0, 0]);
    hop.extend([0xfd; 16]);
    let mut fragment = vec![17, 0, 0, 1, 0, 0, 0, 9];
    fragment.extend(udp(5000, 53, &dns_answer()));
    let mut route = vec![44, 0, 0, 0, 0, 0, 0, 0];
    route.extend([6, 0, 0x05, 0xa9, 0, 0, 0, 9, 1, 2, 3, 4]);
    vec![
        eth(0x8100, &vlan),
        eth(0x86dd, &ip6(0, &hop)),
        eth(0x86dd, &ip6(44, &fragment)),
        eth(0x86dd, &ip6(43, &route)),
        eth(0x0800, &ip4(17, 0x00b9, &[1; 32])),
        eth(0x0800, &ip4(17, 0, &udp(53, 40000, &dns_answer()))),
        eth(0x0800, &ip4(6, 0, &tcp(40000, 53, &[&[0, 60], dns_answer().as_slice()].concat()))),
        eth(0x0800, &ip4(6, 0, &tcp(40000, 8080, b"GET /a HTTP/1.1\r\nAccept: */*\r\nhOsT: Example.org:8080\r\n\r\n"))),
    ]
}

#[test]
fn dns_answers_map_to_the_asked_name() {
    let f = eth(0x0800, &ip4(17, 0, &udp(53, 40000, &dns_answer())));
    let d = check(&f);
    assert_eq!(d.proto, Proto::Dns);
    assert_eq!(d.server_name.as_deref(), Some("shop.example.com"));
    assert_eq!(d.names, vec![("192.0.2.9".parse().unwrap(), "shop.example.com".to_string())]);
    assert_eq!(d.info, "Response A shop.example.com: CNAME edge.example.net, 192.0.2.9");
}

#[test]
fn odd_frames_are_understood() {
    let d: Vec<Decoded> = odd_frames().iter().map(|f| check(f)).collect();
    assert_eq!(d[0].proto, Proto::Icmp);
    assert!(layers(&odd_frames()[0]).iter().any(|l| l.name == "802.1Q VLAN"));
    assert_eq!(d[1].proto, Proto::Icmpv6);
    assert!(d[1].info.starts_with("Neighbor solicitation for fd"));
    assert_eq!(d[2].proto, Proto::Dns);
    assert_eq!((d[3].transport, d[3].src_port), (Transport::Tcp, None));
    assert_eq!((d[4].proto, d[4].src_port), (Proto::Udp, None));
    assert_eq!(d[6].proto, Proto::Dns);
    assert_eq!(d[7].proto, Proto::Http);
    assert_eq!(d[7].info, "GET /a HTTP/1.1");
    assert_eq!(d[7].server_name.as_deref(), Some("example.org"));
    let tree = layers(&odd_frames()[7]);
    let host = tree.last().unwrap().fields.iter().find(|f| f.name == "Host").unwrap();
    assert_eq!(&odd_frames()[7][host.range.0..host.range.1], b"hOsT: Example.org:8080");
}

#[test]
fn short_captures_report_the_wire_length() {
    for f in [eth(0x0800, &ip4(6, 0, &tcp(1, 2, &[0; 1000]))), eth(0x86dd, &ip6(17, &udp(1, 2, &[0; 1000])))] {
        assert!(check(&f[..96]).info.ends_with("Len=1000"));
    }
}

#[test]
fn padding_is_not_payload() {
    let mut f = eth(0x0800, &ip4(6, 0, &tcp(1, 2, &[])));
    f.extend([0; 6]);
    assert!(check(&f).info.ends_with("Len=0"));
}


#[test]
fn odd_frames_survive_truncation() {
    for f in odd_frames() {
        truncate(&f);
    }
}

#[test]
fn random_input_never_panics() {
    let mut state = 1u64;
    let mut next = move || {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as usize
    };
    let mut seeds = odd_frames();
    // One sample frame of every kind that the generator makes.
    let mut kinds = std::collections::HashSet::new();
    for p in super::super::sample::packets(0, 60_000_000) {
        if kinds.insert(shape(&p.data)) {
            seeds.push(p.data);
        }
    }
    assert!(seeds.iter().any(|f| shape(f).1.contains(&"Server name (SNI)")));
    // Damaged copies of good frames reach much deeper than noise does.
    for round in 0..20_000 {
        let mut f = seeds[round % seeds.len()].clone();
        for _ in 0..1 + next() % 6 {
            let at = next() % f.len();
            f[at] = match next() % 4 { 0 => 0, 1 => 0xff, 2 => 0xc0, _ => next() as u8 };
        }
        if next() % 3 == 0 {
            f.truncate(next() % (f.len() + 1));
        }
        check(&f);
    }
    // Noise as is, and noise behind valid headers on the ports that are decoded.
    for round in 0..5000 {
        let noise: Vec<u8> = (0..next() % 400).map(|_| next() as u8).collect();
        check(&noise);
        let port = [53, 5353, 67, 123, 443, 80][round % 6];
        check(&eth(0x0800, &ip4(17, 0, &udp(40000, port, &noise))));
        let mut start = match round % 3 { 0 => vec![22, 3, 1, 1, 0, 1], 1 => b"GET / HTTP/1.1\r\n".to_vec(), _ => vec![0, 9] };
        start.extend(&noise);
        check(&eth(0x0800, &ip4(6, 0, &tcp(40000, port, &start))));
        check(&eth(0x86dd, &ip6((next() % 61) as u8, &noise)));
        check(&eth([0x0806, 0x8100, 0x0800, 0x86dd][round % 4], &noise));
    }
}
