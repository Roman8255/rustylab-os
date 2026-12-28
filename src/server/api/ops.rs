//! Scheduled tasks and configuration restore points.
//!
//! * `GET /api/cron`, `POST /api/cron` `{action: create|toggle|delete, id, schedule, command,
//!   comment, token}` (op `cron.write`, target `create:<schedule> <command>` or `<action>:<id>`);
//! * `GET /api/snapshots`, `GET /api/snapshots/diff?id=&file=`, `POST /api/snapshots`
//!   `{action: "take"}`, `POST /api/snapshots/restore` `{id, file, token}` (op `snapshot.restore`,
//!   target `<id>:<file>`; goes through `server::safety`).
//!
//! Passwords and keys are left out of stored copies; such files cannot be restored from here.

use super::safety::confirmed;
use super::{lock, Answer};
use crate::server::http::{parse_query, Reply};
use crate::server::{safety, Host, Shared};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::Duration;

const CRONTAB: &str = "etc/crontabs/root";
const OFF: &str = "# rustylab-off ";
const CRON_BYTES: u64 = 64 << 10;
/// Lines that keep the router and this program alive.
const PROTECTED: [&str; 5] = ["rustylab", "/etc/init.d/nikki", "acme.sh", "sysupgrade", "dnsmasq-queries"];

const FOLDER: &str = "etc/rustylab/snapshots";
const KEPT: usize = 10;
const FILE_BYTES: u64 = 256 << 10;
/// (name, path, can be restored, holds secrets)
const RESOURCES: [(&str, &str, bool, bool); 6] = [
    ("dhcp", "etc/config/dhcp", true, false),
    ("sqm", "etc/config/sqm", true, false),
    ("firewall", "etc/config/firewall", false, true),
    ("network", "etc/config/network", false, true),
    ("wireless", "etc/config/wireless", false, true),
    ("nikki", "etc/nikki/mixin.yaml", false, true),
];
const HIDDEN: &str = "<hidden>";

static WRITING: Mutex<()> = Mutex::new(());

fn read(host: &Host, path: &str, max: u64) -> Option<String> {
    let mut text = String::new();
    std::fs::File::open(host.root.join(path)).ok()?.take(max + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= max).then_some(text)
}

/// Beside and renamed, readable by root only.
pub(super) fn write_private(host: &Host, path: &str, text: &str) -> std::io::Result<()> {
    let to = host.root.join(path);
    std::fs::create_dir_all(to.parent().ok_or(std::io::ErrorKind::InvalidInput)?)?;
    let beside = host.root.join(format!("{path}.new"));
    let _ = std::fs::remove_file(&beside);
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let mut f = open.open(&beside)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(beside, to)
}

// ---- scheduled tasks

fn field_fine(field: &str, min: u32, max: u32) -> bool {
    let number = |s: &str| s.parse::<u32>().ok().filter(|v| s.bytes().all(|b| b.is_ascii_digit()) && (min..=max).contains(v));
    field.split(',').all(|part| {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => (r, Some(s)),
            None => (part, None),
        };
        if step.is_some_and(|s| !s.parse::<u32>().is_ok_and(|s| s >= 1 && s <= max)) {
            return false;
        }
        match range.split_once('-') {
            _ if range == "*" => true,
            Some((a, b)) => number(a).zip(number(b)).is_some_and(|(a, b)| a < b),
            None => number(range).is_some(),
        }
    })
}

/// Five fields, or `None`.
fn schedule(text: &str) -> Option<String> {
    let fields: Vec<&str> = text.split_whitespace().collect();
    let bounds = [(0, 59), (0, 23), (1, 31), (1, 12), (0, 7)];
    (fields.len() == 5 && fields.iter().zip(bounds).all(|(f, (a, b))| field_fine(f, a, b))).then(|| fields.join(" "))
}

struct Job {
    line: usize,
    id: String,
    schedule: String,
    command: String,
    comment: String,
    enabled: bool,
}

impl Job {
    fn system(&self) -> bool {
        let c = self.command.to_lowercase();
        PROTECTED.iter().any(|p| c.contains(p))
    }
}

fn jobs(lines: &[&str]) -> Vec<Job> {
    let mut out = Vec::new();
    for (line, text) in lines.iter().enumerate() {
        let text = text.trim();
        let (enabled, text) = match text.strip_prefix(OFF) {
            Some(rest) => (false, rest.trim()),
            None => (true, text),
        };
        if text.starts_with('#') {
            continue;
        }
        let mut rest = text;
        let mut fields = Vec::new();
        for _ in 0..5 {
            let Some((f, r)) = rest.trim_start().split_once(char::is_whitespace) else { break };
            fields.push(f);
            rest = r;
        }
        let Some(sched) = schedule(&fields.join(" ")) else { continue };
        let (command, comment) = rest.trim().split_once(" #").map_or((rest.trim(), ""), |(c, n)| (c.trim(), n.trim()));
        if command.is_empty() {
            continue;
        }
        // FNV-1a: tells a line from the one that stood there before
        let id = format!("{line}|{sched}|{command}").bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3));
        out.push(Job { line, id: format!("{id:016x}"), schedule: sched, command: command.into(), comment: comment.into(), enabled });
    }
    out
}

fn cron_list(host: &Host) -> Value {
    let text = match read(host, CRONTAB, CRON_BYTES) {
        Some(t) => t,
        None if !host.root.join(CRONTAB).exists() && host.root.join("etc/crontabs").is_dir() => String::new(),
        None => return super::unavailable("The scheduled tasks cannot be read."),
    };
    let lines: Vec<&str> = text.lines().collect();
    let list: Vec<Value> = jobs(&lines).iter().map(|j| json!({"id": j.id, "schedule": j.schedule, "command": j.command, "comment": j.comment, "enabled": j.enabled, "system": j.system()})).collect();
    json!({"available": true, "jobs": list})
}

fn cron_write(sh: &Shared, body: &Value, from: IpAddr) -> Result<(), String> {
    let word = |k: &str| body[k].as_str().unwrap_or("").trim();
    let (action, id) = (word("action"), word("id"));
    let (command, comment) = (word("command"), word("comment"));
    let target = if action == "create" { format!("create:{} {command}", word("schedule")) } else { format!("{action}:{id}") };
    confirmed(sh, body, "cron.write", &target, from)?;
    let _one = lock(&WRITING);
    let text = match read(&sh.host, CRONTAB, CRON_BYTES) {
        Some(t) => t,
        None if !sh.host.root.join(CRONTAB).exists() => String::new(),
        None => return Err("The scheduled tasks cannot be read.".into()),
    };
    let mut lines: Vec<&str> = text.lines().collect();
    let added;
    match action {
        "create" => {
            let sched = schedule(word("schedule")).ok_or("The schedule needs five fields: minute, hour, day, month, weekday.")?;
            if command.is_empty() || command.len() > 240 || command.chars().any(char::is_control) || command.contains(" #") {
                return Err("The command must be one line of at most 240 characters, without a comment.".into());
            }
            if comment.len() > 64 || comment.chars().any(char::is_control) {
                return Err("The note may have at most 64 characters.".into());
            }
            added = if comment.is_empty() { format!("{sched} {command}") } else { format!("{sched} {command} #{comment}") };
            lines.push(&added);
        }
        "toggle" | "delete" => {
            let all = jobs(&lines);
            let job = all.iter().find(|j| j.id == id).ok_or("The task is gone or has changed, load the list again.")?;
            if job.system() {
                return Err("A task of the system cannot be changed.".into());
            }
            if action == "delete" {
                lines.remove(job.line);
            } else if job.enabled {
                added = format!("{OFF}{}", lines[job.line].trim());
                lines[job.line] = &added;
            } else {
                let line = lines[job.line].trim();
                lines[job.line] = line.strip_prefix(OFF).unwrap_or(line).trim();
            }
        }
        _ => return Err("unknown action".into()),
    }
    let next: String = lines.iter().map(|l| format!("{l}\n")).collect();
    write_private(&sh.host, CRONTAB, &next).map_err(|_| "The scheduled tasks could not be saved.")?;
    sh.host.runner.run_limited("/etc/init.d/cron", &["restart"], Duration::from_secs(20), 1 << 16).map(|_| ()).map_err(|_| "Saved, but the task service did not restart.".to_string())
}

// ---- restore points

/// Takes the values of passwords and keys out of a `uci` or YAML file.
fn redact(text: &str) -> String {
    let secret = |name: &str| name.to_lowercase().split(['_', '-', '.']).any(|p| ["password", "passwd", "pass", "secret", "token", "psk", "key", "pin", "username", "uuid", "privatekey", "key1", "key2", "key3", "key4", "authentication", "sae", "credential"].contains(&p));
    let mut list = false;
    let lines: Vec<String> = text.lines().map(|line| {
        let trimmed = line.trim_start();
        let indent = &line[..line.len() - trimmed.len()];
        if list && trimmed.starts_with("- ") {
            return format!("{indent}- {HIDDEN}");
        }
        list = false;
        let mut words = trimmed.split_whitespace();
        match (words.next(), words.next()) {
            (Some(kind @ ("option" | "list")), Some(name)) if secret(name.trim_matches(['\'', '"'])) => format!("{indent}{kind} {name} {HIDDEN}"),
            (Some(first), rest) if first.ends_with(':') && secret(first.trim_end_matches(':').trim_matches(['-', '\'', '"'])) => {
                list = rest.is_none();
                if rest.is_none() { line.to_string() } else { format!("{indent}{first} {HIDDEN}") }
            }
            _ => line.to_string(),
        }
    }).collect();
    lines.join("\n") + "\n"
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
}

/// Newest first.
fn ids(host: &Host) -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(host.root.join(FOLDER)).into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().into_string().ok()).filter(|n| valid_id(n)).collect();
    all.sort_by_key(|n| std::cmp::Reverse(n.parse::<u64>().unwrap_or(0)));
    all
}

/// The live file as it would be stored now.
fn current(host: &Host, path: &str, secret: bool) -> Option<String> {
    let text = read(host, path, FILE_BYTES)?;
    Some(if secret { redact(&text) } else { text })
}

fn snapshot_list(host: &Host) -> Value {
    let list: Vec<Value> = ids(host).iter().map(|id| {
        let files: Vec<Value> = RESOURCES.iter().filter_map(|(name, path, restore, secret)| {
            let kept = read(host, &format!("{FOLDER}/{id}/{name}"), FILE_BYTES)?;
            Some(json!({"name": name, "restorable": restore, "changed": current(host, path, *secret).as_deref() != Some(kept.as_str())}))
        }).collect();
        // the id is the time it was taken, in milliseconds
        json!({"id": id, "at": id.parse::<u64>().unwrap_or(0) / 1000, "files": files})
    }).collect();
    json!({"available": true, "list": list})
}

fn take(host: &Host) -> Result<(), String> {
    let _one = lock(&WRITING);
    let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()).to_string();
    let mut saved = 0;
    for (name, path, _, secret) in RESOURCES {
        let Some(text) = current(host, path, secret) else {
            // a file that is there but cannot be read would make the point incomplete
            if host.root.join(path).exists() {
                let _ = std::fs::remove_dir_all(host.root.join(format!("{FOLDER}/{id}")));
                return Err("Part of the configuration could not be read.".into());
            }
            continue;
        };
        write_private(host, &format!("{FOLDER}/{id}/{name}"), &text).map_err(|_| "The restore point could not be saved.")?;
        saved += 1;
    }
    if saved == 0 {
        return Err("There is no configuration to keep.".into());
    }
    for old in ids(host).iter().skip(KEPT) {
        let _ = std::fs::remove_dir_all(host.root.join(format!("{FOLDER}/{old}")));
    }
    Ok(())
}

/// Lines only in the old text (`-`) and only in the new one (`+`), in order.
fn diff(old: &str, new: &str) -> Vec<(char, String)> {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().take(1000).collect(), new.lines().take(1000).collect());
    let mut common = vec![vec![0u16; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            common[i][j] = if a[i] == b[j] { common[i + 1][j + 1] + 1 } else { common[i + 1][j].max(common[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while (i < a.len() || j < b.len()) && out.len() < 200 {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            (i, j) = (i + 1, j + 1);
        } else if j == b.len() || (i < a.len() && common[i + 1][j] >= common[i][j + 1]) {
            out.push(('-', a[i].to_string()));
            i += 1;
        } else {
            out.push(('+', b[j].to_string()));
            j += 1;
        }
    }
    out
}

/// What restoring would do: `-` goes away, `+` comes back.
fn differences(host: &Host, query: &str) -> Result<Value, (u16, String)> {
    let bad = || (404, "no such restore point".to_string());
    let q = parse_query(query).ok_or_else(bad)?;
    let (id, file) = (q.get("id").filter(|i| valid_id(i)).ok_or_else(bad)?, q.get("file").ok_or_else(bad)?);
    let (name, path, _, secret) = *RESOURCES.iter().find(|r| r.0 == file).ok_or_else(bad)?;
    let kept = read(host, &format!("{FOLDER}/{id}/{name}"), FILE_BYTES).ok_or_else(bad)?;
    let live = current(host, path, secret).unwrap_or_default();
    let lines: Vec<Value> = diff(&live, &kept).into_iter().map(|(t, s)| json!({"t": t.to_string(), "s": s})).collect();
    Ok(json!({"id": id, "file": file, "lines": lines}))
}

fn restore(sh: &Shared, body: &Value, from: IpAddr) -> Result<(), String> {
    let word = |k: &str| body[k].as_str().unwrap_or("");
    let (id, file) = (word("id"), word("file"));
    confirmed(sh, body, "snapshot.restore", &format!("{id}:{file}"), from)?;
    let (name, path, ..) = *RESOURCES.iter().find(|r| r.0 == file && r.2).ok_or("This file cannot be restored from here.")?;
    let kept = valid_id(id).then(|| read(&sh.host, &format!("{FOLDER}/{id}/{name}"), FILE_BYTES)).flatten().ok_or("There is no such restore point.")?;
    let live = read(&sh.host, path, FILE_BYTES).ok_or("Part of the configuration could not be read.")?;
    if live == kept {
        return Err("Nothing differs from this restore point.".into());
    }
    let services: &[&str] = if name == "dhcp" { &["dnsmasq", "odhcpd"] } else { &["sqm"] };
    let edit = safety::Edit { file: name.into(), before: live, after: kept };
    safety::apply(&sh.host, &[edit], services).map(|_| ()).map_err(|e| e.to_string())
}

pub(super) fn get(sh: &Shared, path: &str, query: &str) -> Option<Answer> {
    Some(match path {
        "/api/cron" => Ok(Reply::json(cron_list(&sh.host))),
        "/api/snapshots" => Ok(Reply::json(snapshot_list(&sh.host))),
        "/api/snapshots/diff" => differences(&sh.host, query).map(Reply::json),
        _ => return None,
    })
}

pub(super) fn post(sh: &Shared, path: &str, body: &Value, from: IpAddr) -> Option<Result<(), String>> {
    Some(match path {
        "/api/cron" => cron_write(sh, body, from),
        "/api/snapshots" if body["action"] == "take" => take(&sh.host),
        "/api/snapshots/restore" => restore(sh, body, from),
        _ => return None,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::server::api::testing::{post, put, Fake};
    use crate::server::testkit::get;

    fn confirm(addr: std::net::SocketAddr, op: &str, target: &str) -> String {
        let (_, v) = post(addr, "/api/confirm", json!({"op": op, "target": target}));
        std::thread::sleep(Duration::from_millis(450));
        v["token"].as_str().unwrap().into()
    }

    #[test]
    fn a_task_is_added_switched_off_and_removed_only_when_confirmed() {
        let fake = Fake::default().on("/etc/init.d/cron restart", "");
        let (addr, sh) = fake.serve("cron");
        put(&sh, CRONTAB, "# mine\n*/5 * * * * /usr/bin/acme.sh --cron\n");
        let new = json!({"action": "create", "schedule": "0 3 * * *", "command": "/bin/true", "comment": "night"});
        assert_eq!(post(addr, "/api/cron", new.clone()).0, 400, "no token");
        let mut signed = new.clone();
        signed["token"] = confirm(addr, "cron.write", "create:0 3 * * * /bin/true").into();
        assert_eq!(post(addr, "/api/cron", signed).0, 200);
        let list = || get(addr, "/api/cron").unwrap().into_json().unwrap()["jobs"].as_array().unwrap().clone();
        let jobs = list();
        assert_eq!((jobs.len(), &jobs[0]["system"], &jobs[1]["comment"]), (2, &json!(true), &json!("night")));
        let act = |action: &str, id: &str| {
            let token = confirm(addr, "cron.write", &format!("{action}:{id}"));
            post(addr, "/api/cron", json!({"action": action, "id": id, "token": token})).0
        };
        assert_eq!(act("delete", jobs[0]["id"].as_str().unwrap()), 400, "a system task stays");
        assert_eq!(act("toggle", jobs[1]["id"].as_str().unwrap()), 200);
        assert_eq!(list()[1]["enabled"], false);
        assert_eq!(act("delete", list()[1]["id"].as_str().unwrap()), 200);
        assert_eq!(list().len(), 1);
        assert_eq!(fake.ran("/etc/init.d/cron restart"), 3);
        assert!(schedule("61 * * * *").is_none() && schedule("* * * *").is_none() && schedule("1-5/2,7 * * * 7").is_some());
    }

    #[test]
    fn a_restore_point_hides_secrets_and_keeps_few() {
        let (addr, sh) = Fake::default().serve("snap");
        put(&sh, "etc/config/dhcp", "config dnsmasq\n\toption domain 'lan'\n");
        put(&sh, "etc/config/wireless", "config wifi-iface\n\toption ssid 'Home'\n\toption key 'letmein123'\n");
        assert_eq!(post(addr, "/api/snapshots", json!({"action": "take"})).0, 200);
        let id = ids(&sh.host)[0].clone();
        let kept = read(&sh.host, &format!("{FOLDER}/{id}/wireless"), FILE_BYTES).unwrap();
        assert!(!kept.contains("letmein123") && kept.contains("Home"));
        put(&sh, "etc/config/dhcp", "config dnsmasq\n\toption domain 'other'\n");
        let list = snapshot_list(&sh.host);
        assert_eq!(list["list"][0]["files"][0]["changed"], true);
        let d = differences(&sh.host, &format!("id={id}&file=dhcp")).unwrap();
        assert_eq!(d["lines"].as_array().unwrap().len(), 2);
        assert!(differences(&sh.host, &format!("id={id}&file=../x")).is_err());
        // without a token nothing is written; wireless cannot be restored at all
        assert_eq!(post(addr, "/api/snapshots/restore", json!({"id": id, "file": "dhcp"})).0, 400);
        let token = confirm(addr, "snapshot.restore", &format!("{id}:wireless"));
        let (code, v) = post(addr, "/api/snapshots/restore", json!({"id": id, "file": "wireless", "token": token}));
        assert_eq!((code, v["error"].as_str().unwrap()), (400, "This file cannot be restored from here."));
        for _ in 0..KEPT + 2 {
            std::thread::sleep(Duration::from_millis(2));
            take(&sh.host).unwrap();
        }
        assert_eq!(ids(&sh.host).len(), KEPT);
    }
}
