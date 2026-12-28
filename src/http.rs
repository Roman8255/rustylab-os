//! Small HTTP client for routers, the agent and the speed test, on top of `ureq`.
//! An answer of 400 and more is an error that still carries its body: many routers explain
//! themselves there. Nothing is read without a limit chosen by the caller. No window code.

use serde_json::Value;
use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use ureq::unversioned::{resolver, transport};

/// Longest answer that `into_json` and `into_string` take.
const MAX_TEXT: u64 = 10 << 20;

pub enum Error {
    /// The other side answered, but with 400 or more.
    Status(u16, Response),
    /// No usable answer.
    Transport(ureq::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Status(code, _) => write!(f, "HTTP {code}"),
            Error::Transport(e) => write!(f, "{e}"),
        }
    }
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self}")
    }
}

pub struct Response(Box<ureq::http::Response<ureq::Body>>);

impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HTTP {}", self.status())
    }
}

impl Response {
    pub fn status(&self) -> u16 {
        self.0.status().as_u16()
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.0.headers().get(name)?.to_str().ok()
    }
    pub fn all(&self, name: &str) -> Vec<&str> {
        self.0.headers().get_all(name).iter().filter_map(|v| v.to_str().ok()).collect()
    }
    /// The body without a limit; the caller sets one with `take`.
    pub fn into_reader(self) -> impl Read + Send + 'static {
        self.0.into_body().into_reader()
    }
    pub fn into_string(self) -> std::io::Result<String> {
        let mut bytes = Vec::new();
        self.into_reader().take(MAX_TEXT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_TEXT {
            return Err(std::io::Error::other("the answer is too long"));
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
    pub fn into_json(self) -> std::io::Result<Value> {
        Ok(serde_json::from_str(&self.into_string()?)?)
    }
}

/// Settings of an [`Agent`]. Without a limit a silent server is waited for without end.
pub struct AgentBuilder {
    config: ureq::config::ConfigBuilder<ureq::typestate::AgentScope>,
    only: Option<Vec<IpAddr>>,
}

/// Sends every request to these addresses, whatever host its URL names.
#[derive(Debug)]
struct Only(Vec<IpAddr>);

impl resolver::Resolver for Only {
    fn resolve(&self, uri: &ureq::http::Uri, _: &ureq::config::Config, _: transport::NextTimeout) -> Result<resolver::ResolvedSocketAddrs, ureq::Error> {
        let mut found = self.empty();
        // the list takes 16 addresses at most
        self.0.iter().take(16).for_each(|ip| found.push(SocketAddr::new(*ip, uri.port_u16().unwrap_or(80))));
        if found.is_empty() { Err(ureq::Error::HostNotFound) } else { Ok(found) }
    }
}

impl AgentBuilder {
    pub fn new() -> AgentBuilder {
        // answers of 400 and more are sorted out in `send_body`
        // a router's password must not pass a proxy that happens to be set in the environment
        let config = ureq::Agent::config_builder().http_status_as_error(false).proxy(None).max_redirects(5).timeout_connect(Some(Duration::from_secs(30)));
        AgentBuilder { config, only: None }
    }
    /// Longest time for a whole request with its answer.
    pub fn timeout(self, t: Duration) -> Self {
        AgentBuilder { config: self.config.timeout_global(Some(t)), ..self }
    }
    pub fn timeout_connect(self, t: Duration) -> Self {
        AgentBuilder { config: self.config.timeout_connect(Some(t)), ..self }
    }
    /// Longest silence while the answer is read.
    pub fn timeout_read(self, t: Duration) -> Self {
        AgentBuilder { config: self.config.timeout_per_read(Some(t)), ..self }
    }
    /// Longest time without progress while the request is sent.
    pub fn timeout_write(self, t: Duration) -> Self {
        AgentBuilder { config: self.config.timeout_per_write(Some(t)), ..self }
    }
    /// How many redirects are followed; with 0 the redirect itself is the answer.
    pub fn redirects(self, n: u32) -> Self {
        AgentBuilder { config: self.config.max_redirects(n), ..self }
    }
    /// With 0 every request opens a new connection.
    pub fn max_idle_connections(self, n: usize) -> Self {
        AgentBuilder { config: self.config.max_idle_connections(n).max_idle_connections_per_host(n), ..self }
    }
    /// Through this HTTP proxy (`http://user:password@host:port`), only when asked for.
    pub fn proxy(self, url: &str) -> Result<Self, String> {
        // the text may hold a password: it is not repeated
        let proxy = ureq::Proxy::new(url).map_err(|_| "the proxy address is not usable".to_string())?;
        Ok(AgentBuilder { config: self.config.proxy(Some(proxy)), ..self })
    }
    /// Connect only to these addresses, whatever a URL says.
    pub fn only(self, ips: Vec<IpAddr>) -> Self {
        AgentBuilder { only: Some(ips), ..self }
    }
    pub fn build(self) -> Agent {
        let config = self.config.build();
        Agent(match self.only {
            Some(ips) => ureq::Agent::with_parts(config, transport::DefaultConnector::default(), Only(ips)),
            None => config.into(),
        })
    }
}

#[derive(Clone)]
pub struct Agent(ureq::Agent);

impl Agent {
    pub fn get(&self, url: &str) -> Request {
        self.request("GET", url)
    }
    pub fn post(&self, url: &str) -> Request {
        self.request("POST", url)
    }
    pub fn request(&self, method: &str, url: &str) -> Request {
        Request { agent: self.0.clone(), builder: ureq::http::Request::builder().method(method).uri(url) }
    }
}

pub struct Request {
    agent: ureq::Agent,
    builder: ureq::http::request::Builder,
}

impl Request {
    pub fn set(self, name: &str, value: &str) -> Request {
        Request { builder: self.builder.header(name, value), ..self }
    }
    pub fn call(self) -> Result<Response, Error> {
        self.send_body(())
    }
    pub fn send_string(self, body: &str) -> Result<Response, Error> {
        self.or_type("text/plain; charset=utf-8").send_body(body.to_string())
    }
    pub fn send_json(self, body: Value) -> Result<Response, Error> {
        self.or_type("application/json").send_body(body.to_string())
    }
    pub fn send_form(self, form: &[(&str, &str)]) -> Result<Response, Error> {
        let body = form.iter().map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v))).collect::<Vec<_>>().join("&");
        self.or_type("application/x-www-form-urlencoded").send_body(body)
    }
    /// Sends everything `body` gives, in chunks because the length is not known.
    pub fn send(self, body: impl Read + 'static) -> Result<Response, Error> {
        self.send_body(ureq::SendBody::from_owned_reader(body))
    }

    fn or_type(self, value: &str) -> Request {
        if self.builder.headers_ref().is_some_and(|h| h.contains_key("content-type")) { self } else { self.set("Content-Type", value) }
    }
    fn send_body(self, body: impl ureq::AsSendBody) -> Result<Response, Error> {
        let request = self.builder.body(body).map_err(|e| Error::Transport(e.into()))?;
        let response = Response(Box::new(self.agent.run(request).map_err(Error::Transport)?));
        match response.status() {
            code @ 400.. => Err(Error::Status(code, response)),
            _ => Ok(response),
        }
    }
}

fn form_encode(text: &str) -> String {
    text.bytes().fold(String::new(), |mut out, b| {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
        out
    })
}

#[cfg(test)]
pub fn get(url: &str) -> Request {
    AgentBuilder::new().timeout(Duration::from_secs(20)).build().get(url)
}
#[cfg(test)]
pub fn post(url: &str) -> Request {
    AgentBuilder::new().timeout(Duration::from_secs(20)).build().post(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    /// Answers one request with `answer` and gives back what was asked.
    fn once(answer: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        (url, std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
            let (mut got, mut buf) = (Vec::new(), [0; 4096]);
            while let Ok(n @ 1..) = s.read(&mut buf) { got.extend_from_slice(&buf[..n]); }
            s.write_all(answer.as_bytes()).unwrap();
            String::from_utf8(got).unwrap()
        }))
    }

    #[test]
    fn an_error_answer_keeps_its_body() {
        let (url, server) = once("HTTP/1.1 403 Forbidden\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"error\":1}");
        let Err(Error::Status(403, r)) = get(&url).call() else { panic!("expected 403") };
        assert_eq!(r.into_json().unwrap()["error"], 1);
        server.join().unwrap();
    }

    #[test]
    fn a_redirect_is_not_followed_when_told_so() {
        let (url, server) = once("HTTP/1.1 302 Found\r\nLocation: http://192.0.2.1/\r\nSet-Cookie: a=1\r\nSet-Cookie: b=2\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let r = AgentBuilder::new().redirects(0).timeout(Duration::from_secs(5)).build().get(&url).call().unwrap();
        assert_eq!((r.status(), r.header("location"), r.all("set-cookie")), (302, Some("http://192.0.2.1/"), vec!["a=1", "b=2"]));
        server.join().unwrap();
    }

    #[test]
    fn a_form_is_encoded() {
        let (url, server) = once("HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        post(&url).set("Cookie", "x").send_form(&[("user", "admin"), ("pass", "a b&=ž+")]).unwrap();
        let got = server.join().unwrap().to_lowercase();
        assert!(got.contains("content-type: application/x-www-form-urlencoded") && got.contains("cookie: x"), "{got}");
        assert!(got.ends_with("user=admin&pass=a+b%26%3d%c5%be%2b"), "{got}");
    }

    #[test]
    fn a_pinned_agent_goes_only_to_its_own_address() {
        let (url, server) = once("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        let port = url.rsplit(':').next().unwrap();
        let agent = AgentBuilder::new().only(vec!["127.0.0.1".parse().unwrap()]).timeout(Duration::from_secs(5)).build();
        assert_eq!(agent.get(&format!("http://elsewhere.example:{port}/")).call().unwrap().into_string().unwrap(), "ok");
        server.join().unwrap();
    }

    #[test]
    fn silence_ends() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let r = AgentBuilder::new().timeout(Duration::from_millis(300)).build().get(&format!("http://{}", l.local_addr().unwrap())).call();
        assert!(matches!(r, Err(Error::Transport(_))));
    }
}
