//! Files to and from the router: beside the drawing, never whole in memory. On a computer they
//! go straight to and from the disk; a browser does both itself.
use crate::i18n::trf;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Percent-encodes a value of a query.
pub fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[derive(Default)]
struct Shared {
    running: usize,
    done: Vec<Result<String, String>>,
}

#[derive(Default)]
pub struct Transfers(Arc<Mutex<Shared>>);

impl Transfers {
    fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What to show while something is on its way.
    pub fn busy(&self) -> Option<String> {
        let n = self.lock().running;
        (n > 0).then(|| trf("Files on the way: {}", &[&n.to_string()]))
    }

    /// The oldest transfer that has ended since the last look.
    pub fn finished(&mut self) -> Option<Result<String, String>> {
        let mut s = self.lock();
        (!s.done.is_empty()).then(|| s.done.remove(0))
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use crate::http;
    use std::time::Duration;

    fn request(url: &str, password: &str, path: &str, post: bool) -> http::Request {
        // no limit for the whole of it, a large file takes long; a redirect could carry the password away
        let agent = http::AgentBuilder::new().timeout_connect(Duration::from_secs(5)).redirects(0).build();
        let url = format!("{}{path}", url.trim().trim_end_matches('/'));
        let request = if post { agent.post(&url) } else { agent.get(&url) };
        if password.is_empty() {
            request
        } else {
            request.set("Authorization", &format!("Basic {}", crate::server::b64_encode(format!("admin:{password}").as_bytes())))
        }
    }

    fn why(e: http::Error) -> String {
        match e {
            http::Error::Status(_, r) => r.into_string().ok().and_then(|b| serde_json::from_str::<serde_json::Value>(&b).ok()).and_then(|v| v["error"].as_str().map(String::from)).unwrap_or_else(|| "the agent refused the file".into()),
            http::Error::Transport(_) => "cannot reach the agent".into(),
        }
    }

    pub(super) fn send(url: &str, password: &str, root: &str, dir: &str, file: &std::path::Path) -> Result<String, String> {
        let name = file.file_name().and_then(|n| n.to_str()).ok_or("this name is not allowed")?;
        let f = std::fs::File::open(file).map_err(|_| "the file cannot be read")?;
        let len = f.metadata().ok().filter(|m| m.is_file()).ok_or("the file cannot be read")?.len();
        let path = format!("/api/files/upload?root={}&path={}&name={}", encode(root), encode(dir), encode(name));
        request(url, password, &path, true).set("Content-Type", "application/octet-stream").set("Content-Length", &len.to_string()).send(f).map_err(why)?;
        Ok(trf("Uploaded {}", &[name]))
    }

    /// Into `folder` under a name that is free there; nothing is written over.
    pub(super) fn fetch(url: &str, password: &str, query: &str, name: &str, folder: &std::path::Path) -> Result<String, String> {
        // the name is the router's: only its last part may decide where it lands
        let name = std::path::Path::new(name).file_name().and_then(|n| n.to_str()).ok_or("this name is not allowed")?;
        let answer = request(url, password, query, false).call().map_err(why)?;
        let length = answer.header("Content-Length").and_then(|l| l.parse::<u64>().ok());
        let (stem, ext) = match name.rfind('.').filter(|i| *i > 0) {
            Some(i) => name.split_at(i),
            None => (name, ""),
        };
        let free = (0..1000).map(|i| folder.join(if i == 0 { name.to_string() } else { format!("{stem} ({i}){ext}") })).find(|p| !p.exists()).ok_or("the file cannot be saved")?;
        let mut part = free.clone().into_os_string();
        part.push(".part");
        let part = PathBuf::from(part);
        let save = || -> std::io::Result<bool> {
            let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(&part)?;
            let got = std::io::copy(&mut answer.into_reader(), &mut out)?;
            Ok(length.is_none_or(|l| l == got))
        };
        let saved = matches!(save(), Ok(true)) && std::fs::rename(&part, &free).is_ok();
        if !saved {
            let _ = std::fs::remove_file(&part);
            return Err("the file cannot be saved".into());
        }
        Ok(trf("Saved as {}", &[&free.to_string_lossy()]))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Transfers {
    fn spawn(&self, work: impl FnOnce() -> Result<String, String> + Send + 'static) {
        let shared = self.0.clone();
        self.lock().running += 1;
        let spawned = std::thread::Builder::new().spawn(move || {
            let result = work();
            let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
            s.running -= 1;
            s.done.push(result);
        });
        if spawned.is_err() {
            let mut s = self.lock();
            s.running -= 1;
            s.done.push(Err(crate::i18n::tr("cannot reach the agent")));
        }
    }

    /// One after the other: the router takes one change at a time.
    pub fn upload(&mut self, url: &str, password: &str, root: &str, dir: &str, files: Vec<PathBuf>) {
        let (url, password, root, dir) = (url.to_string(), password.to_string(), root.to_string(), dir.to_string());
        self.spawn(move || {
            let mut last = Ok(String::new());
            for f in files {
                last = native::send(&url, &password, &root, &dir, &f);
                if last.is_err() {
                    break;
                }
            }
            last
        });
    }

    /// Into the user's Downloads folder, one after the other.
    pub fn download(&mut self, url: &str, password: &str, wanted: Vec<(String, String)>) {
        let (url, password) = (url.to_string(), password.to_string());
        self.spawn(move || {
            let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).ok_or("the file cannot be saved")?;
            let folder = PathBuf::from(home).join("Downloads");
            let _ = std::fs::create_dir_all(&folder);
            let mut last = Ok(String::new());
            for (query, name) in wanted {
                last = native::fetch(&url, &password, &query, &name, &folder);
                if last.is_err() {
                    break;
                }
            }
            last
        });
    }
}

/// A browser has no paths: it downloads by opening the address, see the page.
#[cfg(target_arch = "wasm32")]
impl Transfers {
    pub fn upload(&mut self, _: &str, _: &str, _: &str, _: &str, _: Vec<PathBuf>) {}
    pub fn download(&mut self, _: &str, _: &str, _: Vec<(String, String)>) {}
}

#[cfg(not(target_arch = "wasm32"))]
pub fn pick_and_upload(_: &mut Transfers, _: &str, _: &str) {}

/// The browser's file dialog, then the file as it is to the agent the page came from.
#[cfg(target_arch = "wasm32")]
pub fn pick_and_upload(t: &mut Transfers, root: &str, dir: &str) {
    let shared = t.0.clone();
    let (root, dir) = (encode(root), encode(dir));
    let opened = crate::webapp::files::pick("", move |file| {
        let name = file.name();
        shared.lock().unwrap_or_else(|e| e.into_inner()).running += 1;
        let path = format!("/api/files/upload?root={root}&path={dir}&name={}", encode(&name));
        crate::webapp::files::upload(path, file, move |result| {
            let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
            s.running -= 1;
            s.done.push(result.map(|()| trf("Uploaded {}", &[&name])));
        });
    });
    if let Err(e) = opened {
        t.lock().done.push(Err(e));
    }
}

#[cfg(all(test, not(target_arch = "wasm32"), unix))]
mod tests {
    use super::*;
    use crate::server::testkit::up;

    #[test]
    fn a_file_goes_to_the_router_and_back_without_writing_over() {
        let (addr, sh, _) = up("drive-transfer", "pw");
        let share = sh.host.root.join("mnt/data/share");
        std::fs::create_dir_all(&share).unwrap();
        std::fs::create_dir_all(sh.host.root.join("etc/rustylab")).unwrap();
        std::fs::write(sh.host.root.join("etc/rustylab/drives"), "Data=/mnt/data/share\n").unwrap();
        std::fs::write(sh.host.root.join("proc/mounts"), "/dev/sda1 /mnt/data ext4 rw 0 0\n").unwrap();
        let here = sh.host.root.join("here");
        std::fs::create_dir_all(&here).unwrap();
        std::fs::write(here.join("a b.txt"), "x".repeat(100_000)).unwrap();
        let url = format!("http://{addr}");
        native::send(&url, "pw", "Data", "", &here.join("a b.txt")).unwrap();
        assert!(native::send(&url, "pw", "Data", "", &here.join("a b.txt")).is_err());
        assert!(native::send(&url, "wrong", "Data", "", &here.join("a b.txt")).is_err());
        native::fetch(&url, "pw", "/api/files/raw?root=Data&path=a%20b.txt", "a b.txt", &here).unwrap();
        assert_eq!(std::fs::read(here.join("a b (1).txt")).unwrap().len(), 100_000);
        assert!(!here.join("a b (1).txt.part").exists());
    }
}
