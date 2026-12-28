//! The tabs about the disks themselves: space and folder sizes, sleep and wake-ups, SMART.
use super::*;
use egui::{pos2, Color32, Rect, StrokeKind};

/// What a disk is, by its name and whether it spins.
fn kind(disk: &Value) -> &'static str {
    if word(disk, "name").starts_with("mmcblk") {
        "SD card"
    } else if disk["rotational"] == true {
        "Hard disk"
    } else {
        "SSD"
    }
}

/// A small line drawing of the drive: a platter, a memory card or a stick with chips.
fn drawing(ui: &mut Ui, kind: &str) {
    let p = pal(ui);
    let size = match kind {
        "Hard disk" => vec2(60.0, 42.0),
        "SD card" => vec2(30.0, 40.0),
        _ => vec2(100.0, 28.0),
    };
    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    let line = Stroke::new(1.0, p.ink3.gamma_multiply(0.8));
    let at = |x: f32, y: f32| pos2(r.left() + x, r.top() + y);
    let chip = |x: f32, y: f32, w: f32, h: f32| {
        painter.rect_stroke(Rect::from_min_size(at(x, y), vec2(w, h)), 2.0, line, StrokeKind::Inside);
    };
    match kind {
        "Hard disk" => {
            chip(0.0, 0.0, 60.0, 42.0);
            for radius in [16.0, 9.0, 3.0] {
                painter.circle_stroke(at(23.0, 21.0), radius, line);
            }
            painter.circle_stroke(at(48.0, 31.0), 4.0, line);
            painter.line_segment([at(45.0, 29.0), at(30.0, 16.0)], line);
        }
        "SD card" => {
            let outline = vec![at(0.5, 0.5), at(21.0, 0.5), at(29.5, 9.0), at(29.5, 39.5), at(0.5, 39.5), at(0.5, 0.5)];
            painter.add(egui::Shape::line(outline, line));
            for i in 0..4 {
                let x = 4.0 + 5.0 * i as f32;
                painter.line_segment([at(x, 4.0), at(x, 11.0)], line);
            }
            chip(5.0, 18.0, 20.0, 15.0);
        }
        _ => {
            chip(6.0, 0.0, 94.0, 28.0);
            for i in 0..6 {
                let y = 5.0 + 3.6 * i as f32;
                painter.line_segment([at(0.0, y), at(6.0, y)], line);
            }
            chip(14.0, 6.0, 16.0, 16.0);
            chip(38.0, 4.0, 24.0, 20.0);
            chip(68.0, 4.0, 24.0, 20.0);
        }
    }
}

/// One drive bay. Returns what was pressed: (the card, "Files").
fn bay(ui: &mut Ui, d: &Value, chosen: bool, has_files: bool) -> (bool, bool) {
    let p = pal(ui);
    let mut files = false;
    let shown = Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, if chosen { p.blue } else { p.hairline }))
        .corner_radius(crate::theme::r::PANEL)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - 112.0).max(120.0));
                    ui.horizontal(|ui| {
                        ui.label(raw(word(d, "name"), fs::BASE, if chosen { p.blue } else { p.ink }).strong());
                        match word(d, "state") {
                            "standby" => badge(ui, "Spun down", p.ink2, p.track),
                            "active" => badge(ui, "Spinning", p.ok, p.track),
                            _ => {}
                        }
                    });
                    let mut about = vec![tr(kind(d)), size_text(d["size"].as_u64())];
                    about.extend(Some(word(d, "model").to_string()).filter(|m| !m.is_empty()));
                    ui.add(egui::Label::new(raw(about.join(" · "), fs::XS, p.ink3)).truncate());
                    if let (Some(r), Some(w)) = (d["read"].as_u64(), d["written"].as_u64()) {
                        ui.add(egui::Label::new(raw(trf("Read {}, written {} since start", &[&size_text(Some(r)), &size_text(Some(w))]), fs::XS, p.ink3)).truncate());
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| drawing(ui, kind(d)));
            });
            let mounts = list_of(d, "mounts");
            if mounts.is_empty() {
                ui.add_space(4.0);
                muted(ui, "Not mounted");
            }
            for m in mounts {
                ui.add_space(4.0);
                usage_bar(ui, m);
            }
            ui.add_space(4.0);
            hline(ui);
            ui.horizontal(|ui| {
                ui.set_min_height(20.0);
                let points: Vec<&str> = mounts.iter().map(|m| word(m, "point")).collect();
                ui.add(egui::Label::new(raw(points.join("  "), fs::XS, p.ink3)).truncate());
                if has_files {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| files = link(ui, "Files").clicked());
                }
            });
        });
    let card = ui.interact(shown.response.rect, ui.scope_id().with(("bay", word(d, "name"))), Sense::hover());
    let clicked = has_files && !files && card.hovered() && ui.input(|i| i.pointer.primary_clicked());
    (clicked, files)
}

/// The drives side by side; a click picks the shared folder on it.
fn bays(ui: &mut Ui, st: &mut State, disks: &[Value], roots: &[Value]) {
    let p = pal(ui);
    let mounts = disks.iter().flat_map(|d| list_of(d, "mounts")).filter_map(used_of);
    let (used, total) = mounts.fold((0u64, 0u64), |a, m| (a.0.saturating_add(m.0), a.1.saturating_add(m.1)));
    kit::section_head(ui, "Drive bays", &trf("Disks: {}", &[&disks.len().to_string()]), |ui| {
        if total > 0 {
            ui.label(raw(trf("{} of {} used", &[&size_text(Some(used)), &size_text(Some(total))]), fs::SM, p.ink3));
        }
    });
    let gap = 16.0;
    let columns = if ui.available_width() >= 720.0 { 2 } else { 1 };
    let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
    let chosen = roots.get(st.drive.root).and_then(|r| mount_under(disks, word(r, "path"))).map(|(d, _)| word(d, "name"));
    for row in disks.chunks(columns) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for d in row {
                let name = word(d, "name");
                let root = roots.iter().position(|r| mount_under(disks, word(r, "path")).is_some_and(|(on, _)| word(on, "name") == name));
                ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (clicked, files) = bay(ui, d, chosen == Some(name), root.is_some());
                    if let Some(i) = root.filter(|_| clicked || files) {
                        choose_root(st, i);
                        if files {
                            st.tab[st.module.idx()] = 1;
                        }
                    }
                });
            }
        });
        ui.add_space(8.0);
    }
}

pub(super) fn usage(ui: &mut Ui, st: &mut State) {
    let answer = ask(st, "/api/disks", Duration::from_secs(30));
    let roots = quiet_list(st, "/api/files/roots", "roots");
    if matches!(&answer, Ok(v) if v["available"] != false) {
        let v = answer.unwrap_or_default();
        bays(ui, st, list_of(&v, "disks"), &roots);
    } else {
        kit::section_head(ui, "Drive bays", "", |_| {});
        let known = facts(st);
        ready(ui, answer, "No disks to show", &known[1..]);
    }
    ui.add_space(16.0);
    folder_sizes(ui, st);
}

/// The colour of the n-th entry, in the stacked bar and at its row.
fn shade(blue: Color32, i: usize) -> Color32 {
    blue.gamma_multiply(1.0 - 0.15 * (i % 5) as f32)
}

fn folder_sizes(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    let answer = ask(st, "/api/files/roots", Duration::from_secs(30));
    let there = matches!(&answer, Ok(v) if v["available"] != false && !list_of(v, "roots").is_empty());
    if !there {
        kit::section_head(ui, "Folder space analysis", "", |_| {});
        let disks = quiet_list(st, "/api/disks", "disks");
        ready(ui, answer, "No shared folders yet", &[("Disks", disks.len().to_string())]);
        return;
    }
    let v = answer.unwrap_or_default();
    let list = list_of(&v, "roots");
    st.drive.root = st.drive.root.min(list.len().saturating_sub(1));
    let name = word(&list[st.drive.root], "name").to_string();
    let path = st.drive.scan_dir.join("/");
    let scan = ask(st, &format!("/api/disks/usage?root={}&path={}", encode(&name), encode(&path)), Duration::from_secs(2));
    let now = scan.as_ref().ok().filter(|v| v["available"] != false);
    let (mut stop, mut start) = (false, false);
    let mut picked = st.drive.root;
    kit::section_head(ui, "Folder space analysis", "", |ui| {
        if let Some(v) = now {
            if v["running"] == true {
                stop = button(ui, "Stop", false).clicked();
                muted(ui, &trf("Scanning… {} entries", &[&v["files"].as_u64().unwrap_or(0).to_string()]));
            } else {
                start = ui.add_enabled_ui(v["busy"] != true, |ui| button(ui, "Scan", true)).inner.clicked();
            }
        }
        if list.len() > 1 {
            let names: Vec<&str> = list.iter().map(|r| word(r, "name")).collect();
            seg_raw(ui, &mut picked, &names);
        }
    });
    choose_root(st, picked);
    if stop {
        send(st, "/api/disks/usage/stop", json!({}), None);
    }
    if start {
        if now.is_some_and(|v| v["spinning"] == true) {
            st.drive.ask = Some(Ask::Scan);
        } else {
            send(st, "/api/disks/usage", json!({"root": name, "path": path}), None);
        }
    }
    let Some(v) = ready(ui, scan, "Folder sizes cannot be read", &[]) else { return };
    let result = v["result"].clone();
    ui.horizontal(|ui| {
        crumbs(ui, &name, &mut st.drive.scan_dir);
        if !result.is_null() {
            let partial = if result["partial"] == true { tr("incomplete") } else { String::new() };
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(raw(format!("{} · {} {partial}", size_text(result["total"].as_u64()), date(result["at"].as_i64().unwrap_or(0))), fs::SM, p.ink3));
            });
        }
    });
    if result.is_null() {
        card(ui, |ui| empty_state(ui, Icon::Folder, "Not scanned yet.", None));
        return;
    }
    let entries = list_of(&result, "entries");
    let total = result["total"].as_u64().unwrap_or(0).max(1);
    stacked(ui, entries, total);
    ui.add_space(6.0);
    panel(ui, |ui| {
        let bar = if ui.available_width() > 640.0 { 220.0 } else { 90.0 };
        let widths = [20.0, (ui.available_width() - 24.0 - 20.0 - bar - 90.0 - 60.0).max(120.0), bar, 90.0, 60.0];
        for (i, e) in entries.iter().enumerate() {
            let bytes = e["bytes"].as_u64().unwrap_or(0);
            let part = bytes as f32 / total as f32;
            let folder = e["dir"] == true;
            let row = table_row(ui, i, &widths, |ui, c| match c {
                0 => dot(ui, shade(p.blue, i)),
                1 => {
                    let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                    icons::draw(ui.painter(), if folder { Icon::Folder } else { Icon::File }, r.shrink(1.0), if folder { p.blue } else { p.ink3 });
                    ui.add(egui::Label::new(raw(word(e, "name"), fs::BASE, p.ink)).truncate().selectable(false));
                }
                2 => progress(ui, part, shade(p.blue, i), 5.0),
                3 => {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(raw(size_text(Some(bytes)), fs::SM, p.ink)));
                }
                _ => {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(raw(format!("{:.0}%", part * 100.0), fs::SM, p.ink3)));
                }
            });
            if row.clicked() && folder {
                st.drive.scan_dir.push(word(e, "name").to_string());
            }
        }
    });
}

/// One bar with the entries side by side, each as wide as its part.
fn stacked(ui: &mut Ui, entries: &[Value], total: u64) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 10.0), Sense::hover());
    ui.painter().rect_filled(r, 5.0, p.track);
    let mut x = r.left();
    for (i, e) in entries.iter().enumerate() {
        let w = (r.width() * (e["bytes"].as_u64().unwrap_or(0) as f32 / total as f32)).min(r.right() - x);
        if w >= 1.0 {
            ui.painter().rect_filled(Rect::from_min_size(pos2(x, r.top()), vec2(w - 0.5, r.height())), 3.0, shade(p.blue, i));
            x += w;
        }
    }
}

const IDLE: [u64; 7] = [5, 10, 15, 20, 30, 60, 120];

pub(super) fn wake(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    let sleep = ask(st, "/api/disks/sleep", Duration::from_secs(30));
    let report = ask(st, "/api/disks/wake", Duration::from_secs(10));
    kit::section_head(ui, "Sleep & wake", "", |_| {});
    let hard = quiet_list(st, "/api/disks", "disks").iter().filter(|d| d["rotational"] == true).count();
    if let Some(v) = ready(ui, sleep, "Disk sleep is not available", &[("Hard disks", hard.to_string())]) {
        sleep_form(ui, st, &v);
    }
    ui.add_space(16.0);
    kit::section_head(ui, "Wake log", "", |_| {});
    let Some(v) = ready(ui, report, "No wake log", &[]) else { return };
    let now = v["now"].as_u64().unwrap_or(0);
    if list_of(&v, "disks").is_empty() {
        card(ui, |ui| empty_state(ui, Icon::Clock, "No hard disk is watched for wake-ups.", None));
    }
    for d in list_of(&v, "disks") {
        panel(ui, |ui| {
            panel_row(ui, true, |ui| {
                ui.horizontal(|ui| {
                    ui.label(raw(word(d, "disk"), fs::BASE, p.ink).strong());
                    if let Some(at) = d["lastIo"].as_u64() {
                        muted(ui, &trf("Last read or write {}", &[&ago(now.saturating_sub(at))]));
                    }
                });
            });
            if list_of(d, "events").is_empty() {
                panel_row(ui, false, |ui| muted(ui, "No wake-ups since start"));
            }
            for e in list_of(d, "events") {
                panel_row(ui, false, |ui| event(ui, e));
            }
        });
        ui.add_space(8.0);
    }
}

/// The settings of hd-idle: how long a disk may rest before it is stopped.
fn sleep_form(ui: &mut Ui, st: &mut State, v: &Value) {
    let p = pal(ui);
    let now = v["idleMinutes"].as_u64().unwrap_or(10);
    let mut form = st.drive.sleep.unwrap_or((v["enabled"] == true, IDLE.iter().position(|m| *m >= now).unwrap_or(1)));
    let before = form;
    let running = v["running"] == true;
    ui.horizontal(|ui| {
        status_dot(ui, if running { Tone::Ok } else { Tone::Off });
        muted(ui, if running { "The service hd-idle is running." } else { "The service hd-idle is not running." });
    });
    let mut save = false;
    panel(ui, |ui| {
        panel_row(ui, true, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(crate::theme::CTRL_H);
                ui.label(rt("Hard disk auto sleep", fs::BASE, p.ink).strong());
                ui.label(raw(word(v, "disk"), fs::SM, p.ink3).monospace());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    save = button(ui, "Save", true).clicked();
                    toggle(ui, &mut form.0, "Sleep when idle").on_hover_text(tr("Sleep when idle"));
                    let labels: Vec<String> = IDLE.iter().map(|m| trf("{} min", &[&m.to_string()])).collect();
                    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
                    select(ui, "idle", &mut form.1, &labels, 80.0);
                    muted(ui, "Idle time before sleep");
                });
            });
        });
    });
    if save {
        send(st, "/api/disks/sleep", json!({"enabled": form.0, "idleMinutes": IDLE[form.1]}), None);
        st.drive.sleep = None;
    } else if form != before {
        st.drive.sleep = Some(form);
    }
}

/// One wake-up: when and by whom at the left, how much was read and written at the right.
fn event(ui: &mut Ui, e: &Value) {
    let p = pal(ui);
    let holders: Vec<&str> = list_of(e, "holders").iter().filter_map(Value::as_str).collect();
    let mut who = Vec::new();
    if !holders.is_empty() {
        who.push(trf("Used by {}", &[&holders.join(", ")]));
    }
    if e["guessed"] == true {
        who.push(tr("estimated"));
    }
    if e["ours"] == true {
        who.push(tr("folder size scan"));
    }
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(raw(date(e["at"].as_i64().unwrap_or(0)), fs::BASE, p.ink).monospace());
            if !who.is_empty() {
                ui.label(raw(who.join(" · "), fs::SM, p.ink3));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            ui.label(raw(trf("{} read, {} written", &[&size_text(e["readBytes"].as_u64()), &size_text(e["writeBytes"].as_u64())]), fs::SM, p.ink2));
        });
    });
}

pub(super) fn smart(ui: &mut Ui, st: &mut State) {
    let p = pal(ui);
    let answer = ask(st, "/api/disks", Duration::from_secs(30));
    if !matches!(&answer, Ok(v) if v["available"] != false) {
        kit::section_head(ui, "SMART health", "", |_| {});
        ready(ui, answer, "No SMART readings", &[("Disks", "0".into())]);
        return;
    }
    let v = answer.unwrap_or_default();
    let disks = list_of(&v, "disks");
    let names: Vec<&str> = disks.iter().map(|d| word(d, "name")).collect();
    st.drive.disk = st.drive.disk.min(names.len().saturating_sub(1));
    kit::section_head(ui, "SMART health", "", |ui| {
        seg_raw(ui, &mut st.drive.disk, &names);
    });
    let Some(disk) = disks.get(st.drive.disk) else { return };
    let mut known = vec![("Model", word(disk, "model").to_string()), ("Size", size_text(disk["size"].as_u64())), ("Type", tr(kind(disk)))];
    known.retain(|f| !f.1.is_empty());
    let answer = ask(st, &format!("/api/disks/smart?disk={}", encode(word(disk, "name"))), Duration::from_secs(60));
    let Some(v) = ready(ui, answer, "SMART could not be read", &known) else { return };
    if let Some(note) = smart_note(word(&v, "state")) {
        ui.label(rt(note, fs::BASE, p.ink2));
    }
    if let Some(at) = v["readAt"].as_i64() {
        muted(ui, &trf("Read at {}", &[&date(at)]));
    }
    let attrs = list_of(&v, "attrs");
    if attrs.is_empty() {
        card(ui, |ui| {
            for (label, value) in &known {
                kv(ui, label, raw_val(ui, value.as_str()));
            }
        });
        return;
    }
    // an NVMe disk tells only names and raw values
    let table = attrs.iter().any(|a| a["value"].is_string());
    let columns: &[(&str, &str, f32)] = if table {
        &[("name", "Attribute", 0.0), ("value", "Value", 70.0), ("worst", "Worst", 70.0), ("thresh", "Threshold", 70.0), ("raw", "Raw", 130.0)]
    } else {
        &[("name", "Attribute", 0.0), ("raw", "Raw", 180.0)]
    };
    let fixed: f32 = columns.iter().map(|c| c.2).sum();
    panel(ui, |ui| {
        let widths: Vec<f32> = columns.iter().map(|c| if c.2 > 0.0 { c.2 } else { (ui.available_width() - 24.0 - fixed).max(180.0) }).collect();
        let header: Vec<(&str, f32)> = columns.iter().zip(&widths).map(|(c, w)| (c.1, *w)).collect();
        table_header(ui, &header);
        for (i, a) in attrs.iter().enumerate() {
            let color = if a["failed"] == true { p.bad } else { p.ink };
            table_row(ui, i, &widths, |ui, c| {
                let text = a[columns[c].0].as_str().unwrap_or("—");
                let text = raw(text, fs::SM, color);
                ui.label(if c == 0 { text } else { text.monospace() });
            });
        }
    });
}
