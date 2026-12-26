//! The kernel's connection table (`/proc/net/nf_conntrack`): who talks to whom right now,
//! without capturing anything.
use super::{is_local, Flow, Proto, Transport};
use std::net::IpAddr;

/// Most flows returned; the biggest are kept.
const MAX_FLOWS: usize = 2000;

/// One direction of an entry. The original tuple comes first on a line, then the reply.
#[derive(Default)]
struct Tuple {
    src: Option<IpAddr>,
    dst: Option<IpAddr>,
    sport: Option<u16>,
    dport: Option<u16>,
    packets: Option<u64>,
    bytes: Option<u64>,
}

fn line(text: &str, at_home: &dyn Fn(IpAddr) -> bool) -> Option<Flow> {
    let mut words = text.split_whitespace();
    if !matches!(words.next()?, "ipv4" | "ipv6") {
        return None;
    }
    let _family = words.next()?;
    let (transport, plain) = match words.next()? {
        "tcp" => (Transport::Tcp, Proto::Tcp),
        "udp" => (Transport::Udp, Proto::Udp),
        "icmp" => (Transport::Icmp, Proto::Icmp),
        "icmpv6" => (Transport::Icmp, Proto::Icmpv6),
        _ => return None,
    };
    let _number = words.next()?;

    let mut tuples = [Tuple::default(), Tuple::default()];
    let mut count = 0usize;
    let mut state = "";
    let mut unreplied = false;
    for word in words {
        let Some((key, value)) = word.split_once('=') else {
            if word == "[UNREPLIED]" {
                unreplied = true;
            } else if count == 0 && word.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                && word.bytes().any(|b| b.is_ascii_uppercase())
            {
                state = word;
            }
            continue;
        };
        if key == "src" {
            count += 1;
        }
        // `None` before the first `src=`, and for a third tuple (two lines run together).
        let Some(t) = count.checked_sub(1).and_then(|i| tuples.get_mut(i)) else {
            if count > 2 {
                return None;
            }
            continue;
        };
        match key {
            "src" => t.src = Some(value.parse().ok()?),
            "dst" => t.dst = Some(value.parse().ok()?),
            "sport" => t.sport = Some(value.parse().ok()?),
            "dport" => t.dport = Some(value.parse().ok()?),
            "packets" => t.packets = Some(value.parse().ok()?),
            "bytes" => t.bytes = Some(value.parse().ok()?),
            _ => {}
        }
    }

    let [orig, reply] = tuples;
    let (orig_src, orig_dst, reply_src) = (orig.src?, orig.dst?, reply.src?);
    reply.dst?;
    if transport != Transport::Icmp && [orig.sport, orig.dport, reply.sport, reply.dport].contains(&None) {
        return None;
    }
    if orig_src.is_loopback() && orig_dst.is_loopback() {
        return None;
    }
    // A home sender is the device. Otherwise a home replier is a port forward into the
    // home network: the device is the replier, and the counters swap direction.
    let outbound = at_home(orig_src);
    let (local, local_port, remote, remote_port, up, down) = if outbound {
        (orig_src, orig.sport, orig_dst, orig.dport, orig.bytes, reply.bytes)
    } else if at_home(reply_src) {
        (reply_src, reply.sport, orig_src, orig.sport, reply.bytes, orig.bytes)
    } else {
        return None;
    };
    let (local_port, remote_port) = (local_port.unwrap_or(0), remote_port.unwrap_or(0));
    let service = if outbound { remote_port } else { local_port };
    let proto = match (transport, service) {
        (Transport::Tcp, 443) => Proto::Tls,
        (Transport::Udp, 443) => Proto::Quic,
        (Transport::Tcp | Transport::Udp, 53) => Proto::Dns,
        (Transport::Tcp, 80) => Proto::Http,
        (Transport::Udp, 123) => Proto::Ntp,
        _ => plain,
    };
    if state.is_empty() && unreplied {
        state = "UNREPLIED";
    }
    Some(Flow {
        local,
        local_port,
        remote,
        remote_port,
        transport,
        proto,
        name: None,
        up,
        down,
        packets: orig.packets.zip(reply.packets).map(|(a, b)| a.saturating_add(b)),
        state: state.to_string(),
    })
}

fn biggest(flows: &mut Vec<Flow>) {
    // Stable: without byte counts the table's own order stays.
    flows.sort_by_key(|f| std::cmp::Reverse(f.up.unwrap_or(0).saturating_add(f.down.unwrap_or(0))));
    flows.truncate(MAX_FLOWS);
}

/// Flows that have one end at home, at most 2000, biggest first. A half-written last
/// line is ignored.
pub fn parse(text: &str) -> Vec<Flow> {
    parse_with(text, &is_local)
}

/// Like [`parse`], with the caller saying which addresses are at home.
pub fn parse_with(text: &str, at_home: &dyn Fn(IpAddr) -> bool) -> Vec<Flow> {
    let mut flows = Vec::new();
    for l in text.split_inclusive('\n') {
        // A cut line can still look right (port 44 for 443). The kernel ends each with `use=`.
        if !l.ends_with('\n') && !l.split_whitespace().any(|w| w.starts_with("use=")) {
            continue;
        }
        if let Some(f) = line(l, at_home) {
            flows.push(f);
            if flows.len() >= 2 * MAX_FLOWS {
                biggest(&mut flows);
            }
        }
    }
    biggest(&mut flows);
    flows
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "\
ipv4     2 tcp      6 431999 ESTABLISHED src=192.168.1.20 dst=203.0.113.7 sport=51000 dport=443 packets=10 bytes=1200 src=203.0.113.7 dst=198.51.100.2 sport=443 dport=51000 packets=8 bytes=9000 [ASSURED] mark=0 zone=0 use=2
ipv4     2 udp      17 25 src=192.168.1.21 dst=198.51.100.53 sport=40000 dport=53 [UNREPLIED] src=198.51.100.53 dst=198.51.100.2 sport=53 dport=40000 mark=0 use=1
ipv4     2 tcp      6 100 SYN_SENT src=203.0.113.50 dst=198.51.100.2 sport=55555 dport=8443 packets=3 bytes=300 [UNREPLIED] src=192.168.1.10 dst=203.0.113.50 sport=443 dport=55555 packets=2 bytes=700 mark=0 use=1
ipv6     10 udp      17 100 src=fd00:0000:0000:0000:0000:0000:0000:0020 dst=2001:0db8:0000:0000:0000:0000:0000:0001 sport=50123 dport=443 packets=1 bytes=1350 src=2001:0db8:0000:0000:0000:0000:0000:0001 dst=fd00:0000:0000:0000:0000:0000:0000:0020 sport=443 dport=50123 packets=1 bytes=1200 [ASSURED] use=1
ipv4     2 icmp     1 29 src=192.168.1.20 dst=203.0.113.9 type=8 code=0 id=7 packets=1 bytes=84 src=203.0.113.9 dst=198.51.100.2 type=0 code=0 id=7 packets=1 bytes=84 mark=0 use=1
ipv4     2 tcp      6 10 TIME_WAIT src=203.0.113.60 dst=198.51.100.2 sport=40001 dport=22 src=198.51.100.2 dst=203.0.113.60 sport=22 dport=40001 use=1
ipv4     2 tcp      6 10 ESTABLISHED src=127.0.0.1 dst=127.0.0.1 sport=1 dport=2 src=127.0.0.1 dst=127.0.0.1 sport=2 dport=1 use=1
ipv4     2 gre      47 10 src=192.168.1.20 dst=203.0.113.9 src=203.0.113.9 dst=198.51.100.2 use=1
ipv4     2 tcp      6 10 ESTABLISHED src=192.168.1.20 dst=nonsense sport=1 dport=2 src=203.0.113.9 dst=198.51.100.2 sport=2 dport=1 use=1
garbage

ipv4     2 tcp      6 10 ESTABLISHED src=192.168.1.20 dst=203.0.113.9 sport=1 dport=2
";

    fn find(flows: &[Flow], local: &str, remote_port: u16) -> Flow {
        let local: IpAddr = local.parse().unwrap();
        flows.iter().find(|f| f.local == local && f.remote_port == remote_port).cloned().expect("flow")
    }

    #[test]
    fn reads_the_table() {
        let flows = parse(TABLE);
        assert_eq!(flows.len(), 5);
        let web = find(&flows, "192.168.1.20", 443);
        assert_eq!((web.up, web.down, web.packets, web.proto, web.state.as_str()), (Some(1200), Some(9000), Some(18), Proto::Tls, "ESTABLISHED"));
        assert_eq!(flows[0], web);
        let dns = find(&flows, "192.168.1.21", 53);
        assert_eq!((dns.up, dns.down, dns.packets, dns.proto, dns.state.as_str()), (None, None, None, Proto::Dns, "UNREPLIED"));
        let v6 = find(&flows, "fd00::20", 443);
        assert_eq!((v6.proto, v6.up, v6.state.as_str()), (Proto::Quic, Some(1350), ""));
        let ping = find(&flows, "192.168.1.20", 0);
        assert_eq!((ping.proto, ping.transport, ping.local_port), (Proto::Icmp, Transport::Icmp, 0));
    }

    #[test]
    fn port_forward_is_seen_from_the_home_host() {
        let f = find(&parse(TABLE), "192.168.1.10", 55555);
        assert_eq!((f.local_port, f.remote.to_string().as_str()), (443, "203.0.113.50"));
        assert_eq!((f.up, f.down), (Some(700), Some(300)));
        assert_eq!((f.proto, f.state.as_str()), (Proto::Tls, "SYN_SENT"));
    }

    #[test]
    fn the_caller_can_count_public_addresses_as_home() {
        let line = "ipv6 10 tcp 6 10 ESTABLISHED src=2001:db8:1:2::10 dst=2001:db8:ffff::1 sport=5000 dport=443 src=2001:db8:ffff::1 dst=2001:db8:1:2::10 sport=443 dport=5000 use=1\n";
        assert!(parse(line).is_empty());
        let lan = ["2001:db8:1:2::".parse().unwrap()];
        let f = parse_with(line, &|ip| crate::traffic::flows::is_home(ip, &lan));
        assert_eq!(f[0].local.to_string(), "2001:db8:1:2::10");
    }

    #[test]
    fn half_written_last_line() {
        let full = "ipv4 2 tcp 6 10 ESTABLISHED src=192.168.1.20 dst=203.0.113.9 sport=1 dport=443 src=203.0.113.9 dst=198.51.100.2 sport=443 dport=1 mark=0 use=1";
        assert_eq!(parse(full).len(), 1);
        for end in 0..full.len() - "1".len() {
            if let Some(cut) = full.get(..end) {
                assert!(parse(cut).is_empty(), "{cut}");
            }
        }
    }

    #[test]
    fn keeps_the_biggest_when_there_are_too_many() {
        let mut text = String::new();
        for i in 0..5000u32 {
            text.push_str(&format!(
                "ipv4 2 udp 17 10 src=192.168.1.20 dst=203.0.113.9 sport={} dport=9999 packets=1 bytes={i} src=203.0.113.9 dst=198.51.100.2 sport=9999 dport=1 packets=0 bytes=0 use=1\n",
                1000 + i
            ));
        }
        let flows = parse(&text);
        assert_eq!(flows.len(), MAX_FLOWS);
        assert_eq!((flows[0].up, flows[MAX_FLOWS - 1].up), (Some(4999), Some(3000)));
    }
}
