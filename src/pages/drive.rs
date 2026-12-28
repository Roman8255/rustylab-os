//! The Shared storage page: disks and folder sizes, files, disk sleep, SMART and Samba. Laid
//!
//! Everything comes from the router agent (`server/api/drive.rs`, `disks.rs`); with sample data
//! on, the same page draws the made-up answers of `drive_sample.rs` and changes nothing.
use super::{body, drive_sample as sample, drive_transfer as transfer, messages};
use crate::agent::Reply;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{fs, pal};
use crate::widgets::*;
use crate::widgets_controls::*;
use crate::State;
use egui::{vec2, Id, Sense, Ui};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::time::Duration;

const NEVER: Duration = Duration::from_secs(3600);
const POSTS: [&str; 9] = ["/api/files/mkdir", "/api/files/rename", "/api/files/move", "/api/files/delete", "/api/disks/sleep", "/api/disks/usage", "/api/disks/usage/stop", "/api/samba", "/api/disks/smart"];

/// A question on the screen.
#[derive(Clone, PartialEq)]
enum Ask {
    NewFolder,
    Rename,
    Move,
    Delete,
    Scan,
    Preview(String),
    Share,
    Unshare(String, String),
}

#[derive(Default)]
struct Share {
    id: String,
    name: String,
    path: String,
    users: String,
    read_only: bool,
    guest: bool,
}

/// What the page remembers between two frames.
#[derive(Default)]
pub struct View {
    /// Place in the list of shared folders.
    root: usize,
    dir: Vec<String>,
    /// The folder whose sizes are looked at.
    scan_dir: Vec<String>,
    picked: BTreeSet<String>,
    search: String,
    hidden: bool,
    /// 0 name, 1 size, 2 time; largest and newest first.
    sort: usize,
    /// Grows with "Refresh", so that the list is asked anew.
    round: u32,
    ask: Option<Ask>,
    /// The text of the open dialog, and its second one.
    text: String,
    other: String,
    local: String,
    share: Share,
    disk: usize,
    /// What the sleep form shows until it is saved.
    sleep: Option<(bool, usize)>,
    error: Option<String>,
    note: Option<String>,
    transfers: transfer::Transfers,
}

/// An answer of the agent, or what to show instead.
fn ask(st: &mut State, path: &str, every: Duration) -> Result<Value, Option<String>> {
    if st.sample {
        return Ok(sample::answer(path));
    }
    match st.agent.get(path, every) {
        Reply::Ready(v) => Ok(v.clone()),
        Reply::Failed(e) => Err(Some(e.to_string())),
        _ => Err(None),
    }
}

/// Draws "loading", the failure or the reason; `None` then.
fn ready(ui: &mut Ui, answer: Result<Value, Option<String>>) -> Option<Value> {
    let p = pal(ui);
    match answer {
        Ok(v) if v["available"] == false => {
            empty_state(ui, Icon::Disk, &messages::error(word(&v, "reason")), None);
            None
        }
        Ok(v) => Some(v),
        Err(Some(e)) => {
            ui.label(raw(messages::error(&e), fs::BASE, p.bad));
            None
        }
        Err(None) => {
            muted(ui, "Loading…");
            None
        }
    }
}

fn word<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn list_of<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map_or(&[], Vec::as_slice)
}

pub(crate) fn size_text(bytes: Option<u64>) -> String {
    let Some(b) = bytes else { return "—".into() };
    let mut v = b as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if v < 1000.0 {
            return if unit == "B" || v >= 100.0 { format!("{v:.0} {unit}") } else { format!("{v:.1} {unit}") };
        }
        v /= 1000.0;
    }
    format!("{v:.1} TB")
}

/// `2026-12-28 14:05` on the clock where the window is.
fn date(secs: i64) -> String {
    crate::clock::date_of(secs).map_or_else(|| "—".into(), |(y, m, d, h, min)| format!("{y}-{m:02}-{d:02} {h:02}:{min:02}"))
}

/// Why there may be no fresh SMART reading.
fn smart_note(state: &str) -> Option<&'static str> {
    match state {
        "active" => None,
        "standby" => Some("The disk sleeps. Its attributes were not read, so as not to wake it."),
        _ => Some("Whether the disk sleeps could not be read (hdparm is needed), so it was not asked."),
    }
}

fn encode(s: &str) -> String {
    transfer::encode(s)
}

/// Sends a change; with sample data nothing happens.
fn send(st: &mut State, path: &str, body: Value, confirm: Option<(&str, String)>) {
    st.drive.error = None;
    st.drive.note = None;
    if st.sample {
        st.drive.note = Some(tr("Sample data: nothing was changed."));
        return;
    }
    let sent = match confirm {
        Some((op, target)) => st.agent.post_confirmed(path, body, op, &target),
        None => st.agent.post(path, body),
    };
    if !sent {
        st.drive.error = Some(tr("Set the agent's address in Settings first."));
    }
}

pub fn show(ui: &mut Ui, st: &mut State) {
    for path in POSTS {
        while let Some(result) = st.agent.take_result(path) {
            match result {
                Ok(_) => st.drive.picked.clear(),
                Err(e) => st.drive.error = Some(e),
            }
        }
    }
    if let Some(done) = st.drive.transfers.finished() {
        st.drive.round += 1;
        match done {
            Ok(note) => st.drive.note = Some(note),
            Err(e) => st.drive.error = Some(e),
        }
    }
    let tab = st.tab[st.module.idx()];
    body(ui, |ui| {
        let p = pal(ui);
        if let Some(e) = &st.drive.error {
            ui.label(raw(messages::error(e), fs::BASE, p.bad));
        }
        if let Some(n) = &st.drive.note {
            ui.label(raw(n.clone(), fs::BASE, p.ink2));
        }
        match tab {
            1 => files(ui, st),
            2 => wake(ui, st),
            3 => smart(ui, st),
            4 => samba(ui, st),
            _ => usage(ui, st),
        }
    });
    dialogs(ui.ctx(), st);
}

/// The shared folders and a choice between them; the chosen one.
fn roots(ui: &mut Ui, st: &mut State) -> Option<Value> {
    let answer = ask(st, "/api/files/roots", Duration::from_secs(30));
    let v = ready(ui, answer)?;
    let list = list_of(&v, "roots");
    st.drive.root = st.drive.root.min(list.len().saturating_sub(1));
    if list.len() > 1 {
        let names: Vec<&str> = list.iter().map(|r| word(r, "name")).collect();
        if seg_raw(ui, &mut st.drive.root, &names) {
            st.drive.dir.clear();
            st.drive.scan_dir.clear();
            st.drive.picked.clear();
        }
    }
    list.get(st.drive.root).cloned()
}

/// The way to a folder; clicking a part goes back to it.
fn crumbs(ui: &mut Ui, root: &str, dir: &mut Vec<String>) -> bool {
    let p = pal(ui);
    let mut cut = None;
    ui.horizontal_wrapped(|ui| {
        if ui.add(egui::Label::new(raw(root, fs::BASE, p.blue)).sense(Sense::click())).clicked() {
            cut = Some(0);
        }
        for (i, part) in dir.iter().enumerate() {
            ui.label(raw("/", fs::BASE, p.ink3));
            if ui.add(egui::Label::new(raw(part, fs::BASE, p.blue)).sense(Sense::click())).clicked() {
                cut = Some(i + 1);
            }
        }
    });
    if let Some(n) = cut {
        dir.truncate(n);
    }
    cut.is_some()
}

fn usage(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    let disks = ask(st, "/api/disks", Duration::from_secs(30));
    title(ui, "Disks");
    ui.add_space(6.0);
    if let Some(v) = ready(ui, disks) {
        ui.horizontal_wrapped(|ui| {
            for d in list_of(&v, "disks") {
                ui.vertical(|ui| {
                    ui.set_width(280.0);
                    card(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(raw(word(d, "name"), fs::BASE, p.ink).strong());
                            let kind = if d["rotational"] == true { "Hard disk" } else { "SSD" };
                            ui.label(rt(kind, fs::SM, p.ink3));
                            match word(d, "state") {
                                "standby" => badge(ui, "Spun down", p.ink2, p.track),
                                "active" => badge(ui, "Spinning", p.ok, p.track),
                                _ => {}
                            }
                        });
                        ui.label(raw(word(d, "model"), fs::SM, p.ink2));
                        ui.label(raw(size_text(d["size"].as_u64()), fs::SM, p.ink3));
                        for m in list_of(d, "mounts") {
                            let (total, free) = (m["total"].as_u64(), m["free"].as_u64());
                            ui.label(raw(word(m, "point"), fs::SM, p.ink));
                            if let (Some(t), Some(f)) = (total.filter(|t| *t > 0), free) {
                                let used = t.saturating_sub(f);
                                progress(ui, used as f32 / t as f32, if used * 10 > t * 9 { p.warn } else { p.blue }, 6.0);
                                ui.label(raw(trf("{} of {} used", &[&size_text(Some(used)), &size_text(total)]), fs::XS, p.ink3));
                            }
                        }
                    });
                });
            }
        });
    }
    ui.add_space(16.0);
    title(ui, "Folder sizes");
    ui.add_space(6.0);
    let Some(root) = roots(ui, st) else { return };
    let name = word(&root, "name").to_string();
    crumbs(ui, &name, &mut st.drive.scan_dir);
    let path = st.drive.scan_dir.join("/");
    let scan = ask(st, &format!("/api/disks/usage?root={}&path={}", encode(&name), encode(&path)), Duration::from_secs(2));
    let Some(v) = ready(ui, scan) else { return };
    ui.horizontal(|ui| {
        if v["running"] == true {
            muted(ui, &trf("Scanning… {} entries", &[&v["files"].as_u64().unwrap_or(0).to_string()]));
            if button(ui, "Stop", false).clicked() {
                send(st, "/api/disks/usage/stop", json!({}), None);
            }
        } else if ui.add_enabled_ui(v["busy"] != true, |ui| button(ui, "Scan", true)).inner.clicked() {
            if v["spinning"] == true {
                st.drive.ask = Some(Ask::Scan);
            } else {
                send(st, "/api/disks/usage", json!({"root": name, "path": path}), None);
            }
        }
    });
    let result = &v["result"];
    if result.is_null() {
        muted(ui, "Not scanned yet.");
        return;
    }
    let total = result["total"].as_u64().unwrap_or(0).max(1);
    let partial = if result["partial"] == true { tr("incomplete") } else { String::new() };
    ui.label(raw(format!("{} · {} {partial}", size_text(result["total"].as_u64()), date(result["at"].as_i64().unwrap_or(0))), fs::SM, p.ink3));
    for e in list_of(result, "entries") {
        let bytes = e["bytes"].as_u64().unwrap_or(0);
        ui.horizontal(|ui| {
            let folder = e["dir"] == true;
            let label = egui::Label::new(raw(word(e, "name"), fs::BASE, if folder { p.blue } else { p.ink })).truncate();
            let left = egui::Layout::left_to_right(egui::Align::Center);
            let pressed = ui.allocate_ui_with_layout(vec2(220.0, 18.0), left, |ui| {
                ui.set_min_width(220.0);
                ui.add(label.sense(Sense::click())).clicked()
            });
            if pressed.inner && folder {
                st.drive.scan_dir.push(word(e, "name").to_string());
            }
            ui.allocate_ui_with_layout(vec2(80.0, 18.0), left, |ui| {
                ui.set_min_width(80.0);
                ui.label(raw(size_text(Some(bytes)), fs::SM, p.ink2));
            });
            ui.allocate_ui(vec2(220.0, 8.0), |ui| progress(ui, bytes as f32 / total as f32, p.blue, 6.0));
        });
    }
}

fn list_path(st: &State, root: &str) -> String {
    let v = &st.drive;
    format!("/api/files/list?root={}&path={}&hidden={}&r={}", encode(root), encode(&v.dir.join("/")), u8::from(v.hidden), v.round)
}

fn files(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    let Some(root) = roots(ui, st) else { return };
    let name = word(&root, "name").to_string();
    if crumbs(ui, &name, &mut st.drive.dir) {
        st.drive.picked.clear();
    }
    let answer = ask(st, &list_path(st, &name), NEVER);
    let listed = ready(ui, answer);
    let writable = listed.as_ref().is_some_and(|v| v["readOnly"] != true);
    let dir = st.drive.dir.join("/");
    ui.horizontal_wrapped(|ui| {
        search_field(ui, &mut st.drive.search, "Filter by file name", 220.0);
        if button(ui, "Refresh", false).clicked() {
            st.drive.round += 1;
        }
        checkbox(ui, &mut st.drive.hidden, "Show hidden files");
        seg(ui, &mut st.drive.sort, &["Name", "Size", "Modified"], false);
        ui.add_enabled_ui(writable, |ui| {
            if button(ui, "New folder", false).clicked() {
                st.drive.text.clear();
                st.drive.ask = Some(Ask::NewFolder);
            }
            if st.web && button(ui, "Upload", true).clicked() {
                transfer::pick_and_upload(&mut st.drive.transfers, &name, &dir);
            }
        });
    });
    // a computer has paths: typed here, or files dropped on the window
    if !st.web && writable {
        #[cfg(not(target_arch = "wasm32"))]
        let dropped: Vec<std::path::PathBuf> = ui.ctx().input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        #[cfg(target_arch = "wasm32")]
        let dropped: Vec<std::path::PathBuf> = Vec::new();
        let mut send_these = dropped;
        ui.horizontal(|ui| {
            text_input(ui, &mut st.drive.local, "Path of a file on this computer, or drop files here", 420.0, false);
            if button(ui, "Upload", true).clicked() && !st.drive.local.trim().is_empty() {
                send_these.push(st.drive.local.trim().into());
                st.drive.local.clear();
            }
        });
        if !send_these.is_empty() && !st.sample {
            st.drive.transfers.upload(&st.agent_url, &st.agent_pass, &name, &dir, send_these);
        }
    }
    if let Some(busy) = st.drive.transfers.busy() {
        muted(ui, &busy);
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
    let Some(v) = listed else { return };
    if v["readOnly"] == true {
        ui.label(rt("Read-only folder", fs::SM, p.warn));
    }
    if v["partial"] == true {
        ui.label(rt("The folder is very large, only a part of it is shown.", fs::SM, p.warn));
    }
    let entries = list_of(&v, "entries");
    // what is not listed (hidden again, gone) must not be deleted or moved unseen
    st.drive.picked.retain(|n| entries.iter().any(|e| word(e, "name") == n));
    let picked: Vec<String> = entries.iter().map(|e| word(e, "name").to_string()).filter(|n| st.drive.picked.contains(n)).collect();
    if !picked.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.label(rt(trf("{} selected", &[&picked.len().to_string()]), fs::SM, p.ink2));
            let file = picked.len() == 1 && entries.iter().any(|e| word(e, "name") == picked[0] && e["kind"] == "file");
            if ui.add_enabled_ui(entries.iter().any(|e| e["kind"] == "file" && st.drive.picked.contains(word(e, "name"))), |ui| button(ui, "Download", false)).inner.clicked() && !st.sample {
                let mut wanted = Vec::new();
                for e in entries.iter().filter(|e| e["kind"] == "file" && picked.iter().any(|n| n == word(e, "name"))) {
                    let full = if dir.is_empty() { word(e, "name").to_string() } else { format!("{dir}/{}", word(e, "name")) };
                    wanted.push((format!("/api/files/raw?root={}&path={}", encode(&name), encode(&full)), word(e, "name").to_string()));
                }
                if st.web {
                    for (query, _) in wanted {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(query));
                    }
                } else {
                    st.drive.transfers.download(&st.agent_url, &st.agent_pass, wanted);
                }
            }
            if file && button(ui, "Preview", false).clicked() {
                let full = if dir.is_empty() { picked[0].clone() } else { format!("{dir}/{}", picked[0]) };
                st.drive.ask = Some(Ask::Preview(full));
            }
            ui.add_enabled_ui(writable, |ui| {
                if button(ui, "Rename", false).clicked() {
                    st.drive.text = if picked.len() == 1 { picked[0].clone() } else { String::new() };
                    st.drive.other.clear();
                    st.drive.ask = Some(Ask::Rename);
                }
                if button(ui, "Move", false).clicked() {
                    st.drive.text = dir.clone();
                    st.drive.ask = Some(Ask::Move);
                }
                if button_as(ui, "Delete permanently", Variant::Danger).clicked() {
                    st.drive.ask = Some(Ask::Delete);
                }
            });
            if button(ui, "Clear selection", false).clicked() {
                st.drive.picked.clear();
            }
        });
    }
    let needle = st.drive.search.to_lowercase();
    let mut shown: Vec<&Value> = entries.iter().filter(|e| word(e, "name").to_lowercase().contains(&needle)).collect();
    let by = st.drive.sort;
    shown.sort_by_key(|e| {
        let number = match by {
            1 => e["size"].as_u64().map_or(0, |n| n as i64),
            2 => e["mtime"].as_i64().unwrap_or(0),
            _ => 0,
        };
        (e["kind"] != "dir", std::cmp::Reverse(number), word(e, "name").to_lowercase())
    });
    if shown.is_empty() {
        empty_state(ui, Icon::Folder, if needle.is_empty() { "This folder is empty" } else { "No files here match this keyword" }, None);
        return;
    }
    let widths = [28.0, (ui.available_width() - 320.0).max(160.0), 90.0, 150.0];
    table_header(ui, &[("", widths[0]), ("Name", widths[1]), ("Size", widths[2]), ("Modified", widths[3])]);
    for e in shown {
        let entry = word(e, "name").to_string();
        let kind = word(e, "kind");
        let mut on = st.drive.picked.contains(&entry);
        let mut toggled = false;
        let row = table_row(ui, &entry, &widths, |ui, i| match i {
            0 => toggled = checkbox(ui, &mut on, "").changed(),
            1 => {
                let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                let icon = if kind == "dir" { Icon::Folder } else { Icon::File };
                icons::draw(ui.painter(), icon, r, if kind == "dir" { p.blue } else { p.ink3 });
                ui.add(egui::Label::new(raw(entry.clone(), fs::BASE, p.ink)).truncate().selectable(false));
                if kind == "link" {
                    badge(ui, "Link", p.ink2, p.track);
                }
            }
            2 => {
                ui.label(raw(size_text(e["size"].as_u64()), fs::SM, p.ink2));
            }
            _ => {
                ui.label(raw(e["mtime"].as_i64().map_or_else(|| "—".into(), date), fs::SM, p.ink3));
            }
        });
        if row.clicked() && kind == "dir" {
            st.drive.dir.push(entry);
            st.drive.picked.clear();
            st.drive.search.clear();
        } else if toggled || row.clicked() {
            if !st.drive.picked.remove(&entry) {
                st.drive.picked.insert(entry);
            }
        }
    }
}

const IDLE: [u64; 7] = [5, 10, 15, 20, 30, 60, 120];

fn wake(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    title(ui, "Hard disk auto sleep");
    ui.add_space(6.0);
    let answer = ask(st, "/api/disks/sleep", Duration::from_secs(30));
    if let Some(v) = ready(ui, answer) {
        let now = v["idleMinutes"].as_u64().unwrap_or(10);
        let mut form = st.drive.sleep.unwrap_or((v["enabled"] == true, IDLE.iter().position(|m| *m >= now).unwrap_or(1)));
        let before = form;
        card(ui, |ui| {
            toggle(ui, &mut form.0, "Sleep when idle");
            let labels: Vec<String> = IDLE.iter().map(|m| trf("{} min", &[&m.to_string()])).collect();
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            ui.horizontal(|ui| {
                muted(ui, "Idle time before sleep");
                select(ui, "idle", &mut form.1, &labels, 120.0);
            });
            muted(ui, if v["running"] == true { "The service hd-idle is running." } else { "The service hd-idle is not running." });
            if button(ui, "Save", true).clicked() {
                send(st, "/api/disks/sleep", json!({"enabled": form.0, "idleMinutes": IDLE[form.1]}), None);
                st.drive.sleep = None;
            }
        });
        if form != before {
            st.drive.sleep = Some(form);
        }
    }
    ui.add_space(16.0);
    title(ui, "Wake log");
    let answer = ask(st, "/api/disks/wake", Duration::from_secs(10));
    let Some(v) = ready(ui, answer) else { return };
    let now = v["now"].as_u64().unwrap_or(0);
    for d in list_of(&v, "disks") {
        ui.add_space(6.0);
        ui.label(raw(word(d, "disk"), fs::BASE, p.ink).strong());
        if let Some(at) = d["lastIo"].as_u64() {
            muted(ui, &trf("Last read or write {}", &[&ago(now.saturating_sub(at))]));
        }
        if list_of(d, "events").is_empty() {
            muted(ui, "No wake-ups since start");
        }
        for e in list_of(d, "events") {
            let holders: Vec<&str> = list_of(e, "holders").iter().filter_map(Value::as_str).collect();
            let mut line = trf("{} read, {} written", &[&size_text(e["readBytes"].as_u64()), &size_text(e["writeBytes"].as_u64())]);
            if !holders.is_empty() {
                line = format!("{line} · {}", trf("Used by {}", &[&holders.join(", ")]));
            }
            if e["guessed"] == true {
                line = format!("{line} · {}", tr("estimated"));
            }
            if e["ours"] == true {
                line = format!("{line} · {}", tr("folder size scan"));
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(raw(date(e["at"].as_i64().unwrap_or(0)), fs::SM, p.ink2));
                ui.label(raw(line, fs::SM, p.ink));
            });
        }
    }
}

fn smart(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    let answer = ask(st, "/api/disks", Duration::from_secs(30));
    let Some(v) = ready(ui, answer) else { return };
    let names: Vec<&str> = list_of(&v, "disks").iter().map(|d| word(d, "name")).collect();
    st.drive.disk = st.drive.disk.min(names.len().saturating_sub(1));
    seg_raw(ui, &mut st.drive.disk, &names);
    let Some(disk) = names.get(st.drive.disk) else { return };
    let answer = ask(st, &format!("/api/disks/smart?disk={}", encode(disk)), Duration::from_secs(60));
    let Some(v) = ready(ui, answer) else { return };
    ui.add_space(8.0);
    if let Some(note) = smart_note(word(&v, "state")) {
        ui.label(rt(note, fs::BASE, p.ink2));
    }
    if let Some(at) = v["readAt"].as_i64() {
        muted(ui, &trf("Read at {}", &[&date(at)]));
    }
    if list_of(&v, "attrs").is_empty() {
        return;
    }
    let widths = [(ui.available_width() - 360.0).clamp(180.0, 360.0), 70.0, 70.0, 70.0, 130.0];
    table_header(ui, &[("Attribute", widths[0]), ("Value", widths[1]), ("Worst", widths[2]), ("Threshold", widths[3]), ("Raw", widths[4])]);
    for (i, a) in list_of(&v, "attrs").iter().enumerate() {
        let color = if a["failed"] == true { p.bad } else { p.ink };
        table_row(ui, i, &widths, |ui, c| {
            let key = ["name", "value", "worst", "thresh", "raw"][c];
            let text = a[key].as_str().unwrap_or("—");
            ui.label(raw(text, fs::SM, color));
        });
    }
}

fn samba(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    let answer = ask(st, "/api/samba", Duration::from_secs(10));
    let Some(v) = ready(ui, answer) else { return };
    ui.horizontal(|ui| {
        title(ui, "Network shares");
        if button(ui, "Add share", true).clicked() {
            st.drive.share = Share::default();
            st.drive.ask = Some(Ask::Share);
        }
    });
    let shares = list_of(&v, "shares");
    if shares.is_empty() {
        muted(ui, "Nothing is shared yet.");
    }
    for s in shares {
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(raw(word(s, "name"), fs::BASE, p.ink).strong());
                ui.label(raw(word(s, "path"), fs::SM, p.ink2));
                let access = if s["readOnly"] == true { "Read-only" } else { "Read and write" };
                badge(ui, access, p.ink2, p.track);
                if s["guest"] == true {
                    badge(ui, "Guests", p.warn, p.track);
                }
                // an empty label would break the line in a wrapped row
                if !word(s, "users").is_empty() {
                    ui.label(raw(word(s, "users"), fs::SM, p.ink3));
                }
                if button(ui, "Edit", false).clicked() {
                    st.drive.share = Share { id: word(s, "id").into(), name: word(s, "name").into(), path: word(s, "path").into(), users: word(s, "users").into(), read_only: s["readOnly"] == true, guest: s["guest"] == true };
                    st.drive.ask = Some(Ask::Share);
                }
                if button_as(ui, "Delete", Variant::Danger).clicked() {
                    st.drive.ask = Some(Ask::Unshare(word(s, "id").into(), word(s, "name").into()));
                }
            });
        });
    }
    ui.add_space(16.0);
    title(ui, "Connected now");
    if v["sessions"].is_null() {
        muted(ui, "—");
    } else if list_of(&v, "sessions").is_empty() {
        muted(ui, "Nobody is connected.");
    }
    for s in list_of(&v, "sessions") {
        ui.horizontal(|ui| {
            ui.label(raw(word(s, "ip"), fs::BASE, p.ink));
            ui.label(raw(trf("Connections: {}", &[&s["connections"].as_u64().unwrap_or(0).to_string()]), fs::SM, p.ink3));
        });
    }
}

/// The new names of a batch: replace a part, or put something in front or behind.
fn renamed(name: &str, find: &str, with: &str) -> String {
    let (stem, ext) = match name.rfind('.').filter(|i| *i > 0) {
        Some(i) => name.split_at(i),
        None => (name, ""),
    };
    match find {
        // without anything to find, the text goes in front
        "" => format!("{with}{stem}{ext}"),
        _ => format!("{}{ext}", stem.replace(find, with)),
    }
}

fn dialogs(ctx: &egui::Context, st: &mut State) {
    let Some(question) = st.drive.ask.clone() else { return };
    let id = Id::unique("drive-dialog");
    let root = match ask(st, "/api/files/roots", Duration::from_secs(30)) {
        Ok(v) => word(&v["roots"][st.drive.root], "name").to_string(),
        Err(_) => String::new(),
    };
    let dir = st.drive.dir.join("/");
    let names: Vec<String> = st.drive.picked.iter().cloned().collect();
    let p = crate::theme::pal_for(ctx.global_style().visuals.dark_mode);
    let mut done = false;
    match question {
        Ask::Delete => {
            let text = trf("{} items will be removed for good. This cannot be undone.", &[&names.len().to_string()]);
            if let Some(yes) = confirm(ctx, id, true, "Delete permanently?", &text, "Delete", true) {
                if yes {
                    let list: Vec<&str> = names.iter().map(String::as_str).collect();
                    let target = crate::route::delete_target(&root, &dir, &list);
                    send(st, "/api/files/delete", json!({"root": root, "dir": dir, "names": names}), Some(("drive-delete", target)));
                }
                done = true;
            }
        }
        Ask::Scan => {
            let path = st.drive.scan_dir.join("/");
            if let Some(yes) = confirm(ctx, id, true, "Scan a hard disk?", "Scanning reads every folder and wakes the disk.", "Scan", false) {
                if yes {
                    send(st, "/api/disks/usage", json!({"root": root, "path": path}), Some(("storage.scan", format!("{root}:{path}"))));
                }
                done = true;
            }
        }
        Ask::Unshare(share, name) => {
            let text = trf("The folder stays, it is only no longer shared: {}", &[&name]);
            if let Some(yes) = confirm(ctx, id, true, "Remove this share?", &text, "Delete", true) {
                if yes {
                    send(st, "/api/samba", json!({"action": "delete", "id": share}), Some(("samba.write", format!("delete:{share}"))));
                }
                done = true;
            }
        }
        Ask::Preview(path) => {
            let answer = ask(st, &format!("/api/files/text?root={}&path={}", encode(&root), encode(&path)), NEVER);
            let (_, close) = modal(ctx, id, 640.0, "Preview", |ui| {
                if let Some(v) = ready(ui, answer) {
                    ui.label(raw(word(&v, "text"), fs::SM, p.ink).monospace());
                    if v["truncated"] == true {
                        muted(ui, "Only the beginning of the file is shown.");
                    }
                }
            });
            done = close;
        }
        Ask::Share => {
            let (save, close) = modal(ctx, id, 420.0, "Network share", |ui| {
                let s = &mut st.drive.share;
                muted(ui, "Share name");
                text_input(ui, &mut s.name, "e.g. media", 380.0, false);
                muted(ui, "Folder on the router");
                text_input(ui, &mut s.path, "/mnt/disk/media", 380.0, false);
                muted(ui, "Allowed users (comma or space separated)");
                text_input(ui, &mut s.users, "", 380.0, false);
                checkbox(ui, &mut s.read_only, "Read-only");
                checkbox(ui, &mut s.guest, "Allow guests");
                button(ui, "Save", true).clicked()
            });
            if save {
                let s = &st.drive.share;
                let action = if s.id.is_empty() { "create" } else { "update" };
                let key = if s.id.is_empty() { s.name.trim() } else { &s.id };
                let target = format!("{action}:{key}");
                let change = json!({"action": action, "id": s.id, "name": s.name.trim(), "path": s.path.trim(), "users": s.users, "readOnly": s.read_only, "guest": s.guest});
                send(st, "/api/samba", change, Some(("samba.write", target)));
            }
            done = save || close;
        }
        Ask::NewFolder | Ask::Rename | Ask::Move => {
            let heading = match question {
                Ask::NewFolder => "New folder",
                Ask::Rename => "Rename",
                _ => "Move to another folder",
            };
            let batch = question == Ask::Rename && names.len() > 1;
            let (go, close) = modal(ctx, id, 420.0, heading, |ui| {
                let v = &mut st.drive;
                if batch {
                    muted(ui, "Find (empty: the text goes in front)");
                    text_input(ui, &mut v.text, "", 380.0, false);
                    muted(ui, "Replace with");
                    text_input(ui, &mut v.other, "", 380.0, false);
                    for n in names.iter().take(6) {
                        ui.label(raw(rl_text(n, &renamed(n, &v.text, &v.other)), fs::SM, p.ink3));
                    }
                } else {
                    if question == Ask::Move {
                        muted(ui, "Folder inside the shared folder, empty for its top");
                    }
                    text_input(ui, &mut v.text, "", 380.0, false);
                }
                button(ui, "OK", true).clicked()
            });
            if go {
                let text = st.drive.text.trim().to_string();
                match question {
                    Ask::NewFolder => send(st, "/api/files/mkdir", json!({"root": root, "dir": dir, "name": text}), None),
                    Ask::Move => send(st, "/api/files/move", json!({"root": root, "dir": dir, "to": text, "names": names}), None),
                    _ => {
                        let items: Vec<Value> = names.iter().map(|n| json!({"from": n, "to": if batch { renamed(n, &st.drive.text, &st.drive.other) } else { text.clone() }})).collect();
                        send(st, "/api/files/rename", json!({"root": root, "dir": dir, "items": items}), None);
                    }
                }
                st.drive.round += 1;
            }
            done = go || close;
        }
    }
    if done {
        st.drive.ask = None;
    }
}

/// `old > new`; the bundled fonts have no arrows.
fn rl_text(old: &str, new: &str) -> String {
    format!("{old}  >  {new}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Module;

    #[test]
    fn every_tab_and_dialog_draws_with_sample_data_and_asks_nobody() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, false);
        let mut st = State::default();
        st.sample = true;
        st.module = Module::Drive;
        let draw = |st: &mut State| {
            let _ = crate::draw_frame(&ctx, egui::RawInput::default(), |ui| show(ui, st));
        };
        for tab in 0..Module::Drive.tabs().len() {
            st.tab[Module::Drive.idx()] = tab;
            st.drive.picked = ["notes.txt".into(), "Movies".into()].into();
            for question in [None, Some(Ask::Delete), Some(Ask::Rename), Some(Ask::Share), Some(Ask::Preview("notes.txt".into()))] {
                st.drive.ask = question;
                draw(&mut st);
                draw(&mut st);
            }
        }
        assert!(!st.agent.is_on());
    }

    #[test]
    #[cfg(unix)]
    fn with_an_agent_the_page_is_reachable_and_draws_its_answers() {
        let (addr, sh, _) = crate::server::testkit::up("drive-page", "pw");
        std::fs::create_dir_all(sh.host.root.join("mnt/data/share/docs")).unwrap();
        std::fs::create_dir_all(sh.host.root.join("etc/rustylab")).unwrap();
        std::fs::write(sh.host.root.join("etc/rustylab/drives"), "Data=/mnt/data/share\n").unwrap();
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, false);
        let mut st = State { module: Module::Drive, ..State::default() };
        st.agent.connect(&format!("http://{addr}"), "pw");
        let sim = crate::sim::Sim::new();
        assert!(crate::pages::router::available(&sim, &st, Module::Drive));
        for tab in 0..Module::Drive.tabs().len() {
            st.tab[Module::Drive.idx()] = tab;
            for _ in 0..30 {
                let _ = crate::draw_frame(&ctx, egui::RawInput::default(), |ui| show(ui, &mut st));
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(matches!(st.agent.get("/api/files/roots", NEVER), Reply::Ready(v) if v["roots"][0]["name"] == "Data"));
        assert!(matches!(st.agent.get("/api/samba", NEVER), Reply::Ready(_)));
    }

    #[test]
    fn sizes_dates_and_names() {
        assert_eq!((size_text(None), size_text(Some(0)), size_text(Some(1500))), ("—".into(), "0 B".into(), "1.5 KB".into()));
        // the local clock: only the shape and the day in the middle of a month are certain
        assert_eq!((date(1_798_466_700).len(), &date(1_797_336_000)[..10]), (16, "2026-12-15"));
        assert!(smart_note("active").is_none() && smart_note("standby") != smart_note("unknown"));
        assert_eq!(renamed("IMG_1.jpg", "IMG_", "trip "), "trip 1.jpg");
        assert_eq!(renamed("a.b", "", "x-"), "x-a.b");
    }
}
