//! HTTP requests and responses of a followed plaintext stream.
use super::follow::Conversation;

/// Most requests listed for one connection.
pub const MAX_EXCHANGES: usize = 100;
const MAX_HEAD: usize = 16 * 1024;
const MAX_TEXT: usize = 200;

/// One request and what came back.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Exchange {
    pub method: String,
    pub target: String,
    pub host: String,
    pub status: Option<u16>,
    pub reason: String,
    /// Body length of the response; `None` when it cannot be told.
    pub bytes: Option<u64>,
    /// Request to the start of the response.
    pub time_us: Option<u64>,
}

/// The plaintext bytes of one direction, with the places where bytes are missing.
#[derive(Default)]
struct Side {
    data: Vec<u8>,
    /// (position in `data`, how many bytes are missing there)
    gaps: Vec<(usize, u64)>,
    /// (position in `data`, time)
    times: Vec<(usize, u64)>,
    at: usize,
}

/// Printable ASCII; a longer text ends with an ellipsis.
fn text(b: &[u8]) -> String {
    let mut out: String = b.iter().take(MAX_TEXT).map(|&c| if (0x20..0x7f).contains(&c) { c as char } else { '.' }).collect();
    if b.len() > MAX_TEXT {
        out.push('…');
    }
    out
}

/// The first line and the headers of one message.
struct Head<'a> {
    first: &'a [u8],
    lines: Vec<&'a [u8]>,
}

impl<'a> Head<'a> {
    fn get(&self, name: &str) -> Option<&'a [u8]> {
        self.lines.iter().find_map(|l| {
            let colon = l.iter().position(|&b| b == b':')?;
            let (key, value) = l.split_at(colon);
            key.eq_ignore_ascii_case(name.as_bytes()).then(|| value.get(1..).unwrap_or_default().trim_ascii())
        })
    }
    fn chunked(&self) -> bool {
        self.get("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().ends_with(b"chunked"))
    }
    fn length(&self) -> Option<u64> {
        std::str::from_utf8(self.get("content-length")?).ok()?.parse().ok()
    }
}

impl Side {
    fn time(&self, at: usize) -> Option<u64> {
        self.times.iter().take_while(|t| t.0 <= at).last().map(|t| t.1)
    }

    /// The next gap at or after the reading position.
    fn gap(&self) -> Option<(usize, u64)> {
        self.gaps.iter().copied().find(|g| g.0 >= self.at)
    }

    /// The bytes that follow without a gap.
    fn run(&self) -> &[u8] {
        let end = self.gaps.iter().find(|g| g.0 > self.at).map_or(self.data.len(), |g| g.0);
        self.data.get(self.at..end).unwrap_or_default()
    }

    /// One line without its line break.
    fn line(&mut self) -> Option<std::ops::Range<usize>> {
        let run = self.run();
        let n = run.iter().take(MAX_HEAD).position(|&b| b == b'\n')?;
        let end = if run.get(..n).is_some_and(|l| l.ends_with(b"\r")) { n - 1 } else { n };
        let range = self.at..self.at + end;
        self.at += n + 1;
        Some(range)
    }

    /// Reads a whole message head; `None` when it is not all there.
    fn head(&mut self) -> Option<(usize, Vec<std::ops::Range<usize>>)> {
        let start = self.at;
        let mut lines = Vec::new();
        loop {
            let l = self.line()?;
            if l.is_empty() {
                return Some((start, lines));
            }
            if lines.len() >= 100 || self.at - start > MAX_HEAD {
                return None;
            }
            lines.push(l);
        }
    }

    fn view(&self, lines: &[std::ops::Range<usize>]) -> Head<'_> {
        let mut all = lines.iter().map(|r| self.data.get(r.clone()).unwrap_or_default());
        Head { first: all.next().unwrap_or_default(), lines: all.collect() }
    }

    /// Moves `n` stream bytes on; missing ones count. `false` if the stream ends first.
    fn skip(&mut self, mut n: u64) -> bool {
        while n > 0 {
            match self.gap() {
                Some((pos, missing)) if ((pos - self.at) as u64) < n => {
                    n = (n - (pos - self.at) as u64).saturating_sub(missing);
                    self.at = pos;
                    self.gaps.retain(|g| g.0 != pos);
                }
                _ => {
                    let left = (self.data.len().saturating_sub(self.at)) as u64;
                    self.at += usize::try_from(n.min(left)).unwrap_or(0);
                    return n <= left;
                }
            }
        }
        true
    }

    /// Length of a chunked body, which is left behind.
    fn chunked(&mut self) -> Option<u64> {
        let mut total = 0u64;
        loop {
            let line = self.line()?;
            let line = self.data.get(line)?;
            let digits = line.split(|&b| b == b';').next()?.trim_ascii();
            let size = u64::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?;
            if size == 0 {
                // trailers end with an empty line
                while !self.line()?.is_empty() {}
                return Some(total);
            }
            total = total.checked_add(size)?;
            if !self.skip(size) || !self.line()?.is_empty() {
                return None;
            }
        }
    }
}

fn sides(c: &Conversation) -> [Side; 2] {
    let mut sides = [Side::default(), Side::default()];
    for chunk in c.chunks.iter().filter(|x| !x.tls) {
        let [a, b] = &mut sides;
        let s = if chunk.client { a } else { b };
        if chunk.gap > 0 {
            s.gaps.push((s.data.len(), chunk.gap));
        }
        s.times.push((s.data.len(), chunk.ts_us));
        s.data.extend_from_slice(&chunk.data);
    }
    sides
}

/// The requests of the stream, each with its response. Nothing for a stream whose start
/// is missing: requests and responses could not be paired.
pub fn exchanges(c: &Conversation) -> Vec<Exchange> {
    if c.start_missing {
        return Vec::new();
    }
    let [mut up, mut down] = sides(c);
    let mut out: Vec<(Exchange, Option<u64>)> = Vec::new();
    while out.len() < MAX_EXCHANGES {
        let Some((start, lines)) = up.head() else { break };
        let head = up.view(&lines);
        let mut words = head.first.split(|&b| b == b' ');
        let (Some(method), Some(target), Some(version)) = (words.next(), words.next(), words.next()) else { break };
        if !version.starts_with(b"HTTP/1.") || method.is_empty() || !method.iter().all(u8::is_ascii_uppercase) {
            break;
        }
        let exchange = Exchange { method: text(method), target: text(target), host: text(head.get("host").unwrap_or_default()), ..Exchange::default() };
        let (chunked, length) = (head.chunked(), head.length());
        out.push((exchange, up.time(start)));
        let done = if chunked { up.chunked().is_some() } else { up.skip(length.unwrap_or(0)) };
        if !done {
            break;
        }
    }

    for (x, asked) in &mut out {
        // interim answers come before the real one
        let (start, lines, status) = loop {
            let Some((start, lines)) = down.head() else { return finish(out) };
            let first = down.view(&lines).first;
            let status = first
                .strip_prefix(b"HTTP/1.")
                .and_then(|r| r.get(2..5))
                .and_then(|s| std::str::from_utf8(s).ok())
                .and_then(|s| s.parse::<u16>().ok());
            match status {
                Some(100 | 102 | 103) => continue,
                Some(s) => break (start, lines, s),
                None => return finish(out),
            }
        };
        let head = down.view(&lines);
        x.status = Some(status);
        x.reason = text(head.first.get(13..).unwrap_or_default());
        let (chunked, length) = (head.chunked(), head.length());
        x.time_us = down.time(start).zip(*asked).and_then(|(a, b)| a.checked_sub(b));
        // after these the connection no longer carries HTTP
        if status == 101 || (x.method == "CONNECT" && (200..300).contains(&status)) {
            break;
        }
        let done = if x.method == "HEAD" || status == 204 || status == 304 {
            x.bytes = Some(0);
            true
        } else if chunked {
            x.bytes = down.chunked();
            x.bytes.is_some()
        } else if let Some(n) = length {
            x.bytes = Some(n);
            down.skip(n)
        } else {
            // the body runs until the server closes
            let whole = c.finished[1] && !c.cut && c.missing_end[1] == 0;
            let gaps: u64 = down.gaps.iter().filter(|g| g.0 >= down.at).map(|g| g.1).sum();
            x.bytes = whole.then(|| (down.data.len().saturating_sub(down.at)) as u64 + gaps);
            false
        };
        if !done {
            break;
        }
    }
    finish(out)
}

fn finish(out: Vec<(Exchange, Option<u64>)>) -> Vec<Exchange> {
    out.into_iter().map(|x| x.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traffic::follow::tests::{Talk, PSH};
    use crate::traffic::streams::{ACK, FIN};

    #[test]
    fn requests_are_paired_over_keep_alive_chunked_head_and_interim() {
        let mut t = Talk::new(80);
        t.open();
        t.send(true, PSH, b"GET /a HTTP/1.1\r\nHost: one.example.org\r\n\r\nHEAD /b HTTP/1.1\r\n\r\n");
        t.send(false, PSH, b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhelloHTTP/1.1 200 OK\r\nContent-Length: 999\r\n\r\n");
        t.send(true, PSH, b"POST /c HTTP/1.1\r\nContent-Length: 3\r\n\r\nabc");
        t.send(false, PSH, b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 201 Created\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nwxyz\r\n0\r\n\r\n");
        t.send(true, PSH, b"GET /d HTTP/1.1\r\n\r\n");
        t.send(false, PSH, b"HTTP/1.1 404 Not Found\r\n\r\ngone");
        t.send(false, FIN | ACK, &[]);
        let x = exchanges(&t.follow());
        let got: Vec<_> = x.iter().map(|x| (x.method.as_str(), x.target.as_str(), x.status, x.bytes)).collect();
        assert_eq!(got, [("GET", "/a", Some(200), Some(5)), ("HEAD", "/b", Some(200), Some(0)), ("POST", "/c", Some(201), Some(4)), ("GET", "/d", Some(404), Some(4))]);
        assert_eq!((x[0].host.as_str(), x[0].reason.as_str(), x[0].time_us), ("one.example.org", "OK", Some(1000)));
    }

    #[test]
    fn unanswered_unknown_and_broken() {
        let mut t = Talk::new(80);
        t.open();
        t.send(true, PSH, b"GET /a HTTP/1.1\r\n\r\nGET /b HTTP/1.1\r\n\r\n");
        t.send(false, PSH, b"HTTP/1.1 200 OK\r\n\r\nstill coming");
        let x = exchanges(&t.follow());
        // the body has no length and the server has not closed
        assert_eq!((x[0].status, x[0].bytes), (Some(200), None));
        assert_eq!((x[1].status, x[1].bytes, x[1].time_us), (None, None, None));
        // a gap inside a body of known length is stepped over
        let mut t = Talk::new(80);
        t.open();
        t.send(true, PSH, b"GET /a HTTP/1.1\r\n\r\nGET /b HTTP/1.1\r\n\r\n");
        t.send(false, PSH, b"HTTP/1.1 200 OK\r\nContent-Length: 30\r\n\r\n0123456789");
        t.seq[1] = t.seq[1].wrapping_add(15);
        t.send(false, PSH, b"01234HTTP/1.1 204 No Content\r\n\r\n");
        t.send(true, ACK, &[]);
        let x = exchanges(&t.follow());
        assert_eq!((x[0].bytes, x[1].status), (Some(30), Some(204)));
        // a very long target says that it was cut
        let mut t = Talk::new(80);
        t.open();
        t.send(true, PSH, format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(300)).as_bytes());
        let x = exchanges(&t.follow());
        assert_eq!((x[0].target.chars().count(), x[0].target.ends_with('…')), (MAX_TEXT + 1, true));
        // without the start there is nothing to pair
        let mut t = Talk::new(80);
        t.send(true, PSH, b"GET /a HTTP/1.1\r\n\r\n");
        assert!(exchanges(&t.follow()).is_empty());
    }
}
