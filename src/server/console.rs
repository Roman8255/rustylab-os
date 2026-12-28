//! The window app for the browser (WebAssembly). Its files are not in the program: they are
//! installed beside it, and without them the light page stays at `/`. Only the names listed here
//! are ever opened, whatever the request says. They need the password like everything else.

use super::http::respond_file;
use super::Host;
use std::fs::File;
use std::net::TcpStream;

const FOLDER: &str = "usr/share/rustylab/web";

/// (address, content type, file). The large ones are stored compressed only; every browser that
/// runs WebAssembly takes gzip.
const FILES: [(&str, &str, &str); 4] = [
    ("/", "text/html; charset=utf-8", "index.html"),
    ("/console/boot.js", "text/javascript; charset=utf-8", "boot.js"),
    ("/console/app.js", "text/javascript; charset=utf-8", "app.js.gz"),
    ("/console/app.wasm", "application/wasm", "app.wasm.gz"),
];

pub(super) struct Found {
    ctype: &'static str,
    file: File,
    len: u64,
    zipped: bool,
    page: bool,
}

fn open(host: &Host, name: &str) -> Option<(File, u64)> {
    let file = File::open(host.root.join(FOLDER).join(name)).ok()?;
    let about = file.metadata().ok()?;
    (about.is_file() && about.len() > 0).then(|| (file, about.len()))
}

/// The file for an address. The page itself only counts when all the others are there too:
/// a half installed console must not hide the light page.
pub(super) fn file(host: &Host, path: &str) -> Option<Found> {
    // every page has its own address, the file is the same
    let path = if crate::route::is_page(path) { "/" } else { path };
    let (_, ctype, name) = FILES.iter().find(|(address, ..)| *address == path)?;
    let page = path == "/";
    if page && !FILES.iter().all(|(.., name)| open(host, name).is_some()) {
        return None;
    }
    let (file, len) = open(host, name)?;
    Some(Found { ctype, file, len, zipped: name.ends_with(".gz"), page })
}

impl Found {
    /// Always true: it was answered. Only an address with a version may be kept by the browser.
    pub(super) fn send(self, stream: &TcpStream, query: &str) -> bool {
        let versioned = !self.page && query.strip_prefix("v=").is_some_and(|v| !v.is_empty());
        respond_file(stream, self.ctype, self.file, self.len, self.zipped, versioned);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::testkit::*;
    use crate::server::start;
    use serde_json::{json, Value};

    fn install(root: &std::path::Path) {
        let dir = root.join(FOLDER);
        std::fs::create_dir_all(&dir).unwrap();
        for (_, _, name) in FILES {
            std::fs::write(dir.join(name), format!("this is {name}")).unwrap();
        }
        std::fs::write(dir.join("secret.txt"), "not listed").unwrap();
    }

    /// The whole answer as text, headers first.
    fn ask(addr: std::net::SocketAddr, path: &str, password: &str) -> String {
        raw(addr, &format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {}\r\n\r\n", auth(password)))
    }

    #[test]
    fn the_console_is_served_when_it_is_complete() {
        let (addr, sh, _) = up("console", "pw");
        let light = ask(addr, "/", "pw");
        assert!(light.contains("/core.js") && light.contains("script-src 'self';") && light.contains("Cache-Control: no-store\r\n"));
        assert!(ask(addr, "/console/app.wasm", "pw").starts_with("HTTP/1.1 404"));

        install(&sh.host.root);
        let page = ask(addr, "/", "pw");
        assert!(page.ends_with("this is index.html") && page.contains("script-src 'self' 'wasm-unsafe-eval';") && page.contains("Cache-Control: no-store\r\n"), "{page}");
        assert!(!page.contains("'unsafe-eval'"));
        let wasm = ask(addr, "/console/app.wasm?v=1a2b", "pw");
        for want in ["HTTP/1.1 200", "Content-Type: application/wasm\r\n", "Content-Encoding: gzip\r\n", "Content-Length: 19\r\n", "Cache-Control: private, max-age=31536000, immutable\r\n", "nosniff", "this is app.wasm.gz"] {
            assert!(wasm.contains(want), "{want} in {wasm}");
        }
        assert_eq!(wasm.matches("Cache-Control").count(), 1);
        for path in ["/console/app.wasm", "/console/app.js?v=", "/?v=1"] {
            assert!(ask(addr, path, "pw").contains("Cache-Control: no-store\r\n"), "{path}");
        }
        // the light page stays within reach, with its own stricter rules
        let light = ask(addr, "/light", "pw");
        assert!(light.contains("/core.js") && !light.contains("wasm-unsafe-eval"));

        // a page's own address, opened directly or reloaded
        for path in ["/clients", "/proxy?tab=flows", "/console", "/settings?tab=dns"] {
            assert!(ask(addr, path, "pw").ends_with("this is index.html"), "{path}");
            assert!(ask(addr, path, "no").starts_with("HTTP/1.1 401"), "{path}");
        }

        // one file missing: the light page again
        std::fs::remove_file(sh.host.root.join(FOLDER).join("app.js.gz")).unwrap();
        assert!(ask(addr, "/", "pw").contains("/core.js"));
    }

    #[test]
    fn only_listed_files_and_only_with_the_password() {
        let (addr, sh, _) = up("console-names", "pw");
        install(&sh.host.root);
        for (path, ..) in FILES {
            assert!(ask(addr, path, "no").starts_with("HTTP/1.1 401"), "{path}");
        }
        assert!(ask(addr, "/api/snapshot", "no").starts_with("HTTP/1.1 401"));
        for path in ["/console/secret.txt", "/console/", "/console/app.wasm.gz", "/console/../../../../etc/openwrt_release", "/console/%2e%2e/web/secret.txt", "/index.html"] {
            assert!(ask(addr, path, "pw").starts_with("HTTP/1.1 404"), "{path}");
        }
        assert!(raw(addr, &format!("POST /console/app.wasm HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {}\r\nContent-Length: 0\r\n\r\n", auth("pw"))).starts_with("HTTP/1.1 404"));
    }

    /// A file larger than any buffer on the way arrives whole.
    #[test]
    fn a_large_file_arrives_whole() {
        let (addr, sh, _) = up("console-large", "pw");
        install(&sh.host.root);
        let data: Vec<u8> = (0..6_000_000u32).map(|i| b'a' + (i % 23) as u8).collect();
        std::fs::write(sh.host.root.join(FOLDER).join("app.wasm.gz"), &data).unwrap();
        let answer = ask(addr, "/console/app.wasm?v=1", "pw");
        assert!(answer.split_once("\r\n\r\n").unwrap().1.as_bytes() == data);
    }

    #[test]
    fn the_snapshot_has_what_the_window_app_needs() {
        let (addr, sh, _) = up("snapshot", "pw");
        let v = get_json(addr, "/api/snapshot");
        assert_eq!((&v["rx_bytes"], &v["tx_bytes"], &v["offload"]), (&json!(1000), &json!(500), &json!(true)));
        let s = crate::webapp::api::snapshot(&v).unwrap();
        assert_eq!((s.hostname.as_str(), s.model.as_str(), s.release.as_str()), ("mockbox", "Test Router", "OpenWrt 23.05.5 r24106"));
        assert_eq!((s.uptime_s, s.load1, s.mem_total, s.mem_free, s.temp_c), (3650, 0.42, 1_024_000, 409_600, Some(48.0)));
        assert_eq!((s.rx_bytes, s.tx_bytes, s.wan_ip.as_deref(), s.offload), (Some(1000), Some(500), Some("203.0.113.9"), Some(true)));
        assert_eq!(s.lan6, ["2001:db8:1:10::".parse::<std::net::Ipv6Addr>().unwrap()]);
        assert_eq!(s.leases.unwrap()[0].hostname, "studio-mac");
        assert_eq!(s.paused.unwrap(), ["02:4C:AB:00:00:0A"]);
        assert_eq!(s.containers.unwrap()[0].name, "web");

        // the counters are those of this moment, not of the last sample
        let dev = |rx: u32| format!("  eth0: {rx} 10 0 0 0 0 0 0 500 5 0 0 0 0 0 0\n");
        std::thread::sleep(std::time::Duration::from_millis(5));
        let mut before = 0;
        for rx in [2000, 3000, 4000] {
            std::fs::write(sh.host.root.join("proc/net/dev"), dev(rx)).unwrap();
            let v = get_json(addr, "/api/snapshot");
            assert_eq!(v["rx_bytes"], rx);
            let now = v["taken_ms"].as_u64().unwrap();
            assert!(now > before, "the clock goes on");
            before = now;
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::fs::remove_file(sh.host.root.join("proc/net/dev")).unwrap();
        assert_eq!(get_json(addr, "/api/snapshot")["rx_bytes"], Value::Null);
    }

    #[test]
    fn the_snapshot_has_the_connection_table_unless_told_otherwise() {
        let (addr, sh, _) = up("snapshot-table", "pw");
        let read = |path: &str| crate::webapp::api::snapshot(&get_json(addr, path)).unwrap();
        let file = sh.host.root.join("proc/net/nf_conntrack");
        let line = "ipv4 2 tcp 6 100 ESTABLISHED src=192.0.2.10 dst=203.0.113.5 sport=50000 dport=443 use=1\n";
        // too large, and a part of a table would give wrong sums
        std::fs::write(&file, line.repeat((1 << 20) / line.len() + 1)).unwrap();
        let s = read("/api/snapshot");
        assert_eq!((s.conntrack, s.conntrack_asked), (None, true));
        // not asked for is not the same as not readable
        assert!(!read("/api/snapshot?conntrack=0").conntrack_asked);
        let (addr, sh, _) = up("snapshot-table-small", "pw");
        std::fs::write(sh.host.root.join("proc/net/nf_conntrack"), line).unwrap();
        assert_eq!(crate::webapp::api::snapshot(&get_json(addr, "/api/snapshot")).unwrap().conntrack.as_deref(), Some(line));
    }

    #[test]
    fn a_bare_machine_says_unknown_not_zero() {
        let mut h = host("bare", Box::new(crate::server::SysRunner), Default::default());
        h.root = "/nonexistent/rustylab".into();
        let (addr, _) = start(h, "pw".into(), "127.0.0.1:0").unwrap();
        let v = get_json(addr, "/api/snapshot");
        for key in ["release", "uptime_s", "load1", "mem_total", "mem_free", "temp_c", "leases", "rx_bytes", "tx_bytes"] {
            assert!(v[key].is_null(), "{key}: {v}");
        }
    }

    /// The page and the start script name exactly the addresses that are served.
    #[test]
    fn the_page_asks_for_what_is_served() {
        let html = include_str!("../webapp/index.html");
        let boot = include_str!("../webapp/boot.js");
        assert!(html.contains("src=\"/console/boot.js?v=VERSION\""), "scripts/build-web.sh fills in the version");
        assert!(boot.contains("\"./app.js\"") && boot.contains("\"./app.wasm\""));
        assert!(html.contains("href=\"/light\"") && boot.contains("\"/light\""));
        assert!(!html.contains("<script>") && !html.contains("onclick="), "the security policy blocks them");
        for text in [html, boot] {
            assert!(!text.replace("http://www.w3.org/2000/svg", "").contains("http"), "names another server");
        }
    }
}
