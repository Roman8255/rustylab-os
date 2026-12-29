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
        let port = [53, 5353, 67, 123, 443, 80, 1900, 5355, 137, 1883, 3478][round % 11];
        check(&eth(0x0800, &ip4(17, 0, &udp(40000, port, &noise))));
        check(&eth(0x0800, &ip4(2, 0, &noise)));
        let stun = [&[0, 1, 0, 40, 0x21, 0x12, 0xa4, 0x42][..], &noise].concat();
        check(&eth(0x0800, &ip4(17, 0, &udp(40000, 3478, &stun))));
        let ssdp = [&b"NOTIFY * HTTP/1.1\r\nNT: "[..], &noise].concat();
        check(&eth(0x0800, &ip4(17, 0, &udp(1900, 1900, &ssdp))));
        check(&eth(0x86dd, &ip6(58, &[&[134, 0][..], &noise].concat())));
        let mut start = match round % 6 {
            0 => vec![22, 3, 1, 1, 0, 1],
            1 => b"GET / HTTP/1.1\r\n".to_vec(),
            2 => vec![22, 3, 3, 1, 0, 11, 0, 0, 200, 0, 0, 190, 0, 0, 180, 0x30, 0x81],
            3 => b"SSH-".to_vec(),
            4 => vec![0x10, 40, 0, 4, b'M', b'Q', b'T', b'T', 5],
            _ => vec![0, 9],
        };
        start.extend(&noise);
        check(&eth(0x0800, &ip4(6, 0, &tcp(40000, port, &start))));
        check(&eth(0x86dd, &ip6((next() % 61) as u8, &noise)));
        check(&eth([0x0806, 0x8100, 0x0800, 0x86dd][round % 4], &noise));
    }
}

/// Sample frames of a protocol whose info line contains `part`.
fn sample(proto: Proto, part: &str) -> (Vec<u8>, Decoded) {
    super::super::sample::packets(1_000_000_000, 1_120_000_000)
        .into_iter()
        .map(|p| (dissect(&p.data), p.data))
        .find(|(d, _)| d.proto == proto && d.info.contains(part))
        .map(|(d, f)| (f, d))
        .unwrap_or_else(|| panic!("no {} packet with {part:?}", proto.label()))
}

/// Value of the first field of that name.
fn value(frame: &[u8], name: &str) -> String {
    let tree = layers(frame);
    let found = tree.iter().flat_map(|l| &l.fields).find(|f| f.name == name);
    found.unwrap_or_else(|| panic!("no field {name}: {tree:?}")).value.clone()
}

#[test]
fn client_hello_details_and_fingerprint() {
    let (f, _) = sample(Proto::Tls, "SNI=video.example.net");
    assert_eq!(value(&f, "Handshake version"), "TLS 1.2 (0x0303)");
    assert_eq!(value(&f, "Supported versions"), "TLS 1.3 (0x0304), TLS 1.2 (0x0303)");
    assert!(value(&f, "Cipher suites").starts_with("TLS_AES_128_GCM_SHA256 (0x1301), "));
    assert_eq!(value(&f, "Supported groups"), "x25519, secp256r1");
    assert_eq!(value(&f, "ALPN"), "h2, http/1.1");
    assert_eq!(value(&f, "Extensions"), "server_name, supported_groups, signature_algorithms, alpn, supported_versions");
    let ja4 = value(&f, "JA4");
    assert!(ja4.starts_with("t13d0505h2_") && ja4.len() == 36, "{ja4}");
    // half a hello has no fingerprint
    assert!(!layers(&f[..f.len() - 4]).iter().flat_map(|l| &l.fields).any(|x| x.name == "JA4"));
}

#[test]
fn server_hello_choice_and_certificate() {
    let (f, d) = sample(Proto::Tls, "Server Hello (TLS 1.3");
    assert_eq!(value(&f, "Negotiated version"), "TLS 1.3 (0x0304)");
    assert_eq!(value(&f, "Cipher suite"), "TLS_AES_128_GCM_SHA256 (0x1301)");
    assert!(!d.problem);
    let (f, d) = sample(Proto::Tls, "Certificate (updates.example.net)");
    assert_eq!(value(&f, "Certificate subject"), "updates.example.net");
    assert_eq!(value(&f, "Certificate issuer"), "Example Test CA");
    assert_eq!(value(&f, "Certificate names"), "updates.example.net, www.updates.example.net");
    assert_eq!(value(&f, "ALPN"), "http/1.1");
    assert!(d.info.starts_with("Server Hello (TLS 1.2, ") && d.info.ends_with("Server Hello Done"), "{}", d.info);
    assert_eq!(d.server_name, None, "a certificate is not what was asked for");
}

#[test]
fn problems_are_marked() {
    for (proto, part) in [
        (Proto::Tls, "Alert (handshake_failure)"),
        (Proto::Dns, "no such name"),
        (Proto::Tcp, "RST"),
        (Proto::Http, "404 Not Found"),
    ] {
        assert!(sample(proto, part).1.problem, "{part}");
    }
    assert!(!sample(Proto::Http, "200 OK").1.problem);
    assert!(!sample(Proto::Tcp, "[SYN]").1.problem);
}

#[test]
fn dns_record_types_and_sections() {
    for (part, want) in [
        ("HTTPS example.com", "example.com: HTTPS 1 . alpn=h2|h3 ipv4hint=192.0.2.33"),
        ("TXT example.com", "example.com: TXT v=spf1 mx -all"),
        ("MX example.com", "example.com: MX 10 mail.example.com"),
        ("NS example.com", "example.com: NS ns.example.com"),
        ("SRV _sip", "_sip._udp.example.com: SRV 10 5 5060 sip.example.com"),
        ("PTR 10.2.0.192", "10.2.0.192.in-addr.arpa: PTR host.example.com"),
    ] {
        let (f, d) = sample(Proto::Dns, &format!("Response {part}"));
        assert_eq!(value(&f, "Answer"), want);
        assert_eq!(value(&f, "Reply code"), "No error (0)");
        assert!(d.names.is_empty(), "{part}");
    }
    let (f, d) = sample(Proto::Dns, "no such name");
    assert_eq!(value(&f, "Authority"), "example.com: SOA ns.example.com admin.example.com serial 7");
    assert_eq!(value(&f, "Reply code"), "NXDOMAIN (3)");
    assert_eq!(value(&f, "Flag bits"), "QR, RD, RA");
    assert!(d.names.is_empty());
}

#[test]
fn discovery_and_small_protocols() {
    let (f, d) = sample(Proto::Igmp, "report");
    assert_eq!(value(&f, "Group address"), "239.255.255.250");
    assert_eq!(d.info, "Membership report (version 2) 239.255.255.250");
    let (f, _) = sample(Proto::Ssdp, "M-SEARCH");
    assert_eq!(value(&f, "Search target"), "urn:schemas-upnp-org:device:MediaRenderer:1");
    let (f, _) = sample(Proto::Ssdp, "NOTIFY");
    assert_eq!(value(&f, "Location"), "http://10.0.0.11:8008/description.xml");
    let (_, d) = sample(Proto::Llmnr, "wpad");
    assert_eq!((d.info.as_str(), d.server_name, d.names.len()), ("Query A wpad", None, 0));
    assert_eq!(sample(Proto::Nbns, "Query").1.info, "Query NB STORAGE<20>");
    let (f, d) = sample(Proto::Icmpv6, "Router advertisement");
    assert_eq!(value(&f, "Prefix"), "2001:db8:1::/64");
    assert_eq!(value(&f, "MTU"), "1500");
    assert_eq!(value(&f, "Router lifetime"), "1800 s");
    assert!(d.info.ends_with("prefix 2001:db8:1::/64"));
    assert_eq!(sample(Proto::Ssh, "9.6").1.info, "SSH-2.0-OpenSSH_9.6");
    let (f, d) = sample(Proto::Mqtt, "Connect, client");
    assert_eq!(value(&f, "Client ID"), "fridge");
    assert_eq!(value(&f, "Credentials"), "user name and password");
    assert!(!format!("{d:?}{:?}", layers(&f)).contains("sample-secret"));
    assert_eq!(value(&sample(Proto::Mqtt, "Publish").0, "Topic"), "home/kitchen/temperature");
    let (f, _) = sample(Proto::Stun, "Success");
    assert_eq!(value(&f, "Mapped address"), "203.0.113.77");
}

#[test]
fn dhcp_options() {
    let (f, _) = sample(Proto::Dhcp, "ACK");
    assert_eq!(value(&f, "Lease time"), "43200 s");
    assert_eq!(value(&f, "Server"), "10.0.0.1");
    let mut m = vec![0u8; 236];
    m[0] = 2;
    m.extend([0x63, 0x82, 0x53, 0x63, 53, 1, 6, 1, 4, 255, 255, 255, 0, 3, 4, 10, 0, 0, 1, 6, 8, 10, 0, 0, 1, 192, 0, 2, 53]);
    m.extend([15, 4, b'h', b'o', b'm', b'e', 55, 3, 1, 3, 6, 60, 3, b'd', b'e', b'v', 255]);
    let f = eth(0x0800, &ip4(17, 0, &udp(67, 68, &m)));
    assert!(check(&f).problem, "a refused lease");
    assert_eq!(value(&f, "Subnet mask"), "255.255.255.0");
    assert_eq!(value(&f, "DNS servers"), "10.0.0.1, 192.0.2.53");
    assert_eq!(value(&f, "Domain name"), "home");
    assert_eq!(value(&f, "Parameter request list"), "1, 3, 6");
    assert_eq!(value(&f, "Vendor class"), "dev");
    truncate(&f);
}

#[test]
fn http_fields_without_secrets() {
    let f = eth(0x0800, &ip4(6, 0, &tcp(40000, 80, b"POST /in HTTP/1.1\r\nUser-Agent: home-device/1.0\r\nCookie: id=sample-secret\r\nContent-Type: text/plain\r\n\r\n")));
    check(&f);
    assert_eq!((value(&f, "Method"), value(&f, "URI")), ("POST".into(), "/in".into()));
    assert_eq!(value(&f, "User-Agent"), "home-device/1.0");
    assert_eq!(value(&f, "Content-Type"), "text/plain");
    assert_eq!(value(&f, "Cookie"), "present (not shown)");
}

#[test]
fn tcp_options_are_read_and_bad_lengths_end_them() {
    let frame = |options: &[u8]| {
        let mut f = crate::traffic::streams::tests::frame(true, (50000, 80), 1, 0, 2, 1000, &[]);
        f[17] += options.len() as u8;
        f[46] = (((20 + options.len()) / 4) as u8) << 4;
        f.extend_from_slice(options);
        f
    };
    let fields = |f: &[u8]| {
        let tcp = layers(f).into_iter().find(|l| l.name == "TCP").expect("TCP");
        tcp.fields.into_iter().map(|f| (f.name, f.value)).collect::<Vec<_>>()
    };
    let has = |f: &[u8], name: &str, value: &str| fields(f).iter().any(|(n, v)| *n == name && v == value);
    let all = frame(&[2, 4, 5, 0xb4, 4, 2, 8, 10, 0, 0, 0, 7, 0, 0, 0, 9, 1, 3, 3, 8]);
    for (name, value) in [("Maximum segment size", "1460"), ("SACK permitted", "yes"), ("Timestamp value", "7"), ("Timestamp echo reply", "9"), ("Window scale", "8")] {
        assert!(has(&all, name, value), "{name}: {:?}", fields(&all));
    }
    let sack = frame(&[1, 1, 5, 10, 0, 0, 0, 100, 0, 0, 0, 200]);
    assert!(has(&sack, "SACK blocks", "100-200"));
    for bad in [[2u8, 0, 5, 0], [2, 1, 5, 0], [3, 40, 1, 1], [1, 1, 1, 8], [0, 3, 3, 8]] {
        let f = frame(&bad);
        assert!(!fields(&f).iter().any(|(n, _)| matches!(*n, "Maximum segment size" | "Window scale" | "Timestamp value")), "{bad:?}");
    }
    for n in 0..all.len() {
        layers(&all[..n]);
    }
}
