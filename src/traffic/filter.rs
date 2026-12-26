//! Display filter, e.g. `dns or port 443 and not ip 10.0.0.10`.
//!
//! Terms: a protocol name, `ip`/`src`/`dst <address or network>`, `host <name part>`,
//! `port <n>`, `mac <mac>`, `len > n`, `len < n`, or any other word (searched in the
//! addresses, the info line and the server name). `not` binds tightest, then `and`
//! (also implied between adjacent terms), then `or`.
//!
//! The text can come over HTTP and the router build aborts on panic, so length and
//! nesting are bounded. Errors are fixed English sentences (translation keys).
use super::{Packet, Proto, Transport};
use std::net::IpAddr;

const MAX_LEN: usize = 1000;
const MAX_DEPTH: usize = 32;

#[derive(Clone, Debug, Default)]
pub struct Filter {
    root: Option<Expr>,
}

/// `All` and `Any` hold lists, so a long filter does not make a deep tree.
#[derive(Clone, Debug)]
enum Expr {
    All(Vec<Expr>),
    Any(Vec<Expr>),
    Not(Box<Expr>),
    Proto(Proto),
    Transport(Transport),
    Ip(Net),
    Src(Net),
    Dst(Net),
    Host(String),
    Port(u16),
    Mac(String),
    Longer(u64),
    Shorter(u64),
    Word(String),
}

#[derive(Clone, Copy, Debug)]
struct Net {
    addr: IpAddr,
    prefix: u32,
}

impl Net {
    fn parse(text: &str) -> Option<Net> {
        let (a, p) = match text.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (text, None),
        };
        let addr: IpAddr = a.parse().ok()?;
        let width = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match p {
            Some(p) => p.parse::<u32>().ok().filter(|n| *n <= width)?,
            None => width,
        };
        Some(Net { addr, prefix })
    }

    fn contains(&self, ip: Option<IpAddr>) -> bool {
        // A shift by the full width (prefix 0) gives no result, which means "no bits to compare".
        match (self.addr, ip) {
            (IpAddr::V4(n), Some(IpAddr::V4(a))) => {
                (u32::from(n) ^ u32::from(a)).checked_shr(32u32.saturating_sub(self.prefix)).unwrap_or(0) == 0
            }
            (IpAddr::V6(n), Some(IpAddr::V6(a))) => {
                (u128::from(n) ^ u128::from(a)).checked_shr(128u32.saturating_sub(self.prefix)).unwrap_or(0) == 0
            }
            _ => false,
        }
    }
}

/// Lower-case hex pairs joined by `:`, or `None` if this is not a MAC address.
fn normal_mac(text: &str) -> Option<String> {
    let parts: Vec<&str> = text.split([':', '-']).collect();
    let ok = parts.len() == 6 && parts.iter().all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()));
    ok.then(|| parts.join(":").to_ascii_lowercase())
}

fn tokens(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for word in text.split_whitespace() {
        let mut rest = word;
        while let Some(at) = rest.find(['(', ')', '<', '>']) {
            // All four are one byte, so `at + 1` is a character boundary.
            let (head, tail) = rest.split_at(at);
            let (mark, tail) = tail.split_at(1);
            if !head.is_empty() {
                out.push(head);
            }
            out.push(mark);
            rest = tail;
        }
        if !rest.is_empty() {
            out.push(rest);
        }
    }
    out
}

fn is_mark(t: &str) -> bool {
    matches!(t, "(" | ")" | "<" | ">")
}

struct Parser<'a> {
    tokens: Vec<&'a str>,
    at: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a str> {
        self.tokens.get(self.at).copied()
    }
    fn take(&mut self) -> Option<&'a str> {
        let t = self.peek();
        if t.is_some() {
            self.at += 1;
        }
        t
    }
    fn eat(&mut self, word: &str) -> bool {
        let found = self.peek().is_some_and(|t| t.eq_ignore_ascii_case(word));
        if found {
            self.at += 1;
        }
        found
    }
    /// The value after a keyword.
    fn value(&mut self, error: &str) -> Result<&'a str, String> {
        self.take().filter(|t| !is_mark(t)).ok_or_else(|| error.to_string())
    }
    fn deeper(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("The filter is nested too deeply.".into());
        }
        Ok(())
    }

    fn any(&mut self) -> Result<Expr, String> {
        let mut parts = vec![self.all()?];
        while self.eat("or") {
            parts.push(self.all()?);
        }
        Ok(single_or(parts, Expr::Any))
    }

    fn all(&mut self) -> Result<Expr, String> {
        let mut parts = vec![self.unary()?];
        loop {
            if self.eat("and") {
                parts.push(self.unary()?);
                continue;
            }
            match self.peek() {
                Some(t) if t != ")" && !t.eq_ignore_ascii_case("or") => parts.push(self.unary()?),
                _ => break,
            }
        }
        Ok(single_or(parts, Expr::All))
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if self.eat("not") {
            self.deeper()?;
            let inner = self.unary()?;
            self.depth -= 1;
            return Ok(Expr::Not(Box::new(inner)));
        }
        let Some(token) = self.take() else { return Err("The filter ends too early.".into()) };
        let word = token.to_lowercase();
        Ok(match word.as_str() {
            "(" => {
                self.deeper()?;
                let inner = self.any()?;
                self.depth -= 1;
                if !self.eat(")") {
                    return Err("A closing parenthesis is missing.".into());
                }
                inner
            }
            ")" | "<" | ">" | "and" | "or" => return Err("An operator is in the wrong place.".into()),
            "tcp" => Expr::Transport(Transport::Tcp),
            "udp" => Expr::Transport(Transport::Udp),
            "icmp" => Expr::Transport(Transport::Icmp),
            "arp" => Expr::Proto(Proto::Arp),
            "dns" => Expr::Proto(Proto::Dns),
            "mdns" => Expr::Proto(Proto::Mdns),
            "dhcp" => Expr::Proto(Proto::Dhcp),
            "ntp" => Expr::Proto(Proto::Ntp),
            "tls" => Expr::Proto(Proto::Tls),
            "quic" => Expr::Proto(Proto::Quic),
            "http" => Expr::Proto(Proto::Http),
            "ip" | "src" | "dst" => {
                let error = "Expected an IP address or network.";
                let net = Net::parse(self.value(error)?).ok_or_else(|| error.to_string())?;
                match word.as_str() {
                    "ip" => Expr::Ip(net),
                    "src" => Expr::Src(net),
                    _ => Expr::Dst(net),
                }
            }
            "host" => Expr::Host(self.value("Expected a host name.")?.to_lowercase()),
            "port" => {
                let error = "Expected a port number from 0 to 65535.";
                Expr::Port(self.value(error)?.parse().map_err(|_| error.to_string())?)
            }
            "mac" => {
                let error = "Expected a MAC address.";
                Expr::Mac(normal_mac(self.value(error)?).ok_or_else(|| error.to_string())?)
            }
            "len" => {
                let error = "Expected len > number or len < number.";
                let longer = match self.take() {
                    Some(">") => true,
                    Some("<") => false,
                    _ => return Err(error.into()),
                };
                let n = self.value(error)?.parse().map_err(|_| error.to_string())?;
                if longer { Expr::Longer(n) } else { Expr::Shorter(n) }
            }
            _ => Expr::Word(word),
        })
    }
}

fn single_or(mut parts: Vec<Expr>, many: fn(Vec<Expr>) -> Expr) -> Expr {
    match parts.pop() {
        Some(only) if parts.is_empty() => only,
        Some(last) => {
            parts.push(last);
            many(parts)
        }
        None => many(parts),
    }
}

impl Expr {
    fn matches(&self, p: &Packet) -> bool {
        let d = &p.d;
        let has = |text: &str, part: &str| text.to_lowercase().contains(part);
        match self {
            Expr::All(parts) => parts.iter().all(|e| e.matches(p)),
            Expr::Any(parts) => parts.iter().any(|e| e.matches(p)),
            Expr::Not(e) => !e.matches(p),
            Expr::Proto(x) => d.proto == *x,
            Expr::Transport(x) => d.transport == *x,
            Expr::Ip(n) => n.contains(d.src_ip) || n.contains(d.dst_ip),
            Expr::Src(n) => n.contains(d.src_ip),
            Expr::Dst(n) => n.contains(d.dst_ip),
            Expr::Host(x) => d.server_name.as_deref().is_some_and(|s| has(s, x)),
            Expr::Port(x) => d.src_port == Some(*x) || d.dst_port == Some(*x),
            Expr::Mac(x) => [&d.src_mac, &d.dst_mac].into_iter().any(|m| normal_mac(m).as_deref() == Some(x.as_str())),
            Expr::Longer(n) => u64::from(p.raw.orig_len) > *n,
            Expr::Shorter(n) => u64::from(p.raw.orig_len) < *n,
            Expr::Word(x) => {
                has(&d.src(), x) || has(&d.dst(), x) || has(&d.info, x) || d.server_name.as_deref().is_some_and(|s| has(s, x))
            }
        }
    }
}

impl Filter {
    /// Empty text matches everything. The error is a short human-readable English text.
    pub fn parse(text: &str) -> Result<Filter, String> {
        if text.len() > MAX_LEN {
            return Err("The filter is too long.".into());
        }
        let mut p = Parser { tokens: tokens(text), at: 0, depth: 0 };
        if p.tokens.is_empty() {
            return Ok(Filter::default());
        }
        let root = p.any()?;
        // Only a stray `)` can stop the parser before the end.
        if p.peek().is_some() {
            return Err("There is an extra closing parenthesis.".into());
        }
        Ok(Filter { root: Some(root) })
    }

    pub fn matches(&self, p: &Packet) -> bool {
        self.root.as_ref().is_none_or(|e| e.matches(p))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Decoded, RawPacket};
    use super::*;

    fn packet() -> Packet {
        Packet {
            seq: 1,
            raw: RawPacket { ts_us: 0, orig_len: 120, data: Vec::new() },
            d: Decoded {
                src_mac: "02:00:00:aa:bb:01".into(),
                dst_mac: "02:00:00:aa:bb:02".into(),
                src_ip: "192.168.1.20".parse().ok(),
                dst_ip: "203.0.113.7".parse().ok(),
                src_port: Some(51000),
                dst_port: Some(443),
                transport: Transport::Tcp,
                proto: Proto::Tls,
                info: "Client Hello".into(),
                server_name: Some("Media.Example.net".into()),
                ..Decoded::default()
            },
        }
    }

    fn hit(text: &str) -> bool {
        Filter::parse(text).unwrap_or_else(|e| panic!("{text}: {e}")).matches(&packet())
    }

    #[test]
    fn terms() {
        for t in [
            "", "  ", "tcp", "TLS", "ip 192.168.1.20", "ip 203.0.113.0/24", "ip 0.0.0.0/0", "src 192.168.1.0/24",
            "dst 203.0.113.7", "host example", "port 443", "port 51000", "mac 02-00-00-AA-BB-02", "len > 100", "len<121",
            "hello", "media.example", "203.0.113", "192.168",
        ] {
            assert!(hit(t), "{t}");
        }
        for t in [
            "udp", "dns", "arp", "icmp", "http", "ip 192.168.1.21", "ip ::/0", "src 203.0.113.7", "dst 192.168.1.20",
            "host other", "port 80", "mac 02:00:00:aa:bb:03", "len > 120", "len < 120", "nothing",
        ] {
            assert!(!hit(t), "{t}");
        }
    }

    #[test]
    fn operators() {
        assert!(hit("tcp port 443"));
        assert!(hit("tcp and tls"));
        assert!(!hit("tcp udp"));
        assert!(hit("udp or tls"));
        assert!(hit("tls or udp and port 1"), "and binds tighter than or");
        assert!(!hit("(tls or udp) and port 1"));
        assert!(hit("not udp"));
        assert!(!hit("not udp and dns"), "not binds tighter than and");
        assert!(hit("not (udp and dns)"));
        assert!(hit("NOT not tcp"));
    }

    #[test]
    fn bad_input_is_an_error() {
        for t in [
            "(", ")", "()", "tcp)", "(tcp", "and", "tcp and", "tcp or or udp", "not", "ip", "ip nonsense", "ip 10.0.0.0/33",
            "ip ::/129", "port 70000", "port x", "mac 1:2", "len 5", "len >", "len > x", "host (", "> 5",
        ] {
            assert!(Filter::parse(t).is_err(), "{t}");
        }
    }

    #[test]
    fn hostile_input_is_bounded() {
        assert!(Filter::parse(&"(".repeat(900)).is_err());
        assert!(Filter::parse(&"not ".repeat(200)).is_err());
        assert!(Filter::parse(&"q ".repeat(1000)).is_err());
        assert!(!hit(&"q ".repeat(500)));
        assert!(Filter::parse("žltý<<").is_err());
        assert!(!hit("žltý"));
        assert!(hit(&format!("{}tcp{}", "(".repeat(MAX_DEPTH), ")".repeat(MAX_DEPTH))));
    }
}
