//!
//! Which folders are shared stands in `/etc/rustylab/drives`, one `Name=/mnt/disk/folder` per
//! line. Without that file there is nothing to browse. Nothing outside these folders can be
//! reached: paths hold no `..`, no link is followed (`dirfd.rs`), and files with passwords and
//! keys are neither shown nor touched.
//!
//! * `GET /api/files/roots`, `/api/files/list?root&path&hidden=1`, `/api/files/text?root&path`
//! * `GET|HEAD /api/files/raw?root&path` (`Range`), `POST /api/files/upload?root&path&name`
//!   with the file as `application/octet-stream`
//! * `POST /api/files/mkdir` `{root, dir, name}`, `rename` `{root, dir, items: [{from, to}]}`,
//!   `move` `{root, dir, to, names}`, `delete` `{root, dir, names, token}` (op `drive-delete`)

use super::dirfd::{space, Dir, Kind};
use super::safety::confirmed;
use super::Answer;
use crate::server::http::{parse_query, respond, respond_download, Reply};
use crate::server::{Host, Shared};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, TryLockError};

const CONFIG: &str = "/etc/rustylab/drives";
const MAX_ROOTS: usize = 16;
const MAX_LIST: usize = 5000;
const MAX_NAMES: usize = 500;
const MAX_DEPTH: usize = 100;
const MAX_TEXT: u64 = 64 << 10;
/// Left free on a disk after an upload.
const SPARE: u64 = 32 << 20;
/// Names of our own unfinished work.
const TEMP: &str = ".rustylab_";
/// Folders of the system, which are never shared whatever the file says.
const SYSTEM: [&str; 15] = ["bin", "boot", "dev", "etc", "lib", "overlay", "proc", "rom", "root", "run", "sbin", "sys", "usr", "var", "www"];

/// One change of files at a time.
#[derive(Default)]
pub(super) struct State {
    writing: Mutex<()>,
}

pub(super) type Fail = (u16, String);

fn fail<T>(code: u16, why: &str) -> Result<T, Fail> {
    Err((code, why.into()))
}

fn io(e: std::io::Error) -> Fail {
    let (code, why) = match e.kind() {
        ErrorKind::NotFound => (404, "not found"),
        ErrorKind::AlreadyExists => (409, "a file or folder with this name is already there"),
        ErrorKind::PermissionDenied => (403, "the agent may not do this"),
        ErrorKind::ReadOnlyFilesystem => (403, "the disk is read-only"),
        ErrorKind::StorageFull => (409, "the disk is full"),
        ErrorKind::DirectoryNotEmpty => (409, "the folder is not empty"),
        // ELOOP and ENOTDIR: a link where a folder should be
        _ if matches!(e.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => (403, "links are not followed"),
        _ => (500, "the disk did not do it"),
    };
    (code, why.into())
}

#[derive(Debug, PartialEq)]
pub(super) struct Mount {
    pub device: String,
    pub point: String,
    pub fstype: String,
}

/// `/proc/mounts`; spaces and the like are written there as `\040`.
pub(super) fn parse_mounts(text: &str) -> Vec<Mount> {
    let plain = |s: &str| {
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find('\\') {
            out.push_str(rest.get(..i).unwrap_or_default());
            let code = rest.get(i + 1..i + 4).and_then(|c| u8::from_str_radix(c, 8).ok());
            out.push(code.map_or('\\', |c| c as char));
            rest = rest.get(i + if code.is_some() { 4 } else { 1 }..).unwrap_or_default();
        }
        out + rest
    };
    text.lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            Some(Mount { device: plain(w.next()?), point: plain(w.next()?), fstype: w.next()?.to_string() })
        })
        .collect()
}

pub(super) fn mounts(h: &Host) -> Vec<Mount> {
    parse_mounts(&h.read("/proc/mounts").unwrap_or_default())
}

/// The mount a path is on, the deepest one; `/` does not count.
pub(super) fn mount_of<'a>(list: &'a [Mount], path: &Path) -> Option<&'a Mount> {
    list.iter().filter(|m| m.point != "/" && path.starts_with(&m.point)).max_by_key(|m| m.point.len())
}

#[derive(Clone)]
pub(super) struct Root {
    pub name: String,
    /// As it is on the router, with links resolved.
    pub path: PathBuf,
    /// The same below the agent's root folder.
    pub real: PathBuf,
}

fn allowed(path: &Path) -> bool {
    let first = path.components().nth(1).and_then(|c| c.as_os_str().to_str());
    path.is_absolute() && first.is_some_and(|f| !SYSTEM.contains(&f) && f != "..") && !path.components().any(|c| c.as_os_str() == "..")
}

/// The shared folders that are there.
pub(super) fn roots(h: &Host) -> Vec<Root> {
    let Ok(base) = h.root.canonicalize() else { return Vec::new() };
    let mut out: Vec<Root> = Vec::new();
    for line in h.read(CONFIG).unwrap_or_default().lines() {
        let Some((name, path)) = line.trim().split_once('=') else { continue };
        let (name, path) = (name.trim(), PathBuf::from(path.trim()));
        let fine = !name.is_empty() && name.len() <= 32 && name.chars().all(|c| c.is_alphanumeric() || " _.-".contains(c));
        if !fine || !allowed(&path) || out.len() == MAX_ROOTS || out.iter().any(|r| r.name == name) || line.trim().starts_with('#') {
            continue;
        }
        let Ok(real) = h.root.join(path.strip_prefix("/").unwrap_or(&path)).canonicalize() else { continue };
        // a link must not lead into the system either
        let Ok(inside) = real.strip_prefix(&base) else { continue };
        let path = Path::new("/").join(inside);
        if allowed(&path) && real.is_dir() {
            out.push(Root { name: name.into(), path, real });
        }
    }
    out
}

/// Names that hold passwords, keys or databases: not shown and not touched.
pub(super) fn protected(name: &str) -> bool {
    let s = name.to_ascii_lowercase();
    matches!(
        s.as_str(),
        ".storage" | "auth.json" | "api-tokens.json" | "host-services.json" | "config.json" | "caddyfile" | "site.json" | "aliases.json" | "notify.json" | ".env" | "authorized_keys" | "known_hosts" | ".rustylab"
    ) || s.starts_with(".env.")
        || ["id_rsa", "id_ed25519", "id_ecdsa"].iter().any(|p| s.starts_with(p))
        || [".env", ".db", ".db-wal", ".db-shm", ".sqlite", ".sqlite3", ".pem", ".key", ".p12", ".pfx"].iter().any(|e| s.ends_with(e))
}

/// The parts of a path inside a shared folder.
pub(super) fn parts(path: &str) -> Result<Vec<&str>, Fail> {
    let list: Vec<&str> = path.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    if path.contains('\0') || list.contains(&"..") || list.len() > MAX_DEPTH {
        return fail(403, "this path is not allowed");
    }
    if list.iter().any(|p| protected(p)) {
        return fail(404, "not found");
    }
    Ok(list)
}

/// A folder of a shared folder, held open.
pub(super) struct Place {
    pub root: Root,
    pub parts: Vec<String>,
    pub dir: Dir,
    mounts: Vec<Mount>,
}

impl Place {
    pub fn path(&self) -> PathBuf {
        self.parts.iter().fold(self.root.path.clone(), |p, s| p.join(s))
    }

    fn real(&self) -> PathBuf {
        self.parts.iter().fold(self.root.real.clone(), |p, s| p.join(s))
    }

    /// Why nothing may be changed here, if so.
    fn read_only(&self) -> Option<&'static str> {
        match (mount_of(&self.mounts, &self.root.path), mount_of(&self.mounts, &self.path())) {
            // without its disk the folder lies on the router's own flash
            (None, _) => Some("the disk of this folder is not there, nothing is written"),
            (Some(a), Some(b)) if a != b => Some("another disk is mounted in this folder"),
            _ => None,
        }
    }

    fn fstype(&self) -> &str {
        mount_of(&self.mounts, &self.path()).map_or("", |m| m.fstype.as_str())
    }

    /// File systems of Windows do not tell small and capital letters apart and refuse some.
    fn windows(&self) -> bool {
        ["exfat", "vfat", "ntfs", "ntfs3", "fuseblk"].contains(&self.fstype())
    }

    fn key(&self, name: &str) -> String {
        if self.windows() { name.to_lowercase() } else { name.to_string() }
    }

    fn new_name(&self, name: &str) -> Result<(), Fail> {
        let bad = name.is_empty() || name == "." || name == ".." || name.len() > 255 || name.contains(['/', '\\']) || name.chars().any(char::is_control) || name.starts_with(TEMP);
        if bad || protected(name) || (self.windows() && (name.contains([':', '*', '?', '"', '<', '>', '|']) || name.ends_with(['.', ' ']))) {
            return fail(400, "this name is not allowed");
        }
        Ok(())
    }

    /// An entry that is there and may be changed.
    fn entry(&self, name: &str) -> Result<Kind, Fail> {
        if protected(name) || name == "lost+found" {
            return fail(403, "this entry is protected");
        }
        let s = self.dir.stat(OsStr::new(name)).map_err(io)?;
        let full = self.path().join(name);
        if s.kind == Kind::Dir && self.mounts.iter().any(|m| Path::new(&m.point).starts_with(&full)) {
            return fail(403, "a disk is mounted in this folder");
        }
        Ok(s.kind)
    }
}

pub(super) fn open(h: &Host, root: &str, path: &str) -> Result<Place, Fail> {
    let root = roots(h).into_iter().find(|r| r.name == root).ok_or((404, "no such shared folder".to_string()))?;
    let parts: Vec<String> = parts(path)?.into_iter().map(String::from).collect();
    let mut dir = Dir::open(&root.real).map_err(io)?;
    for p in &parts {
        dir = dir.child(OsStr::new(p)).map_err(io)?;
    }
    Ok(Place { root, parts, dir, mounts: mounts(h) })
}

fn writable(h: &Host, root: &str, path: &str) -> Result<Place, Fail> {
    let place = open(h, root, path)?;
    match place.read_only() {
        Some(why) => fail(403, why),
        None => Ok(place),
    }
}

fn lock(sh: &Shared) -> Result<MutexGuard<'_, ()>, Fail> {
    match sh.api.drive.writing.try_lock() {
        Ok(g) => Ok(g),
        Err(TryLockError::Poisoned(p)) => Ok(p.into_inner()),
        Err(TryLockError::WouldBlock) => fail(409, "another file operation is still running"),
    }
}

fn root_list(h: &Host) -> Value {
    let list = roots(h);
    if list.is_empty() {
        return super::unavailable("No shared folders. Add lines like Media=/mnt/disk/media to /etc/rustylab/drives on the router.");
    }
    let mounted = mounts(h);
    let list: Vec<Value> = list
        .iter()
        .map(|r| {
            let disk = mount_of(&mounted, &r.path);
            // without its disk the numbers would be those of the router's flash
            let size = disk.and_then(|_| space(&r.real));
            json!({"name": r.name, "path": r.path.to_string_lossy(), "mounted": disk.is_some(), "fstype": disk.map(|m| m.fstype.clone()), "total": size.map(|s| s.0), "free": size.map(|s| s.1)})
        })
        .collect();
    json!({"available": true, "roots": list})
}

fn hidden(name: &str) -> bool {
    name.starts_with('.') || ["$recycle.bin", "system volume information", "lost+found"].contains(&name.to_lowercase().as_str())
}

fn list(h: &Host, q: &HashMap<String, String>) -> Result<Value, Fail> {
    let word = |k: &str| q.get(k).map_or("", String::as_str);
    let place = open(h, word("root"), word("path"))?;
    let (names, partial) = place.dir.names(MAX_LIST).map_err(io)?;
    let (mut entries, mut left_out) = (Vec::new(), 0);
    for name in names {
        // a name that is not text could not be asked for again
        let Some(name) = name.to_str() else { continue };
        if protected(name) {
            continue;
        }
        if hidden(name) && word("hidden") != "1" {
            left_out += 1;
            continue;
        }
        let Ok(s) = place.dir.stat(OsStr::new(name)) else { continue };
        let kind = match s.kind {
            Kind::File => "file",
            Kind::Dir => "dir",
            Kind::Link => "link",
            Kind::Other => continue,
        };
        entries.push(json!({"name": name, "kind": kind, "size": (s.kind == Kind::File).then_some(s.size), "mtime": s.mtime}));
    }
    Ok(json!({"root": place.root.name, "path": place.parts.join("/"), "readOnly": place.read_only().is_some(), "entries": entries, "hidden": left_out, "partial": partial}))
}

/// The folder of a file and its name in it.
fn file_of(h: &Host, q: &HashMap<String, String>) -> Result<(Place, String), Fail> {
    let word = |k: &str| q.get(k).map_or("", String::as_str);
    let mut list = parts(word("path"))?;
    let name = list.pop().ok_or((400, "no file named".to_string()))?;
    Ok((open(h, word("root"), &list.join("/"))?, name.to_string()))
}

fn text(h: &Host, q: &HashMap<String, String>) -> Result<Value, Fail> {
    let (place, name) = file_of(h, q)?;
    let f = place.dir.open_file(OsStr::new(&name)).map_err(io)?;
    let mut bytes = Vec::new();
    f.take(MAX_TEXT + 1).read_to_end(&mut bytes).map_err(io)?;
    let truncated = bytes.len() as u64 > MAX_TEXT;
    bytes.truncate(MAX_TEXT as usize);
    if bytes.contains(&0) {
        return fail(400, "this is not a text file");
    }
    Ok(json!({"text": String::from_utf8_lossy(&bytes), "truncated": truncated}))
}

pub(super) fn get(sh: &Shared, path: &str, query: &str) -> Option<Answer> {
    if path == "/api/files/roots" {
        return Some(Ok(Reply::json(root_list(&sh.host))));
    }
    let read = match path {
        "/api/files/list" => list,
        "/api/files/text" => text,
        _ => return None,
    };
    let q = parse_query(query).unwrap_or_default();
    Some(read(&sh.host, &q).map(Reply::json))
}

pub(in crate::server) fn download(sh: &Shared, stream: &TcpStream, query: &str, range: Option<&str>, head_only: bool) {
    let q = parse_query(query).unwrap_or_default();
    let opened = file_of(&sh.host, &q).and_then(|(place, name)| {
        let f = place.dir.open_file(OsStr::new(&name)).map_err(io)?;
        let len = f.metadata().map_err(io)?.len();
        Ok((f, len, name))
    });
    match opened {
        Ok((f, len, name)) => respond_download(stream, f, len, &name, range, head_only),
        Err((code, e)) => respond(stream, code, "application/json", json!({"error": e}).to_string().as_bytes(), ""),
    }
}

/// An unfinished upload, removed unless it got its real name.
struct Temp<'a>(&'a Dir, OsString, bool);

impl Drop for Temp<'_> {
    fn drop(&mut self) {
        if !self.2 {
            let _ = self.0.unlink(&self.1, false);
        }
    }
}

fn temp_name(what: &str) -> Result<OsString, Fail> {
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).map_err(|_| (500, "no random numbers".to_string()))?;
    Ok(format!("{TEMP}{what}_{:016x}", u64::from_ne_bytes(b)).into())
}

pub(in crate::server) fn upload(sh: &Shared, query: &str, data: &mut dyn Read, len: u64) -> Result<(), Fail> {
    let q = parse_query(query).unwrap_or_default();
    let word = |k: &str| q.get(k).map_or("", String::as_str);
    let _one = lock(sh)?;
    let place = writable(&sh.host, word("root"), word("path"))?;
    let name = word("name");
    place.new_name(name)?;
    // asked before a long upload, the rename decides for good
    if place.dir.stat(OsStr::new(name)).is_ok() {
        return fail(409, "a file or folder with this name is already there");
    }
    if space(&place.real()).is_some_and(|(_, free)| len.saturating_add(SPARE) > free) {
        return fail(413, "the disk is too full for this file");
    }
    let mut temp = Temp(&place.dir, temp_name("up")?, false);
    let mut f = place.dir.create(&temp.1).map_err(io)?;
    let mut chunk = vec![0u8; 64 << 10];
    let mut got = 0u64;
    loop {
        match data.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                f.write_all(chunk.get(..n).unwrap_or_default()).map_err(io)?;
                got += n as u64;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    if got != len {
        return fail(400, "the upload broke off");
    }
    f.sync_all().map_err(io)?;
    place.dir.rename_new(&temp.1, &place.dir, OsStr::new(name)).map_err(io)?;
    temp.2 = true;
    Ok(())
}

fn names_of(body: &Value) -> Result<Vec<&str>, Fail> {
    let list = body["names"].as_array().filter(|l| !l.is_empty() && l.len() <= MAX_NAMES).ok_or((400, "bad list of names".to_string()))?;
    let mut names: Vec<&str> = list.iter().map(|n| n.as_str().ok_or((400, "bad list of names".to_string()))).collect::<Result<_, _>>()?;
    names.sort_unstable();
    names.dedup();
    Ok(names)
}

fn mkdir(h: &Host, body: &Value) -> Result<(), Fail> {
    let word = |k: &str| body[k].as_str().unwrap_or("");
    let place = writable(h, word("root"), word("dir"))?;
    place.new_name(word("name"))?;
    place.dir.mkdir(OsStr::new(word("name"))).map_err(io)
}

/// Two steps through names of our own, so that names can be swapped and only the case changed.
/// Whatever goes wrong, the old names come back.
fn rename(h: &Host, body: &Value) -> Result<(), Fail> {
    let word = |k: &str| body[k].as_str().unwrap_or("");
    let place = writable(h, word("root"), word("dir"))?;
    let items = body["items"].as_array().filter(|l| !l.is_empty() && l.len() <= MAX_NAMES).ok_or((400, "bad list of names".to_string()))?;
    let mut moves: Vec<(&str, &str)> = Vec::new();
    for i in items {
        let (from, to) = (i["from"].as_str().unwrap_or(""), i["to"].as_str().unwrap_or(""));
        if from == to {
            continue;
        }
        place.entry(from)?;
        place.new_name(to)?;
        if moves.iter().any(|(f, t)| place.key(f) == place.key(from) || place.key(t) == place.key(to)) {
            return fail(409, "two of the names are the same");
        }
        moves.push((from, to));
    }
    let (there, _) = place.dir.names(usize::MAX).map_err(io)?;
    for (_, to) in &moves {
        let taken = there.iter().filter_map(|n| n.to_str()).any(|n| place.key(n) == place.key(to) && !moves.iter().any(|(f, _)| place.key(f) == place.key(n)));
        if taken {
            return fail(409, "a file or folder with this name is already there");
        }
    }
    let temps: Vec<OsString> = moves.iter().map(|_| temp_name("mv")).collect::<Result<_, _>>()?;
    let dir = &place.dir;
    let step = |a: &OsStr, b: &OsStr| dir.rename_new(a, dir, b);
    let mut done: Vec<(OsString, OsString)> = Vec::new();
    let first = moves.iter().zip(&temps).map(|((from, _), t)| (OsString::from(from), t.clone()));
    let second = moves.iter().zip(&temps).map(|((_, to), t)| (t.clone(), OsString::from(to)));
    for (a, b) in first.chain(second) {
        if let Err(e) = step(&a, &b) {
            let back = done.iter().rev().filter(|(a, b)| step(b, a).is_err()).count();
            return if back == 0 { Err(io(e)) } else { fail(500, "renaming stopped half way, look at the folder") };
        }
        done.push((a, b));
    }
    Ok(())
}

fn move_to(h: &Host, body: &Value) -> Result<(), Fail> {
    let word = |k: &str| body[k].as_str().unwrap_or("");
    let from = writable(h, word("root"), word("dir"))?;
    let to = writable(h, word("root"), word("to"))?;
    let names = names_of(body)?;
    if from.parts == to.parts {
        return Ok(());
    }
    for name in &names {
        from.entry(name)?;
        to.new_name(name)?;
        if to.path().starts_with(from.path().join(name)) {
            return fail(400, "a folder cannot be moved into itself");
        }
        if to.dir.stat(OsStr::new(name)).is_ok() {
            return fail(409, "a file or folder with this name is already there");
        }
    }
    for (i, name) in names.iter().enumerate() {
        if let Err(e) = from.dir.rename_new(OsStr::new(name), &to.dir, OsStr::new(name)) {
            let back = names.iter().take(i).rev().filter(|n| to.dir.rename_new(OsStr::new(n), &from.dir, OsStr::new(n)).is_err()).count();
            return if back == 0 { Err(io(e)) } else { fail(500, "moving stopped half way, look at both folders") };
        }
    }
    Ok(())
}

/// Removes a folder's contents without following anything out of it.
fn remove(dir: &Dir, name: &OsStr, dev: u64, depth: usize) -> Result<(), Fail> {
    let s = dir.stat(name).map_err(io)?;
    if s.kind != Kind::Dir {
        return dir.unlink(name, false).map_err(io);
    }
    if s.dev != dev || depth > MAX_DEPTH {
        return fail(403, "a disk is mounted in this folder, or it is too deep");
    }
    let child = dir.child(name).map_err(io)?;
    for n in child.names(usize::MAX).map_err(io)?.0 {
        remove(&child, &n, dev, depth + 1)?;
    }
    dir.unlink(name, true).map_err(io)
}

fn delete(sh: &Shared, body: &Value, from: IpAddr) -> Result<(), Fail> {
    let word = |k: &str| body[k].as_str().unwrap_or("");
    let place = writable(&sh.host, word("root"), word("dir"))?;
    let names = names_of(body)?;
    // all of them are looked at before the first is removed
    let mut found = Vec::new();
    for name in &names {
        place.entry(name)?;
        found.push((OsStr::new(name), place.dir.stat(OsStr::new(name)).map_err(io)?.dev));
    }
    let dev = place.dir.dev().map_err(io)?;
    if found.iter().any(|f| f.1 != dev) {
        return fail(403, "a disk is mounted in this folder");
    }
    let target = crate::route::delete_target(word("root"), word("dir"), &names);
    confirmed(sh, body, "drive-delete", &target, from).map_err(|e| (403, e))?;
    for (name, dev) in found {
        remove(&place.dir, name, dev, 0)?;
    }
    Ok(())
}

pub(super) fn post(sh: &Shared, path: &str, body: &Value, from: IpAddr) -> Option<Result<(), String>> {
    let what = path.strip_prefix("/api/files/")?;
    if !["mkdir", "rename", "move", "delete"].contains(&what) {
        return None;
    }
    let run = || {
        let _one = lock(sh)?;
        match what {
            "mkdir" => mkdir(&sh.host, body),
            "rename" => rename(&sh.host, body),
            "move" => move_to(&sh.host, body),
            _ => delete(sh, body, from),
        }
    };
    Some(run().map_err(|(_, e)| e))
}
