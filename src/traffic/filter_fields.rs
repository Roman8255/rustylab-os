//! The fields a display filter can ask about, and the filter term for a field of the
//! detail tree ("filter by this").
use super::{Layer, Proto};

/// `key` reads the field `field` of the layer `layer`. A key with several rows means
/// any of them (`tcp.port` is either port).
struct Row {
    key: &'static str,
    layer: &'static str,
    field: &'static str,
    /// For `...flags.x` keys: true when the flag list of the field holds this word.
    flag: Option<&'static str>,
}

macro_rules! rows {
    ($($key:literal => $layer:literal . $field:literal $(has $flag:literal)?;)*) => {
        &[$(Row { key: $key, layer: $layer, field: $field, flag: rows!(@flag $($flag)?) }),*]
    };
    (@flag) => { None };
    (@flag $flag:literal) => { Some($flag) };
}

/// The first row of a layer and field names the key used by "filter by this".
#[rustfmt::skip]
const ROWS: &[Row] = rows![
    "eth.src" => "Ethernet"."Source"; "eth.dst" => "Ethernet"."Destination";
    "eth.addr" => "Ethernet"."Source"; "eth.addr" => "Ethernet"."Destination";
    "eth.type" => "Ethernet"."Type";
    "vlan.id" => "802.1Q VLAN"."VLAN ID";
    "arp.op" => "ARP"."Operation";
    "arp.sender.mac" => "ARP"."Sender MAC"; "arp.sender.ip" => "ARP"."Sender IP";
    "arp.target.mac" => "ARP"."Target MAC"; "arp.target.ip" => "ARP"."Target IP";

    "ip.src" => "IPv4"."Source"; "ip.src" => "IPv6"."Source";
    "ip.dst" => "IPv4"."Destination"; "ip.dst" => "IPv6"."Destination";
    "ip.addr" => "IPv4"."Source"; "ip.addr" => "IPv4"."Destination";
    "ip.addr" => "IPv6"."Source"; "ip.addr" => "IPv6"."Destination";
    "ip.ttl" => "IPv4"."TTL"; "ip.ttl" => "IPv6"."Hop limit";
    "ip.proto" => "IPv4"."Protocol"; "ip.length" => "IPv4"."Total length";
    "ip.id" => "IPv4"."Identification"; "ip.dscp" => "IPv4"."DSCP";

    "tcp.srcport" => "TCP"."Source port"; "tcp.dstport" => "TCP"."Destination port";
    "tcp.port" => "TCP"."Source port"; "tcp.port" => "TCP"."Destination port";
    "tcp.seq" => "TCP"."Sequence number"; "tcp.ack" => "TCP"."Acknowledgment number";
    "tcp.window" => "TCP"."Window"; "tcp.flags" => "TCP"."Flags";
    "tcp.options.mss" => "TCP"."Maximum segment size"; "tcp.options.wscale" => "TCP"."Window scale";
    "tcp.options.sack_perm" => "TCP"."SACK permitted"; "tcp.options.sack" => "TCP"."SACK blocks";
    "tcp.options.tsval" => "TCP"."Timestamp value"; "tcp.options.tsecr" => "TCP"."Timestamp echo reply";
    "tcp.flags.syn" => "TCP"."Flags" has "SYN"; "tcp.flags.ack" => "TCP"."Flags" has "ACK";
    "tcp.flags.fin" => "TCP"."Flags" has "FIN"; "tcp.flags.rst" => "TCP"."Flags" has "RST";
    "tcp.flags.reset" => "TCP"."Flags" has "RST"; "tcp.flags.psh" => "TCP"."Flags" has "PSH";
    "tcp.flags.urg" => "TCP"."Flags" has "URG";

    "udp.srcport" => "UDP"."Source port"; "udp.dstport" => "UDP"."Destination port";
    "udp.port" => "UDP"."Source port"; "udp.port" => "UDP"."Destination port";
    "udp.length" => "UDP"."Length";

    "icmp.type" => "ICMP"."Type"; "icmp.code" => "ICMP"."Code";
    "icmpv6.type" => "ICMPv6"."Type"; "icmpv6.code" => "ICMPv6"."Code";
    "icmpv6.target" => "ICMPv6"."Target address";
    "ra.prefix" => "ICMPv6"."Prefix"; "ra.dns" => "ICMPv6"."DNS servers";
    "ra.mtu" => "ICMPv6"."MTU"; "ra.lifetime" => "ICMPv6"."Router lifetime";

    "dns.name" => "DNS"."Name"; "dns.type" => "DNS"."Type"; "dns.rcode" => "DNS"."Reply code";
    "dns.id" => "DNS"."Transaction ID";
    "dns.answer" => "DNS"."Answer"; "dns.authority" => "DNS"."Authority"; "dns.additional" => "DNS"."Additional";
    "dns.a" => "DNS"."Address"; "dns.aaaa" => "DNS"."Address"; "dns.target" => "DNS"."Target";
    "dns.flags.response" => "DNS"."Flag bits" has "QR";
    "dns.flags.authoritative" => "DNS"."Flag bits" has "AA";
    "dns.flags.truncated" => "DNS"."Flag bits" has "TC";
    "dns.flags.recursion_desired" => "DNS"."Flag bits" has "RD";
    "dns.flags.recursion_available" => "DNS"."Flag bits" has "RA";
    "mdns.name" => "mDNS"."Name"; "mdns.type" => "mDNS"."Type"; "mdns.answer" => "mDNS"."Answer";
    "llmnr.name" => "LLMNR"."Name"; "nbns.name" => "NBNS"."Name";

    "dhcp.type" => "DHCP"."Message type"; "dhcp.hostname" => "DHCP"."Host name";
    "dhcp.client_mac" => "DHCP"."Client MAC"; "dhcp.your_ip" => "DHCP"."Your address";
    "dhcp.requested_ip" => "DHCP"."Requested address"; "dhcp.server" => "DHCP"."Server";
    "dhcp.router" => "DHCP"."Router"; "dhcp.dns" => "DHCP"."DNS servers";
    "dhcp.vendor" => "DHCP"."Vendor class"; "dhcp.lease" => "DHCP"."Lease time";
    "dhcp.domain" => "DHCP"."Domain name";

    "tls.sni" => "TLS"."Server name (SNI)"; "tls.type" => "TLS"."Content type";
    "tls.handshake" => "TLS"."Handshake type";
    "tls.version" => "TLS"."Supported versions"; "tls.version" => "TLS"."Negotiated version";
    "tls.record_version" => "TLS"."Version";
    "tls.cipher" => "TLS"."Cipher suite"; "tls.cipher" => "TLS"."Cipher suites";
    "tls.alpn" => "TLS"."ALPN"; "tls.group" => "TLS"."Supported groups";
    "tls.extension" => "TLS"."Extensions"; "tls.ja4" => "TLS"."JA4";
    "tls.alert" => "TLS"."Alert description"; "tls.alert.level" => "TLS"."Alert level";
    "tls.cert.subject" => "TLS"."Certificate subject"; "tls.cert.issuer" => "TLS"."Certificate issuer";
    "tls.cert.san" => "TLS"."Certificate names";

    "http.method" => "HTTP"."Method"; "http.uri" => "HTTP"."URI"; "http.status" => "HTTP"."Status code";
    "http.host" => "HTTP"."Host"; "http.user_agent" => "HTTP"."User-Agent";
    "http.content_type" => "HTTP"."Content-Type"; "http.server" => "HTTP"."Server";

    "quic.type" => "QUIC"."Packet type"; "quic.version" => "QUIC"."Version";
    "quic.dcid" => "QUIC"."Destination connection ID"; "quic.scid" => "QUIC"."Source connection ID";
    "ntp.mode" => "NTP"."Mode"; "ntp.stratum" => "NTP"."Stratum";
    "igmp.type" => "IGMP"."Type"; "igmp.group" => "IGMP"."Group address";
    "ssdp.st" => "SSDP"."Search target"; "ssdp.nt" => "SSDP"."Notification type";
    "ssdp.location" => "SSDP"."Location"; "ssdp.usn" => "SSDP"."USN";
    "ssh.banner" => "SSH"."Banner";
    "mqtt.type" => "MQTT"."Message type"; "mqtt.topic" => "MQTT"."Topic"; "mqtt.client_id" => "MQTT"."Client ID";
    "stun.type" => "STUN"."Message type"; "stun.mapped" => "STUN"."Mapped address";
];

/// Fields whose value is a `, ` separated list: each item counts on its own.
const LISTS: [&str; 10] =
    ["Cipher suites", "Supported versions", "Supported groups", "Extensions", "ALPN", "Certificate names", "DNS servers", "Router", "Flags", "Flag bits"];

/// The protocol word that selects packets of a protocol, for every protocol but `Other`.
pub fn proto_word(word: &str) -> Option<Proto> {
    Proto::ALL.into_iter().filter(|p| *p != Proto::Other).find(|p| p.label().eq_ignore_ascii_case(word))
}

pub fn known(key: &str) -> bool {
    ROWS.iter().any(|r| r.key == key)
}

/// A `flags` key: on its own it asks whether the flag is set, not whether it exists.
pub fn is_flag(key: &str) -> bool {
    ROWS.iter().any(|r| r.key == key && r.flag.is_some())
}

/// Every value the frame has under `key`; empty when the field is not there.
pub fn values<'a>(key: &str, layers: &'a [Layer]) -> Vec<&'a str> {
    let mut out = Vec::new();
    for row in ROWS.iter().filter(|r| r.key == key) {
        for f in layers.iter().filter(|l| l.name == row.layer).flat_map(|l| &l.fields).filter(|f| f.name == row.field) {
            let value = f.value.as_str();
            match row.flag {
                Some(flag) => out.push(if value.split(", ").any(|v| v == flag) { "1" } else { "0" }),
                // one "Address" field serves both record kinds
                None if key == "dns.a" && value.contains(':') => {}
                None if key == "dns.aaaa" && !value.contains(':') => {}
                None if LISTS.contains(&row.field) => {
                    out.push(value);
                    if value.contains(", ") {
                        out.extend(value.split(", "));
                    }
                }
                None => out.push(value),
            }
        }
    }
    out
}

/// The value as one would type it: `NXDOMAIN (3)` is `3`, `TLS_X (0x1301)` is `TLS_X`.
fn short(value: &str) -> &str {
    let Some((head, tail)) = value.strip_suffix(')').and_then(|v| v.rsplit_once(" (")) else { return value };
    if tail.starts_with(|c: char| c.is_ascii_digit()) && !tail.starts_with("0x") { tail } else { head }
}

fn quoted(value: &str) -> String {
    let plain = !value.is_empty()
        && !value.contains(|c: char| c.is_whitespace() || "()<>=!\"'\\".contains(c))
        && !["and", "or", "not", "contains"].iter().any(|w| value.eq_ignore_ascii_case(w));
    if plain {
        value.to_string()
    } else {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// The filter term that selects frames with this field value, if the field has a key.
pub fn term(layer: &str, field: &str, value: &str) -> Option<String> {
    let row = ROWS.iter().find(|r| r.layer == layer && r.field == field && r.flag.is_none())?;
    let mut key = row.key;
    if key == "dns.a" && value.contains(':') {
        key = "dns.aaaa";
    }
    let value = if LISTS.contains(&field) { value.split(", ").next().unwrap_or(value) } else { value };
    let value = short(value);
    (!value.is_empty()).then(|| format!("{key} == {}", quoted(value)))
}
