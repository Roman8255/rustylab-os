use super::*;
use crate::traffic::flows::Store;
use crate::traffic::{sample, RawPacket};

const T: u64 = 1_700_000_000_000_000;
const SEC: u64 = 1_000_000;

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

fn mac(n: u8) -> [u8; 6] {
    [2, 0, 0, 0, 0, n]
}

/// A real Ethernet + IPv4 frame, so that the findings are tested with what the
/// dissector really says.
fn frame(src: [u8; 4], dst: [u8; 4], proto: u8, body: &[u8]) -> Vec<u8> {
    let mut f = [mac(dst[3]), mac(src[3])].concat();
    f.extend([8, 0, 0x45, 0]);
    f.extend((20 + body.len() as u16).to_be_bytes());
    f.extend([0, 1, 0, 0, 64, proto, 0, 0]);
    f.extend(src);
    f.extend(dst);
    f.extend(body);
    f
}

fn tcp(src: [u8; 4], sport: u16, dst: [u8; 4], dport: u16, flags: u8, data: &[u8]) -> Vec<u8> {
    let mut t = [sport.to_be_bytes(), dport.to_be_bytes()].concat();
    t.extend([0, 0, 0, 1, 0, 0, 0, 1, 0x50, flags, 1, 0, 0, 0, 0, 0]);
    t.extend(data);
    frame(src, dst, 6, &t)
}

fn udp(src: [u8; 4], sport: u16, dst: [u8; 4], dport: u16, data: &[u8]) -> Vec<u8> {
    let mut u = [sport.to_be_bytes(), dport.to_be_bytes(), (8 + data.len() as u16).to_be_bytes(), [0, 0]].concat();
    u.extend(data);
    frame(src, dst, 17, &u)
}

fn dns(name: &str, flags: u16) -> Vec<u8> {
    let mut m = vec![0, 1];
    m.extend(flags.to_be_bytes());
    m.extend([0, 1, 0, 0, 0, 0, 0, 0]);
    for l in name.split('.') {
        m.push(l.len() as u8);
        m.extend(l.bytes());
    }
    m.extend([0, 0, 1, 0, 1]);
    m
}

fn arp(ip: [u8; 4], card: u8) -> Vec<u8> {
    let mut f = [[0xff; 6], mac(card)].concat();
    f.extend([8, 6, 0, 1, 8, 0, 6, 4, 0, 2]);
    f.extend(mac(card));
    f.extend(ip);
    f.extend([0; 6]);
    f.extend([192, 168, 1, 1]);
    f
}

const HOME: [u8; 4] = [192, 168, 1, 20];
const ROUTER: [u8; 4] = [192, 168, 1, 1];
const AWAY: [u8; 4] = [203, 0, 113, 7];

fn put(s: &mut Store, at_us: u64, data: Vec<u8>, len: u32) {
    s.push(RawPacket { ts_us: T + at_us, orig_len: len.max(data.len() as u32), data });
}

fn kinds(s: &Store) -> Vec<(Kind, String)> {
    s.insight().findings().iter().map(|f| (f.kind, f.subject.clone())).collect()
}

#[test]
fn aggregates_survive_the_ring_dropping_packets() {
    let mut s = Store::new(1, 10_000);
    for i in 0..10 {
        put(&mut s, i * SEC, tcp(HOME, 50_000, AWAY, 443, 0x18, b"x"), 1000);
    }
    assert_eq!(s.packets().len(), 1);
    let d = s.insight().device(ip("192.168.1.20")).unwrap();
    assert_eq!((d.up, d.down, d.peers.len()), (10_000, 0, 1));
    assert_eq!((d.first_us, d.last_us), (T, T + 9 * SEC));
    assert_eq!(d.categories(), vec![("Encrypted web", 10_000)]);
    s.clear();
    assert!(s.insight().is_empty() && s.insight().findings().is_empty());
}

#[test]
fn series_tells_a_missing_second_from_a_quiet_one() {
    let mut s = Store::default();
    put(&mut s, 0, tcp(HOME, 50_000, AWAY, 443, 0x18, b"x"), 500);
    // second 1: nothing captured; second 2: only the router's traffic
    put(&mut s, 2 * SEC, tcp(AWAY, 443, ROUTER, 50_000, 0x18, b"x"), 800);
    let i = s.insight();
    assert_eq!(i.series(None, 4), vec![None, Some((500, 0)), None, Some((0, 800))]);
    assert_eq!(i.series(Some(ip("192.168.1.20")), 3), vec![Some((500, 0)), None, Some((0, 0))]);
    assert_eq!(Insight::default().series(None, 2), vec![None, None]);
    // old seconds leave the history
    put(&mut s, (SERIES_SECS + 2) * SEC, tcp(HOME, 50_000, AWAY, 443, 0x18, b"x"), 100);
    let all = s.insight().series(None, SERIES_SECS as usize);
    assert_eq!(all.iter().filter(|x| x.is_some()).count(), 1);
}

#[test]
fn new_device_and_destination_only_after_the_first_minute() {
    let mut s = Store::default();
    put(&mut s, 0, tcp(HOME, 50_000, AWAY, 443, 0x18, b"x"), 100);
    put(&mut s, 59 * SEC, tcp(HOME, 50_001, [198, 51, 100, 1], 443, 0x18, b"x"), 100);
    assert!(kinds(&s).is_empty());
    put(&mut s, 61 * SEC, tcp(HOME, 50_002, [198, 51, 100, 2], 443, 0x18, b"x"), 100);
    put(&mut s, 62 * SEC, tcp(HOME, 50_003, [198, 51, 100, 3], 443, 0x18, b"x"), 100);
    put(&mut s, 63 * SEC, tcp([192, 168, 1, 30], 50_000, AWAY, 443, 0x18, b"x"), 100);
    let f = s.insight().findings();
    assert_eq!(f.len(), 2, "{f:?}");
    assert_eq!((f[0].kind, f[0].device, f[0].severity()), (Kind::NewDevice, ip("192.168.1.30"), Severity::Info));
    assert_eq!((f[1].kind, f[1].count, f[1].subject.as_str()), (Kind::NewDestinations, 2, "198.51.100.3"));
}

#[test]
fn cleartext_needs_data_and_grades_password_protocols_higher() {
    let mut s = Store::default();
    put(&mut s, 0, tcp(HOME, 50_000, AWAY, 23, 0x02, b""), 0);
    assert!(kinds(&s).is_empty(), "an attempt is not use");
    put(&mut s, 1, tcp(HOME, 50_000, AWAY, 23, 0x18, b"login"), 0);
    put(&mut s, 2, tcp(HOME, 50_001, AWAY, 80, 0x18, b"GET / HTTP/1.1\r\nHost: a.example\r\n\r\n"), 0);
    put(&mut s, 3, tcp(HOME, 50_002, AWAY, 443, 0x18, &[22, 3, 1, 0, 0]), 0);
    let f = s.insight().findings();
    let got: Vec<_> = f.iter().map(|f| (f.subject.as_str(), f.severity())).collect();
    assert_eq!(got, vec![("Telnet", Severity::Warning), ("HTTP", Severity::Notice)]);
}

#[test]
fn many_failed_lookups() {
    let mut s = Store::default();
    let answer = |s: &mut Store, i: u64, flags| {
        put(s, i * 1000, udp(HOME, 40_000, ROUTER, 53, &dns("gone.example", 0x0100)), 0);
        put(s, i * 1000 + 1, udp(ROUTER, 53, HOME, 40_000, &dns("gone.example", flags)), 0);
    };
    for i in 0..DNS_FAILS as u64 - 1 {
        answer(&mut s, i, 0x8183);
    }
    assert!(kinds(&s).is_empty());
    answer(&mut s, 20, 0x8183);
    assert_eq!(kinds(&s), vec![(Kind::DnsFailures, String::new())]);
    let d = s.insight().device(ip("192.168.1.20")).unwrap();
    assert_eq!(d.top_lookups(5), vec![("gone.example", DNS_FAILS as u64)]);

    // as many good answers as that keep it quiet
    let mut ok = Store::default();
    for i in 0..30 {
        answer(&mut ok, i, 0x8180);
    }
    for i in 30..30 + DNS_FAILS as u64 {
        answer(&mut ok, i, 0x8183);
    }
    assert!(kinds(&ok).is_empty());
}

#[test]
fn a_dns_server_outside_home_is_mentioned() {
    let mut s = Store::default();
    put(&mut s, 0, udp(HOME, 40_000, ROUTER, 53, &dns("a.example", 0x0100)), 0);
    assert!(kinds(&s).is_empty());
    put(&mut s, 1, udp(HOME, 40_000, [198, 51, 100, 53], 53, &dns("a.example", 0x0100)), 0);
    assert_eq!(kinds(&s), vec![(Kind::OutsideDns, "198.51.100.53".to_string())]);
}

#[test]
fn port_scan_like_fan_out() {
    let mut s = Store::default();
    let target = [192, 168, 1, 40];
    for p in 0..SCAN_PORTS as u16 - 1 {
        put(&mut s, u64::from(p), tcp(HOME, 50_000, target, 1000 + p, 0x02, b""), 0);
    }
    assert!(kinds(&s).is_empty());
    put(&mut s, 100, tcp(HOME, 50_000, target, 60_000, 0x02, b""), 0);
    assert_eq!(kinds(&s), vec![(Kind::PortScan, "192.168.1.40".to_string())]);

    let mut hosts = Store::default();
    for h in 0..SCAN_HOSTS as u8 {
        put(&mut hosts, u64::from(h), tcp(HOME, 50_000, [198, 51, 100, h], 443, 0x02, b""), 0);
        put(&mut hosts, u64::from(h), tcp(HOME, 50_000, [203, 0, 113, h], 22, 0x02, b""), 0);
    }
    assert_eq!(kinds(&hosts), vec![(Kind::PortScan, "22".to_string())], "web ports are not counted");

    // the same spread over a long time is ordinary
    let mut slow = Store::default();
    for p in 0..100u16 {
        put(&mut slow, u64::from(p) * 10 * SEC, tcp(HOME, 50_000, target, 1000 + p, 0x02, b""), 0);
    }
    assert!(!kinds(&slow).iter().any(|k| k.0 == Kind::PortScan));
}

#[test]
fn large_upload_but_not_a_large_exchange_or_a_local_copy() {
    let send = |s: &mut Store, to: [u8; 4], n: u64| {
        for i in 0..n {
            put(s, i * 1000, tcp(HOME, 50_000, to, 443, 0x18, b"x"), 1_000_000);
        }
    };
    let mut s = Store::default();
    send(&mut s, AWAY, UPLOAD_BYTES / 1_000_000 - 1);
    assert!(kinds(&s).is_empty());
    send(&mut s, AWAY, 1);
    assert_eq!(kinds(&s), vec![(Kind::LargeUpload, String::new())]);

    let mut local = Store::default();
    send(&mut local, ROUTER, 100);
    assert!(kinds(&local).is_empty());

    let mut both = Store::default();
    for i in 0..30 {
        put(&mut both, i, tcp(AWAY, 443, HOME, 50_000, 0x18, b"x"), 1_000_000);
    }
    send(&mut both, AWAY, 60);
    assert!(kinds(&both).is_empty());
}

#[test]
fn two_cards_for_one_address() {
    let mut s = Store::default();
    put(&mut s, 0, arp(HOME, 5), 0);
    put(&mut s, SEC, arp(HOME, 5), 0);
    // another card much later took the address over: ordinary
    put(&mut s, (ARP_WINDOW_SECS + 5) * SEC, arp(HOME, 6), 0);
    assert!(!kinds(&s).iter().any(|k| k.0 == Kind::ArpConflict));
    put(&mut s, (ARP_WINDOW_SECS + 6) * SEC, arp(HOME, 5), 0);
    assert!(kinds(&s).contains(&(Kind::ArpConflict, "02:00:00:00:00:05 / 02:00:00:00:00:06".to_string())));
}

#[test]
fn sample_traffic_raises_only_the_deliberate_findings() {
    for start in [T, T + 3_600 * SEC, T + 12_345 * SEC] {
        let mut s = Store::default();
        for raw in sample::packets(start, start + 120 * SEC) {
            s.push(raw);
        }
        // four of the invented devices use plain HTTP
        // and the one with troubles reaches some of its addresses only after the first minute
        let troubled: IpAddr = "10.0.0.21".parse().unwrap();
        let got: Vec<_> = s.insight().findings().iter().filter(|f| !(f.kind == Kind::NewDestinations && f.device == troubled)).map(|f| (f.kind, f.device, f.subject.clone())).collect();
        assert!(got.iter().all(|f| f.0 == Kind::Cleartext && f.2 == "HTTP"), "{got:?}");
        assert_eq!(got.len(), 4, "{got:?}");
    }
}

#[test]
fn memory_stays_bounded() {
    let mut s = Store::new(1, 1000);
    for n in 0..2000u32 {
        let [_, _, a, b] = n.to_be_bytes();
        put(&mut s, u64::from(n), tcp([10, 0, a, b], 50_000, AWAY, 23, 0x18, b"x"), 0);
        put(&mut s, u64::from(n), tcp(HOME, 50_000, [198, 51, a, b], 443, 0x18, b"x"), 0);
    }
    let i = s.insight();
    assert_eq!(i.devices().len(), MAX_DEVICES);
    assert!(i.skipped > 0);
    assert!(i.findings().len() <= MAX_FINDINGS);
    assert!(i.devices().iter().all(|(_, d)| d.peers.len() <= MAX_PEERS));

    let mut f = BTreeMap::new();
    let one = |kind, n: u32| Finding { kind, device: IpAddr::from(n.to_be_bytes()), subject: String::new(), count: 1, first_us: 0, last_us: 0 };
    for n in 0..300 {
        report(&mut f, one(Kind::NewDevice, n));
    }
    report(&mut f, one(Kind::ArpConflict, 999));
    assert_eq!(f.len(), MAX_FINDINGS);
    assert!(f.values().any(|x| x.kind == Kind::ArpConflict), "the important one gets in");
}

#[test]
fn csv_escapes_formulas_and_keeps_unknown_empty() {
    assert_eq!(csv_cell("=1+1"), "'=1+1");
    assert_eq!(csv_cell("@x"), "'@x");
    assert_eq!(csv_cell("-2,5"), "\"'-2,5\"");
    assert_eq!(csv_cell("a \"b\""), "\"a \"\"b\"\"\"");
    let flow = Flow {
        local: ip("192.168.1.2"), local_port: 1, remote: ip("203.0.113.7"), remote_port: 443, transport: Transport::Tcp, proto: Proto::Tls,
        name: Some("=cmd.example".into()), up: None, down: Some(0), packets: None, state: String::new(),
    };
    let text = connections_csv(&[flow]);
    assert!(text.ends_with("192.168.1.2,1,203.0.113.7,443,'=cmd.example,TCP,TLS,,0,,\r\n"), "{text}");
    assert_eq!(utc(0), "1970-01-01T00:00:00Z");
    assert_eq!(utc(1_709_210_096_000_000), "2024-02-29T12:34:56Z");

    let mut s = Store::default();
    put(&mut s, 0, tcp(HOME, 50_000, AWAY, 23, 0x18, b"x"), 0);
    let devices = s.insight().devices_csv(|_| Some("+evil".into()));
    assert!(devices.contains("192.168.1.20,'+evil,02:00:00:00:00:14,"), "{devices}");
    assert!(s.insight().findings_csv().contains("Used Telnet, which"));
}

#[test]
fn export_never_overwrites() {
    let dir = std::env::temp_dir().join(format!("rustylab-insight-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.csv");
    write_new(&file, "first").unwrap();
    assert_eq!(write_new(&file, "second").unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "first");
    std::fs::remove_dir_all(&dir).unwrap();
}
