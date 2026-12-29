//! Display filter, e.g. `dns or port 443 and not ip 10.0.0.10`.
//!
//! Terms: a protocol name, `ip`/`src`/`dst <address or network>`, `host <name part>`,
//! `port <n>`, `mac <mac>`, `len > n`, `len < n`, `retransmission`, `out-of-order`, `duplicate-ack`, a field of the detail tree
//! (`tls.sni == a.example.com`, `dns.name contains example`, `dns.rcode != 0`,
//! `ip.src == 10.0.0.0/24`, `tcp.flags.syn`; the keys are in [`filter_fields`]), or any
//! other word (searched in the addresses, the info line and the server name). `not` binds
//! tightest, then `and` (also implied between adjacent terms), then `or`. A value with
//! spaces goes in quotes.
//!
//! A packet without the field matches no comparison, `!=` included; with several values
//! (two ports, many cipher suites) `!=` means that none of them is equal.
//!
//! The text can come over HTTP and the router build aborts on panic, so length and
//! nesting are bounded. Errors are fixed English sentences (translation keys).
use super::tcp_marks::Mark;
use super::{dissect, filter_fields, Layer, Packet, Proto, Transport};
use std::cell::OnceCell;
use std::net::IpAddr;

const MAX_LEN: usize = 1000;
const MAX_DEPTH: usize = 32;

#[derive(Clone, Debug, Default)]
pub struct Filter {
    root: Option<Expr>,
}

/// The filter `current` narrowed by `term`, for "filter by this". A filter that is empty
/// or not valid is replaced, and so is one that would grow past what can be read.
pub fn narrowed(current: &str, term: &str) -> String {
    let current = current.trim();
    if current.is_empty() || Filter::parse(current).is_err() {
        return term.to_string();
    }
    // `and` binds tighter than `or`: keep the old filter together
    let has_or = current.split(|c: char| c.is_whitespace() || c == '(' || c == ')').any(|w| w.eq_ignore_ascii_case("or") || w == "||");
    let joined = if has_or { format!("({current}) and {term}") } else { format!("{current} and {term}") };
    if Filter::parse(&joined).is_ok() {
        joined
    } else {
        term.to_string()
    }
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
    /// A reset, an error answer or a refusal.
    Problem,
    /// Sent again, out of order or a repeated acknowledgment.
    Marked(Mark),
    /// A field of the detail tree on its own: it is there (a flag: it is set).
    Has(String),
    Compare(String, Op, String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Equal,
    NotEqual,
    Contains,
    Greater,
    Less,
    AtLeast,
    AtMost,
}

impl Op {
    fn parse(t: &str) -> Option<Op> {
        Some(match t {
            "==" => Op::Equal,
            "!=" => Op::NotEqual,
            ">" => Op::Greater,
            "<" => Op::Less,
            ">=" => Op::AtLeast,
            "<=" => Op::AtMost,
            _ if t.eq_ignore_ascii_case("contains") => Op::Contains,
            _ => return None,
        })
    }
}

/// A decimal or `0x` number, also the one in `NXDOMAIN (3)` or `43200 s`.
fn number(text: &str) -> Option<u64> {
    let inner = text.strip_suffix(')').and_then(|t| t.rsplit_once('(')).map(|t| t.1);
    let word = inner.unwrap_or_else(|| text.split(' ').next().unwrap_or(""));
    match word.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => word.parse().ok(),
    }
}

fn equal(value: &str, want: &str) -> bool {
    let same = |a: &str| a.eq_ignore_ascii_case(want) || a.to_lowercase() == want.to_lowercase();
    if same(value) {
        return true;
    }
    // `NXDOMAIN (3)` is equal to the name and to the number
    if let Some((head, tail)) = value.strip_suffix(')').and_then(|v| v.rsplit_once(" (")) {
        if same(head) || same(tail) {
            return true;
        }
    }
    if let (Some(net), Ok(ip)) = (Net::parse(want), value.parse::<IpAddr>()) {
        return net.contains(Some(ip));
    }
    if let (Some(a), Some(b)) = (normal_mac(value), normal_mac(want)) {
        return a == b;
    }
    number(want).is_some_and(|w| number(value) == Some(w))
}

fn compare(values: &[&str], op: Op, want: &str) -> bool {
    let ordered = |test: fn(u64, u64) -> bool| number(want).is_some_and(|w| values.iter().any(|v| number(v).is_some_and(|v| test(v, w))));
    match op {
        Op::Equal => values.iter().any(|v| equal(v, want)),
        Op::NotEqual => !values.is_empty() && !values.iter().any(|v| equal(v, want)),
        Op::Contains => {
            let want = want.to_lowercase();
            values.iter().any(|v| v.to_lowercase().contains(&want))
        }
        Op::Greater => ordered(|a, b| a > b),
        Op::Less => ordered(|a, b| a < b),
        Op::AtLeast => ordered(|a, b| a >= b),
        Op::AtMost => ordered(|a, b| a <= b),
    }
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

struct Token {
    text: String,
    /// A quoted token is always a value, never a keyword or an operator.
    quoted: bool,
}

/// Words, parentheses, comparison operators and `"quoted values"` (with `\"` and `\\`).
/// A single `=` belongs to its word, as in `seq=5`.
fn tokens(text: &str) -> Result<Vec<Token>, String> {
    fn end(word: &mut String, out: &mut Vec<Token>) {
        if !word.is_empty() {
            out.push(Token { text: std::mem::take(word), quoted: false });
        }
    }
    let mut out = Vec::new();
    let mut word = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' | '\'' if word.is_empty() => {
                let mut value = String::new();
                loop {
                    match chars.next() {
                        Some(x) if x == c => break,
                        Some('\\') => value.extend(chars.next()),
                        Some(x) => value.push(x),
                        None => return Err("A quoted value is not closed.".into()),
                    }
                }
                out.push(Token { text: value, quoted: true });
            }
            '(' | ')' => {
                end(&mut word, &mut out);
                out.push(Token { text: c.into(), quoted: false });
            }
            '<' | '>' => {
                end(&mut word, &mut out);
                let text = if chars.next_if_eq(&'=').is_some() { format!("{c}=") } else { c.into() };
                out.push(Token { text, quoted: false });
            }
            '=' | '!' if chars.peek() == Some(&'=') => {
                chars.next();
                end(&mut word, &mut out);
                out.push(Token { text: format!("{c}="), quoted: false });
            }
            c if c.is_whitespace() => end(&mut word, &mut out),
            c => word.push(c),
        }
    }
    end(&mut word, &mut out);
    Ok(out)
}

fn is_mark(t: &str) -> bool {
    matches!(t, "(" | ")" | "<" | ">" | "==" | "!=" | ">=" | "<=")
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
}

impl Parser {
    /// The next token if it can be a keyword or an operator.
    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.at).filter(|t| !t.quoted).map(|t| t.text.as_str())
    }
    fn take(&mut self) -> Option<(String, bool)> {
        let t = self.tokens.get(self.at).map(|t| (t.text.clone(), t.quoted));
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
    /// The value after a keyword or an operator.
    fn value(&mut self, error: &str) -> Result<String, String> {
        match self.take() {
            Some((t, quoted)) if quoted || !is_mark(&t) => Ok(t),
            _ => Err(error.to_string()),
        }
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
            if self.at >= self.tokens.len() || matches!(self.peek(), Some(t) if t == ")" || t.eq_ignore_ascii_case("or")) {
                break;
            }
            parts.push(self.unary()?);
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
        let Some((token, quoted)) = self.take() else { return Err("The filter ends too early.".into()) };
        let word = token.to_lowercase();
        if quoted {
            return Ok(Expr::Word(word));
        }
        if let Some(op) = self.peek().and_then(Op::parse) {
            // `len > n` keeps its own meaning below
            if word != "len" && !is_mark(&word) {
                if !filter_fields::known(&word) {
                    return Err("Unknown field name.".into());
                }
                self.at += 1;
                let value = self.value("Expected a value after the operator.")?;
                if matches!(op, Op::Greater | Op::Less | Op::AtLeast | Op::AtMost) && number(&value).is_none() {
                    return Err("Expected a number.".into());
                }
                return Ok(Expr::Compare(word, op, value));
            }
        }
        if filter_fields::known(&word) {
            return Ok(Expr::Has(word));
        }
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
            ")" | "<" | ">" | "==" | "!=" | ">=" | "<=" | "and" | "or" => return Err("An operator is in the wrong place.".into()),
            "tcp" => Expr::Transport(Transport::Tcp),
            "udp" => Expr::Transport(Transport::Udp),
            "icmp" => Expr::Transport(Transport::Icmp),
            "ip" | "src" | "dst" => {
                let error = "Expected an IP address or network.";
                let net = Net::parse(&self.value(error)?).ok_or_else(|| error.to_string())?;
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
                Expr::Mac(normal_mac(&self.value(error)?).ok_or_else(|| error.to_string())?)
            }
            "len" => {
                let error = "Expected len > number or len < number.";
                let longer = match self.take() {
                    Some((t, false)) if t == ">" => true,
                    Some((t, false)) if t == "<" => false,
                    _ => return Err(error.into()),
                };
                let n = self.value(error)?.parse().map_err(|_| error.to_string())?;
                if longer { Expr::Longer(n) } else { Expr::Shorter(n) }
            }
            _ => match filter_fields::proto_word(&word) {
                Some(proto) => Expr::Proto(proto),
                None if word.eq_ignore_ascii_case("problem") => Expr::Problem,
                None if word.eq_ignore_ascii_case("retransmission") => Expr::Marked(Mark::Retransmission),
                None if word.eq_ignore_ascii_case("out-of-order") => Expr::Marked(Mark::OutOfOrder),
                None if word.eq_ignore_ascii_case("duplicate-ack") => Expr::Marked(Mark::DuplicateAck),
                None => Expr::Word(word),
            },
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
    /// `tree` is filled on the first field term and shared by the others.
    fn matches(&self, p: &Packet, tree: &OnceCell<Vec<Layer>>) -> bool {
        let layers = || tree.get_or_init(|| dissect::layers(&p.raw.data)).as_slice();
        let d = &p.d;
        let has = |text: &str, part: &str| text.to_lowercase().contains(part);
        match self {
            Expr::All(parts) => parts.iter().all(|e| e.matches(p, tree)),
            Expr::Any(parts) => parts.iter().any(|e| e.matches(p, tree)),
            Expr::Not(e) => !e.matches(p, tree),
            Expr::Proto(x) => d.proto == *x,
            Expr::Problem => d.problem,
            Expr::Marked(m) => d.mark == Some(*m),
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
            Expr::Has(key) => {
                let flag = filter_fields::is_flag(key);
                filter_fields::values(key, layers()).iter().any(|v| !flag || *v == "1")
            }
            Expr::Compare(key, op, want) => compare(&filter_fields::values(key, layers()), *op, want),
        }
    }
}

impl Filter {
    /// Empty text matches everything. The error is a short human-readable English text.
    pub fn parse(text: &str) -> Result<Filter, String> {
        if text.len() > MAX_LEN {
            return Err("The filter is too long.".into());
        }
        let mut p = Parser { tokens: tokens(text)?, at: 0, depth: 0 };
        if p.tokens.is_empty() {
            return Ok(Filter::default());
        }
        let root = p.any()?;
        // Only a stray `)` can stop the parser before the end.
        if p.at < p.tokens.len() {
            return Err("There is an extra closing parenthesis.".into());
        }
        Ok(Filter { root: Some(root) })
    }

    pub fn matches(&self, p: &Packet) -> bool {
        self.root.as_ref().is_none_or(|e| e.matches(p, &OnceCell::new()))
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

    fn real(data: Vec<u8>) -> Packet {
        let d = dissect::dissect(&data);
        Packet { seq: 1, raw: RawPacket { ts_us: 0, orig_len: data.len() as u32, data }, d }
    }

    fn sample() -> Vec<Packet> {
        crate::traffic::sample::packets(1_000_000_000, 1_120_000_000).into_iter().map(|p| real(p.data)).collect()
    }

    fn count(list: &[Packet], text: &str) -> usize {
        let f = Filter::parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
        list.iter().filter(|p| f.matches(p)).count()
    }

    #[test]
    fn field_terms() {
        let list = sample();
        for t in [
            "tls.sni == video.example.net", "dns.name contains example", "dns.name == VIDEO.example.net", "http.method == GET",
            "dns.rcode != 0", "dns.rcode == 3", "dns.rcode == NXDOMAIN", "tcp.flags.syn", "tcp.flags.rst == 1", "ip.src == 10.0.0.0/24",
            "ip.addr==203.0.113.10", "tcp.port == 443", "tcp.srcport > 49000", "tls.cipher == 0x1301", "tls.cipher contains aes_128",
            "tls.alpn == h2", "tls.version == 0x0304", "tls.ja4 contains t13d", "http.status >= 400", "tls.alert == handshake_failure",
            "tls.cert.san contains updates", "igmp.group == 239.255.255.250", "mqtt.topic contains kitchen", "ssh.banner",
            "stun.mapped == 203.0.113.77", "dhcp.type == ACK", "dns.a == 192.0.2.33", "eth.src == 02-4C-AB-00-00-01",
            "http.user_agent == \"home-device/1.0\"", "http.method == POST and ip.dst == 198.51.100.133", "not tcp.flags.syn and tcp",
            "icmpv6", "igmp", "ssdp", "llmnr", "nbns", "ssh", "mqtt", "stun",
        ] {
            assert!(count(&list, t) > 0, "{t}");
        }
        for t in ["tls.sni == nowhere.example.com", "dns.a == 2001:db8::1", "ip.src == 192.0.2.0/24 and ip.dst == 192.0.2.0/24", "http.status == 500"] {
            assert_eq!(count(&list, t), 0, "{t}");
        }
        // an absent field matches nothing, not even "is not"
        assert_eq!(count(&list, "arp and dns.rcode != 0"), 0);
        assert_eq!(count(&list, "tcp.port != 443 and tcp.port == 443"), 0);
        assert!(count(&list, "not dns.rcode != 0") > count(&list, "dns.rcode == 0"));
    }

    #[test]
    fn free_text_keeps_working_and_bad_field_terms_are_errors() {
        for t in ["media.example", "\"Client Hello\"", "'and'"] {
            Filter::parse(t).unwrap_or_else(|e| panic!("{t}: {e}"));
        }
        assert!(hit("\"client hello\"") && !hit("\"and\""));
        assert!(!hit("seq=5"), "a single = stays in its word");
        for t in ["nope.field == 1", "foo == 1", "tls.sni ==", "tls.sni == )", "tcp.port > x", "== 3", "tls.sni == \"open", "tls.sni contains"] {
            assert!(Filter::parse(t).is_err(), "{t}");
        }
    }

    #[test]
    fn every_protocol_is_a_filter_word() {
        for proto in Proto::ALL.into_iter().filter(|p| *p != Proto::Other) {
            let mut p = packet();
            p.d.proto = proto;
            p.d.transport = match proto {
                Proto::Udp => Transport::Udp,
                Proto::Icmp => Transport::Icmp,
                _ => Transport::Tcp,
            };
            assert!(Filter::parse(proto.label()).is_ok_and(|f| f.matches(&p)), "{}", proto.label());
        }
    }

    #[test]
    fn narrowing_keeps_the_old_filter_together() {
        assert_eq!(narrowed("  ", "port == 53"), "port == 53");
        assert_eq!(narrowed("port ==", "dns"), "dns", "a broken filter is replaced");
        assert_eq!(narrowed("dns", "ip.ttl == 64"), "dns and ip.ttl == 64");
        assert_eq!(narrowed("dns or arp", "tls"), "(dns or arp) and tls");
        // picking again and again stays readable by the parser
        let mut all = String::from("dns or arp");
        for _ in 0..200 {
            all = narrowed(&all, "len > 1");
            assert!(Filter::parse(&all).is_ok(), "{all}");
        }
    }

    /// "Filter by this" must select the packet it was taken from.
    #[test]
    fn the_term_of_every_field_matches_its_packet() {
        let mut keys = std::collections::HashSet::new();
        for p in sample() {
            for layer in dissect::layers(&p.raw.data) {
                for f in &layer.fields {
                    let Some(term) = filter_fields::term(layer.name, f.name, &f.value) else { continue };
                    let filter = Filter::parse(&term).unwrap_or_else(|e| panic!("{term}: {e}"));
                    assert!(filter.matches(&p), "{term} from {} {}: {}", layer.name, f.name, f.value);
                    keys.insert(term.split(' ').next().unwrap_or_default().to_string());
                }
            }
        }
        assert!(keys.len() > 60, "{}", keys.len());
        let nasty = filter_fields::term("HTTP", "User-Agent", "a \"b\" \\ (c) == d").unwrap();
        assert!(Filter::parse(&nasty).is_ok(), "{nasty}");
    }
}
