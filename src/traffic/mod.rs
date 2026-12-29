//! Traffic inspector: what is happening on the network (a small cousin of Wireshark).
//!
//! No window code here: the router agent uses it too. Design notes: `docs/TRAFFIC.md`.
//!
//! Bytes come from one of three sources (sample generator, a pcap file, the router
//! agent running `tcpdump`) and all go the same way: [`dissect`] -> [`flows::Store`]
//! -> [`filter`]. Connections can also come from the kernel's table ([`conntrack`]).
//!
//! The agent build uses `panic = "abort"`: nothing that reads packet or file bytes may
//! index or slice without a bounds check.
#![allow(dead_code)] // the window build and the agent build each use a different part

pub mod capture;
pub mod conntrack;
pub mod dissect;
pub mod dns_time;
pub mod exchanges;
pub mod filter;
pub mod follow;
pub mod filter_fields;
pub mod flows;
#[cfg(any(feature = "gui", test))] // the agent serves none of it
pub mod insight;
pub mod pcap;
pub mod remote;
pub mod sample;
pub mod streams;
pub mod tcp_marks;

use std::net::IpAddr;

/// pcap link type for Ethernet, the only one supported.
pub const LINK_ETHERNET: u32 = 1;

/// One captured frame as it came off the wire (possibly cut short by the snap length).
#[derive(Clone, Debug, PartialEq)]
pub struct RawPacket {
    /// Microseconds since the Unix epoch.
    pub ts_us: u64,
    /// Length on the wire; `data` may be shorter.
    pub orig_len: u32,
    pub data: Vec<u8>,
}

/// The most specific protocol recognised in a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Proto {
    #[default] Other, Arp, Icmp, Icmpv6, Tcp, Udp, Dns, Mdns, Dhcp, Ntp, Tls, Quic, Http,
    Igmp, Ssdp, Llmnr, Nbns, Ssh, Mqtt, Stun,
}

impl Proto {
    pub const ALL: [Proto; 20] = [Proto::Other, Proto::Arp, Proto::Icmp, Proto::Icmpv6, Proto::Tcp, Proto::Udp, Proto::Dns, Proto::Mdns, Proto::Dhcp, Proto::Ntp, Proto::Tls, Proto::Quic, Proto::Http, Proto::Igmp, Proto::Ssdp, Proto::Llmnr, Proto::Nbns, Proto::Ssh, Proto::Mqtt, Proto::Stun];
    pub fn label(self) -> &'static str {
        match self {
            Proto::Other => "Other", Proto::Arp => "ARP", Proto::Icmp => "ICMP", Proto::Icmpv6 => "ICMPv6",
            Proto::Tcp => "TCP", Proto::Udp => "UDP", Proto::Dns => "DNS", Proto::Mdns => "mDNS",
            Proto::Dhcp => "DHCP", Proto::Ntp => "NTP", Proto::Tls => "TLS", Proto::Quic => "QUIC", Proto::Http => "HTTP",
            Proto::Igmp => "IGMP", Proto::Ssdp => "SSDP", Proto::Llmnr => "LLMNR", Proto::Nbns => "NBNS",
            Proto::Ssh => "SSH", Proto::Mqtt => "MQTT", Proto::Stun => "STUN",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash, PartialOrd, Ord)]
pub enum Transport { Tcp, Udp, Icmp, #[default] Other }

impl Transport {
    pub fn label(self) -> &'static str {
        match self { Transport::Tcp => "TCP", Transport::Udp => "UDP", Transport::Icmp => "ICMP", Transport::Other => "-" }
    }
}

/// A named value inside a layer. `range` is the byte range `start..end` in the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: &'static str,
    pub value: String,
    pub range: (usize, usize),
}

/// One protocol header, shown as one node of the detail tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub name: &'static str,
    pub range: (usize, usize),
    pub fields: Vec<Field>,
}

/// What one frame is. The layer tree is not part of it: see [`dissect::layers`].
#[derive(Clone, Debug, Default)]
pub struct Decoded {
    pub src_mac: String,
    pub dst_mac: String,
    pub src_ip: Option<IpAddr>,
    pub dst_ip: Option<IpAddr>,
    pub src_port: Option<u16>,
    pub dst_port: Option<u16>,
    pub transport: Transport,
    pub proto: Proto,
    /// One-line description, like Wireshark's "Info" column.
    pub info: String,
    /// Name the client asked for: DNS question, TLS SNI or HTTP Host.
    pub server_name: Option<String>,
    /// Address to name pairs learnt from DNS answers. Empty in a kept packet: the store takes them.
    pub names: Vec<(IpAddr, String)>,
    /// Something went wrong: a reset, an error answer, a refusal. The list marks the row.
    pub problem: bool,
    /// The TCP header, for stream reassembly (see [`streams`]).
    pub tcp: Option<TcpSeg>,
    /// Sent again, late or a repeated acknowledgment; told by the store, which sees the
    /// packets before.
    pub mark: Option<tcp_marks::Mark>,
    /// Pieces of a ClientHello that did not fit into one QUIC packet. Empty in a kept
    /// packet: the store takes them.
    pub quic: Option<Box<CryptoParts>>,
}

/// The CRYPTO frames of one QUIC Initial packet.
#[derive(Clone, Debug)]
pub struct CryptoParts {
    /// Tells two connections between the same ports apart.
    pub connection: u32,
    /// Position in the handshake and the bytes there.
    pub parts: Vec<(usize, Vec<u8>)>,
}

/// What stream reassembly needs from a TCP segment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TcpSeg {
    pub seq: u32,
    pub ack: u32,
    /// The flag byte: see [`streams::FIN`] and friends.
    pub flags: u8,
    pub window: u16,
    /// Captured payload, `start..end` in the frame.
    pub data: (usize, usize),
    /// Payload length on the wire; a short capture holds less.
    pub wire_len: u32,
}

impl Decoded {
    /// IP address when there is one, otherwise the MAC address.
    pub fn src(&self) -> String { self.src_ip.map(|i| i.to_string()).unwrap_or_else(|| self.src_mac.clone()) }
    pub fn dst(&self) -> String { self.dst_ip.map(|i| i.to_string()).unwrap_or_else(|| self.dst_mac.clone()) }
}

#[derive(Clone, Debug)]
pub struct Packet {
    /// Increases by one for every packet a store takes in; never reused.
    pub seq: u64,
    pub raw: RawPacket,
    pub d: Decoded,
}

/// A conversation between two ends, seen from the home side (`local` is the device).
#[derive(Clone, Debug, PartialEq)]
pub struct Flow {
    pub local: IpAddr,
    pub local_port: u16,
    pub remote: IpAddr,
    pub remote_port: u16,
    pub transport: Transport,
    pub proto: Proto,
    /// Host name if known (SNI, HTTP Host or an earlier DNS answer).
    pub name: Option<String>,
    /// Bytes sent by the device. `None` = not measured (never show it as zero).
    pub up: Option<u64>,
    /// Bytes received by the device.
    pub down: Option<u64>,
    pub packets: Option<u64>,
    /// Connection state from the kernel table, empty for captured flows.
    pub state: String,
}

/// An address on the home side of the router.
pub fn is_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_private() || a.is_link_local() || a.is_loopback(),
        IpAddr::V6(a) => a.is_loopback() || (a.segments()[0] & 0xfe00) == 0xfc00 || (a.segments()[0] & 0xffc0) == 0xfe80,
    }
}
