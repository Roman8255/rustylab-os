//! The Shared storage page: disks and folder sizes, files, disk sleep, SMART and Samba. Laid
//!
//! Everything comes from the router agent (`server/api/drive.rs`, `disks.rs`); with sample data
//! on, the same page draws the made-up answers of `drive_sample.rs` and changes nothing.
use super::{body, drive_sample as sample, drive_transfer as transfer, kit, messages};
use crate::agent::Reply;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{fs, pal};
use crate::widgets::*;
use crate::widgets_controls::*;
use crate::State;
use egui::{vec2, Align, Frame, Id, Layout, Margin, Sense, Stroke, Ui};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::time::Duration;

#[path = "drive_disks.rs"]
mod disks;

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

/// Draws "loading", or the card that says why there is nothing; `None` then. `title` heads that
/// card and `facts` are what the router does tell.
fn ready(ui: &mut Ui, answer: Result<Value, Option<String>>, title: &str, facts: &[(&str, String)]) -> Option<Value> {
    match answer {
        Ok(v) if v["available"] == false => {
            kit::unavailable(ui, Icon::Disk, title, &messages::error(word(&v, "reason")), facts);
            None
        }
        Ok(v) => Some(v),
        Err(Some(e)) => {
            kit::unavailable(ui, Icon::Disk, title, &messages::error(&e), facts);
            None
        }
        Err(None) => {
            card(ui, |ui| muted(ui, "Loading…"));
            None
        }
    }
}

/// A card whose rows go from edge to edge.
fn panel<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.hairline))
        .corner_radius(crate::theme::r::PANEL)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            add(ui)
        })
        .inner
}

/// One row of a panel, with a line above it when it is not the first.
fn panel_row(ui: &mut Ui, first: bool, add: impl FnOnce(&mut Ui)) {
    if !first {
        hline(ui);
    }
    Frame::new().inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 3.0;
        add(ui);
    });
}

/// The answer's list, without drawing anything.
fn quiet_list(st: &mut State, path: &str, key: &str) -> Vec<Value> {
    ask(st, path, Duration::from_secs(30)).map(|v| list_of(&v, key).to_vec()).unwrap_or_default()
}

/// The disks and shared folders the router has, for the cards of what is missing.
fn facts(st: &mut State) -> [(&'static str, String); 2] {
    let disks = quiet_list(st, "/api/disks", "disks");
    let roots = quiet_list(st, "/api/files/roots", "roots");
    let names: Vec<&str> = roots.iter().map(|r| word(r, "name")).collect();
    let folders = if names.is_empty() { tr("None") } else { names.join(", ") };
    [("Disks", disks.len().to_string()), ("Shared folders", folders)]
}

/// The mount a shared folder is on: (disk, mount), the longest mount point that holds it.
fn mount_under<'a>(disks: &'a [Value], path: &str) -> Option<(&'a Value, &'a Value)> {
    disks
        .iter()
        .flat_map(|d| list_of(d, "mounts").iter().map(move |m| (d, m)))
        .filter(|(_, m)| std::path::Path::new(path).starts_with(word(m, "point")))
        .max_by_key(|(_, m)| word(m, "point").len())
}

/// Used bytes, all bytes and the part used of one mount.
fn used_of(mount: &Value) -> Option<(u64, u64, f32)> {
    let (total, free) = (mount["total"].as_u64().filter(|t| *t > 0)?, mount["free"].as_u64()?);
    let used = total.saturating_sub(free);
    Some((used, total, used as f32 / total as f32))
}

/// How much is used, the percent at the right, and the bar.
fn usage_bar(ui: &mut Ui, mount: &Value) {
    let p = pal(ui);
    let Some((used, total, part)) = used_of(mount) else { return };
    let color = if part > 0.9 { p.warn } else { p.blue };
    ui.horizontal(|ui| {
        ui.label(raw(trf("{} of {} used", &[&size_text(Some(used)), &size_text(Some(total))]), fs::SM, p.ink));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(raw(format!("{:.1}%", part * 100.0), fs::SM, color));
        });
    });
    progress(ui, part, color, 4.0);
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
            2 => disks::wake(ui, st),
            3 => disks::smart(ui, st),
            4 => samba(ui, st),
            _ => disks::usage(ui, st),
        }
    });
    dialogs(ui.ctx(), st);
}

/// Picks another shared folder.
fn choose_root(st: &mut State, i: usize) {
    if st.drive.root != i {
        st.drive.root = i;
        st.drive.dir.clear();
        st.drive.scan_dir.clear();
        st.drive.picked.clear();
    }
}

/// The shared folders as cards with the space of their disks; the chosen one.
fn roots(ui: &mut Ui, st: &mut State) -> Option<Value> {
    let answer = ask(st, "/api/files/roots", Duration::from_secs(30));
    let known = if matches!(&answer, Ok(v) if v["available"] != false) { Vec::new() } else { facts(st).into_iter().take(1).collect() };
    let v = ready(ui, answer, "No shared folders yet", &known)?;
    let list = list_of(&v, "roots").to_vec();
    st.drive.root = st.drive.root.min(list.len().saturating_sub(1));
    let disks = quiet_list(st, "/api/disks", "disks");
    let gap = 12.0;
    let columns = if ui.available_width() >= 640.0 { list.len().clamp(1, 3) } else { 1 };
    let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
    for (row, chunk) in list.chunks(columns).enumerate() {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (i, root) in chunk.iter().enumerate() {
                let at = row * columns + i;
                ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if root_card(ui, root, &disks, at == st.drive.root) {
                        choose_root(st, at);
                    }
                });
            }
        });
    }
    ui.add_space(4.0);
    list.get(st.drive.root).cloned()
}

/// One shared folder: its name, its path, and how full its disk is. True when clicked.
fn root_card(ui: &mut Ui, root: &Value, disks: &[Value], chosen: bool) -> bool {
    let p = pal(ui);
    let frame = Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, if chosen { p.blue } else { p.hairline }))
        .corner_radius(crate::theme::r::PANEL)
        .inner_margin(Margin::symmetric(16, 10));
    let shown = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(40.0);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
            icons::draw(ui.painter(), Icon::Folder, r.shrink(4.0), if chosen { p.blue } else { p.ink3 });
            let bar = if ui.available_width() > 320.0 { 200.0 } else { 0.0 };
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - bar - 8.0).max(60.0));
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(egui::Label::new(raw(word(root, "name"), fs::BASE, if chosen { p.blue } else { p.ink }).strong()).truncate().selectable(false));
                ui.add(egui::Label::new(raw(word(root, "path"), fs::XS, p.ink3)).truncate().selectable(false));
            });
            if let Some((_, mount)) = mount_under(disks, word(root, "path")).filter(|_| bar > 0.0) {
                ui.vertical(|ui| usage_bar(ui, mount));
            }
        });
    });
    let resp = ui.interact(shown.response.rect, ui.scope_id().with(("root", word(root, "name"))), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, word(root, "name")));
    focus_ring(ui, shown.response.rect, f32::from(crate::theme::r::PANEL), &resp);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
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

fn list_path(st: &State, root: &str) -> String {
    let v = &st.drive;
    format!("/api/files/list?root={}&path={}&hidden={}&r={}", encode(root), encode(&v.dir.join("/")), u8::from(v.hidden), v.round)
}

fn files(ui: &mut Ui, st: &mut State) {
    let Some(root) = roots(ui, st) else { return };
    let name = word(&root, "name").to_string();
    let answer = ask(st, &list_path(st, &name), NEVER);
    if matches!(&answer, Ok(v) if v["available"] == false) || matches!(&answer, Err(Some(_))) {
        crumbs(ui, &name, &mut st.drive.dir);
        ready(ui, answer, "This folder cannot be listed", &[]);
        return;
    }
    let listed = answer.ok();
    let writable = listed.as_ref().is_some_and(|v| v["readOnly"] != true);
    let count = listed.as_ref().map(|v| list_of(v, "entries").len());
    panel(ui, |ui| {
        panel_row(ui, true, |ui| toolbar(ui, st, &name, count, writable));
        files_body(ui, st, &name, listed, writable);
    });
}

/// The way, the count, and what can be done with the folder: at the right edge where there is room.
fn toolbar(ui: &mut Ui, st: &mut State, name: &str, count: Option<usize>, writable: bool) {
    let p = pal(ui);
    let wide = ui.available_width() >= 900.0;
    let dir = st.drive.dir.join("/");
    let part = |ui: &mut Ui, st: &mut State, k: usize| match k {
        0 => {
            search_field(ui, &mut st.drive.search, "Filter by file name", 220.0);
        }
        1 => {
            checkbox(ui, &mut st.drive.hidden, "Show hidden files");
        }
        2 => {
            seg(ui, &mut st.drive.sort, &["Name", "Size", "Modified"], false);
        }
        3 => {
            if icon_action(ui, Icon::Refresh, Variant::Secondary, "Refresh").clicked() {
                st.drive.round += 1;
            }
        }
        4 => {
            ui.add_enabled_ui(writable, |ui| {
                if button(ui, "New folder", false).clicked() {
                    st.drive.text.clear();
                    st.drive.ask = Some(Ask::NewFolder);
                }
            });
        }
        _ => {
            if st.web {
                ui.add_enabled_ui(writable, |ui| {
                    if button(ui, "Upload", true).clicked() {
                        transfer::pick_and_upload(&mut st.drive.transfers, name, &dir);
                    }
                });
            }
        }
    };
    let way = |ui: &mut Ui, st: &mut State| {
        if crumbs(ui, name, &mut st.drive.dir) {
            st.drive.picked.clear();
        }
        if let Some(n) = count {
            ui.label(raw(trf("Items: {}", &[&n.to_string()]), fs::SM, p.ink3));
        }
    };
    if wide {
        ui.horizontal(|ui| {
            way(ui, st);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| (0..6).rev().for_each(|k| part(ui, st, k)));
        });
    } else {
        ui.horizontal(|ui| way(ui, st));
        ui.horizontal_wrapped(|ui| (0..6).for_each(|k| part(ui, st, k)));
    }
}

/// Under the toolbar: uploading from a computer, the selection, and the entries.
fn files_body(ui: &mut Ui, st: &mut State, name: &str, listed: Option<Value>, writable: bool) {
    let p = pal(ui);
    let name = name.to_string();
    let dir = st.drive.dir.join("/");
    // a computer has paths: typed here, or files dropped on the window
    if !st.web && writable {
        #[cfg(not(target_arch = "wasm32"))]
        let dropped: Vec<std::path::PathBuf> = ui.ctx().input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        #[cfg(target_arch = "wasm32")]
        let dropped: Vec<std::path::PathBuf> = Vec::new();
        let mut send_these = dropped;
        panel_row(ui, false, |ui| {
            ui.horizontal(|ui| {
                text_input(ui, &mut st.drive.local, "Path of a file on this computer, or drop files here", 420.0, false);
                if button(ui, "Upload", true).clicked() && !st.drive.local.trim().is_empty() {
                    send_these.push(st.drive.local.trim().into());
                    st.drive.local.clear();
                }
            });
        });
        if !send_these.is_empty() && !st.sample {
            st.drive.transfers.upload(&st.agent_url, &st.agent_pass, &name, &dir, send_these);
        }
    }
    if let Some(busy) = st.drive.transfers.busy() {
        panel_row(ui, false, |ui| muted(ui, &busy));
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
    let Some(v) = listed else {
        panel_row(ui, false, |ui| muted(ui, "Loading…"));
        return;
    };
    if v["readOnly"] == true {
        panel_row(ui, false, |ui| {
            ui.label(rt("Read-only folder", fs::SM, p.warn));
        });
    }
    if v["partial"] == true {
        panel_row(ui, false, |ui| {
            ui.label(rt("The folder is very large, only a part of it is shown.", fs::SM, p.warn));
        });
    }
    let entries = list_of(&v, "entries");
    // what is not listed (hidden again, gone) must not be deleted or moved unseen
    st.drive.picked.retain(|n| entries.iter().any(|e| word(e, "name") == n));
    let picked: Vec<String> = entries.iter().map(|e| word(e, "name").to_string()).filter(|n| st.drive.picked.contains(n)).collect();
    if !picked.is_empty() {
        panel_row(ui, false, |ui| { ui.horizontal_wrapped(|ui| {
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
        }); });
    }
    hline(ui);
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
    let widths = [28.0, (ui.available_width() - 292.0).max(160.0), 90.0, 150.0];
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

fn samba(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    let answer = ask(st, "/api/samba", Duration::from_secs(10));
    let there = matches!(&answer, Ok(v) if v["available"] != false);
    let mut add = false;
    kit::section_head(ui, "Network shares", "", |ui| {
        if there {
            add = button(ui, "Add share", true).clicked();
        }
    });
    if add {
        st.drive.share = Share::default();
        st.drive.ask = Some(Ask::Share);
    }
    let known = if there { Vec::new() } else { facts(st).to_vec() };
    let Some(v) = ready(ui, answer, "Network shares are not available", &known) else { return };
    let shares = list_of(&v, "shares");
    let connected = v["sessions"].as_array().map_or_else(|| "—".into(), |s| s.len().to_string());
    ui.label(raw(trf("{} shared folders / {} connected", &[&shares.len().to_string(), &connected]), fs::BASE, p.ink));
    ui.add_space(4.0);
    if shares.is_empty() {
        card(ui, |ui| empty_state(ui, Icon::Folder, "Nothing is shared yet.", None));
    } else {
        panel(ui, |ui| {
            for (i, s) in shares.iter().enumerate() {
                panel_row(ui, i == 0, |ui| share_row(ui, st, s));
            }
        });
    }
    ui.add_space(16.0);
    kit::section_head(ui, "Connected now", "", |_| {});
    panel(ui, |ui| {
        if v["sessions"].is_null() {
            panel_row(ui, true, |ui| muted(ui, "—"));
        } else if list_of(&v, "sessions").is_empty() {
            panel_row(ui, true, |ui| muted(ui, "Nobody is connected."));
        }
        for (i, s) in list_of(&v, "sessions").iter().enumerate() {
            panel_row(ui, i == 0, |ui| {
                ui.label(raw(word(s, "ip"), fs::BASE, p.ink));
                ui.label(raw(trf("Connections: {}", &[&s["connections"].as_u64().unwrap_or(0).to_string()]), fs::SM, p.ink3).monospace());
            });
        }
    });
}

/// Name and kind of access above the path; edit and delete at the right.
fn share_row(ui: &mut Ui, st: &mut State, s: &Value) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - 150.0).max(120.0));
            ui.horizontal_wrapped(|ui| {
                ui.label(raw(word(s, "name"), fs::BASE, p.ink).strong());
                let access = if s["readOnly"] == true { "Read-only" } else { "Read and write" };
                badge(ui, access, p.ink2, p.track);
                if s["guest"] == true {
                    badge(ui, "Guests", p.warn, p.track);
                }
            });
            let users = word(s, "users");
            let path = if users.is_empty() { word(s, "path").to_string() } else { format!("{} ({users})", word(s, "path")) };
            ui.add(egui::Label::new(raw(path, fs::SM, p.ink3).monospace()).truncate());
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if button_as(ui, "Delete", Variant::Danger).clicked() {
                st.drive.ask = Some(Ask::Unshare(word(s, "id").into(), word(s, "name").into()));
            }
            if button(ui, "Edit", false).clicked() {
                st.drive.share = Share { id: word(s, "id").into(), name: word(s, "name").into(), path: word(s, "path").into(), users: word(s, "users").into(), read_only: s["readOnly"] == true, guest: s["guest"] == true };
                st.drive.ask = Some(Ask::Share);
            }
        });
    });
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
                if let Some(v) = ready(ui, answer, "No preview", &[]) {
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
