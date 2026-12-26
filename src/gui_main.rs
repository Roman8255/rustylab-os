mod i18n;
mod icons;
mod pages;
mod search;
mod sim;
mod theme;
mod widgets;

use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, UiBuilder};
use icons::Icon;
use sim::Sim;
use std::sync::Arc;
use theme::pal;
use widgets::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Module { Overview, Topology, Clients, Hardware, Timeline, Proxy, Policy, Speed, Docker, Drive, Console, Settings }

impl Module {
    pub const ALL: [Module; 12] = [
        Module::Overview, Module::Topology, Module::Clients, Module::Hardware, Module::Timeline, Module::Proxy,
        Module::Policy, Module::Speed, Module::Docker, Module::Drive, Module::Console, Module::Settings,
    ];
    pub fn idx(self) -> usize { Module::ALL.iter().position(|m| *m == self).unwrap() }
    pub fn name(self) -> &'static str {
        match self {
            Module::Overview => "Overview", Module::Topology => "Topology & floor plan", Module::Clients => "Network clients",
            Module::Hardware => "Hardware & radio", Module::Timeline => "Time machine", Module::Proxy => "Proxy & routing",
            Module::Policy => "Security & policy", Module::Speed => "Speed test", Module::Docker => "Containers",
            Module::Drive => "Shared storage", Module::Console => "Console", Module::Settings => "Gateway settings",
        }
    }
    pub fn tabs(self) -> &'static [&'static str] {
        match self {
            Module::Overview => &["Overview"],
            Module::Topology => &["Topology", "Floor plan"],
            Module::Clients => &["Network clients", "Bluetooth"],
            Module::Hardware => &["Ports & hardware", "Radio & channels"],
            Module::Timeline => &["Time machine"],
            Module::Proxy => &["Global flow", "Routing policy", "Live connections"],
            Module::Policy => &["Zone matrix", "Policy table", "Device limits"],
            Module::Speed => &["Instant test"],
            Module::Docker => &["Containers"],
            Module::Drive => &["Shared storage"],
            Module::Console => &["Console"],
            Module::Settings => &["Gateway settings"],
        }
    }
    pub fn icon(self) -> Icon {
        match self {
            Module::Overview => Icon::Home, Module::Topology => Icon::Topology, Module::Clients => Icon::Laptop,
            Module::Hardware => Icon::Cpu, Module::Timeline => Icon::Clock, Module::Proxy => Icon::Globe,
            Module::Policy => Icon::Shield, Module::Speed => Icon::Gauge, Module::Docker => Icon::Box,
            Module::Drive => Icon::Disk, Module::Console => Icon::Grid, Module::Settings => Icon::Gear,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpeedPhase {
    Idle,
    /// `live` is the speed right now; a router does not tell it, its WAN counters do.
    Running { router: bool, part: speedtest::Part, live: Option<f32> },
    /// `place` is the router's name, or `None` for this computer.
    Done { place: Option<String>, report: speedtest::Report },
    Failed(String),
}

/// Where the speed test runs (`State::speed_where`).
pub const SPEED_WHERE: [&str; 3] = ["Automatic", "Router", "This computer"];

pub struct State {
    pub module: Module,
    pub tab: [usize; 12],
    pub dark: bool,
    pub theme_pref: usize,
    pub live: bool,
    pub search_open: bool,
    pub search: String,
    pub search_sel: usize,
    pub settings_focus: Option<usize>,
    pub lang: usize,
    pub ov_wan: usize,
    pub ov_band: usize,
    pub cl_filter: usize,
    pub cl_query: String,
    pub cl_sel: Option<usize>,
    pub proxy_chart: usize,
    pub dk_sel: usize,
    pub dr_path: Vec<&'static str>,
    pub speed: SpeedPhase,
    pub speed_where: usize,
    pub speed_start: bool,
    /// Why the router could not run the test and this computer did.
    pub speed_note: Option<String>,
    pub toast: Option<(String, f64)>,
    pub confirm: Option<(String, usize)>,
    pub tl_pos: f32,
    pub zone: [[bool; 4]; 4],
    pub notify: [bool; 4],
    pub gw_name: String,
    pub tokens: Vec<(String, String)>,
    pub docker_filter: String,
    pub conn_query: String,
    pub ow_url: String,
    pub ow_user: String,
    pub ow_pass: String,
    pub ow_dev: String,
    pub ow_status: String,
    pub ow_connect: Option<bool>,
    pub ow_ok: Option<bool>,
    pub cmds: Vec<openwrt::Cmd>,
    pub rail_open: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            module: Module::Overview, tab: [0; 12], dark: false, theme_pref: 1, live: true,
            search_open: false, search: String::new(), search_sel: 0, settings_focus: None, lang: 0, ov_wan: 0, ov_band: 0, cl_filter: 0, cl_query: String::new(),
            cl_sel: None, proxy_chart: 0, dk_sel: 0, dr_path: vec![], speed: SpeedPhase::Idle, speed_where: 0,
            speed_start: false, speed_note: None, toast: None, confirm: None, tl_pos: 1.0,
            zone: [[true, true, true, true], [false, true, true, true], [false, false, true, true], [false, false, false, true]],
            notify: [true, true, false, true], gw_name: "RustyLab".into(),
            tokens: vec![("Dashboard widget".into(), "read-only · 30 days".into()), ("Automation script".into(), "read + control · 7 days".into())],
            docker_filter: String::new(), conn_query: String::new(),
            ow_url: std::env::var("RUSTYLAB_OPENWRT_URL").unwrap_or_else(|_| "http://192.168.1.1".into()),
            ow_user: std::env::var("RUSTYLAB_OPENWRT_USER").unwrap_or_else(|_| "root".into()),
            ow_pass: std::env::var("RUSTYLAB_OPENWRT_PASS").unwrap_or_default(),
            ow_dev: std::env::var("RUSTYLAB_OPENWRT_WAN").unwrap_or_else(|_| "eth0".into()),
            ow_status: "Not connected. Showing sample data.".into(), ow_connect: None, ow_ok: None, cmds: Vec::new(), rail_open: false,
        }
    }
}

impl State {
    pub fn go(&mut self, m: Module, tab: usize) {
        self.module = m;
        self.tab[m.idx()] = tab;
    }
    /// Takes in news of a running speed test. True: the router could not do it, so measure
    /// from this computer instead.
    pub fn on_speed(&mut self, e: speedtest::Event) -> bool {
        let SpeedPhase::Running { router, .. } = self.speed else { return false };
        match e {
            speedtest::Event::Progress(part, live) => self.speed = SpeedPhase::Running { router, part, live },
            speedtest::Event::Done(Ok(report)) => self.speed = SpeedPhase::Done { place: router.then(|| self.gw_name.clone()), report },
            speedtest::Event::Done(Err(e)) if router && self.speed_where == 0 => {
                self.speed_note = Some(e);
                return true;
            }
            speedtest::Event::Done(Err(e)) => self.speed = SpeedPhase::Failed(e),
        }
        false
    }
    pub fn notify_toast(&mut self, now: f64, s: impl Into<String>) {
        self.toast = Some((s.into(), now));
    }
}

struct App {
    sim: Sim,
    st: State,
    last: std::time::Instant,
    frame: u32,
    shot: Option<std::path::PathBuf>,
    shot_requested: bool,
    worker: Option<openwrt::Worker>,
    /// News from a speed test on this computer.
    speed_rx: Option<std::sync::mpsc::Receiver<speedtest::Event>>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, shot: Option<std::path::PathBuf>) -> Self {
        let st = State::default();
        theme::apply(&cc.egui_ctx, st.dark);
        let mut st = st;
        st.lang = i18n::from_locale(&std::env::var("RUSTYLAB_LANG").or_else(|_| std::env::var("LANG")).unwrap_or_default());
        i18n::set(st.lang);
        if std::env::args().any(|a| a == "--expand-menu") { st.rail_open = true; }
        if let Some(i) = std::env::args().position(|a| a == "--open-search") {
            st.search_open = true;
            st.search = std::env::args().nth(i + 1).filter(|q| !q.starts_with("--")).unwrap_or_default();
        }
        if std::env::var("RUSTYLAB_OPENWRT_URL").is_ok() { st.ow_connect = Some(true); }
        App { sim: Sim::new(), st, last: std::time::Instant::now(), frame: 0, shot, shot_requested: false, worker: None, speed_rx: None }
    }

    fn speed_test_here(&mut self, ctx: &egui::Context) {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut on = |e| { let _ = tx.send(e); ctx.request_repaint(); };
            let r = speedtest::run(&speedtest::base_url(), speedtest::Plan::default(), &mut on);
            on(speedtest::Event::Done(r));
        });
        self.speed_rx = Some(rx);
        self.st.speed = SpeedPhase::Running { router: false, part: speedtest::Part::Latency, live: None };
    }

    fn speed_test(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.st.speed_start) && !matches!(self.st.speed, SpeedPhase::Running { .. }) {
            self.st.speed_note = None;
            match (&self.worker, self.st.speed_where) {
                (Some(w), 0 | 1) if self.sim.real.is_some() => {
                    w.send(openwrt::Cmd::SpeedTest);
                    self.st.speed = SpeedPhase::Running { router: true, part: speedtest::Part::Latency, live: None };
                }
                (_, 1) => self.st.speed = SpeedPhase::Failed(i18n::tr("Connect a router in Settings first.")),
                _ => self.speed_test_here(ctx),
            }
        }
        let news: Vec<_> = self.speed_rx.iter().flat_map(|rx| rx.try_iter()).collect();
        for e in news { self.st.on_speed(e); }
    }

    fn router_link(&mut self, ctx: &egui::Context) {
        if self.st.ow_connect.is_some() && matches!(self.st.speed, SpeedPhase::Running { router: true, .. }) {
            self.st.speed = SpeedPhase::Failed(i18n::tr("The router was disconnected during the test."));
        }
        match self.st.ow_connect.take() {
            Some(true) => {
                self.worker = Some(openwrt::Worker::start(self.st.ow_url.clone(), self.st.ow_user.clone(), self.st.ow_pass.clone(), self.st.ow_dev.clone(), { let c = ctx.clone(); move || c.request_repaint() }));
                self.st.ow_status = "Connecting…".into();
                self.st.ow_ok = None;
            }
            Some(false) => {
                self.worker = None;
                self.sim.real = None;
                let fresh = Sim::new();
                self.sim.devices = fresh.devices;
                self.sim.containers = fresh.containers;
                self.st.ow_status = "Not connected. Showing sample data.".into();
                self.st.ow_ok = None;
            }
            None => {}
        }
        let mut got = Vec::new();
        if let Some(w) = &self.worker { while let Ok(r) = w.rx.try_recv() { got.push(r); } }
        let now_t = ctx.input(|i| i.time);
        for r in got {
            match r {
                openwrt::Msg::Snapshot(Ok(snap)) => {
                    self.st.ow_status = i18n::trf("Connected to {} ({})", &[&snap.hostname, &snap.model]);
                    self.st.ow_ok = Some(true);
                    self.st.gw_name = snap.hostname.clone();
                    self.sim.adopt_leases(&snap.leases);
                    for d in &mut self.sim.devices { d.paused = snap.paused.iter().any(|m| m.eq_ignore_ascii_case(&d.mac)); }
                    match &mut self.sim.real {
                        Some(real) => real.update(snap, std::time::Instant::now()),
                        None => self.sim.real = Some(openwrt::Real::new(snap)),
                    }
                    if let Some(c) = self.sim.real.as_ref().and_then(|r| r.snap.containers.clone()) { self.sim.adopt_containers(&c); }
                }
                openwrt::Msg::Snapshot(Err(e)) => { self.st.ow_status = i18n::trf("Router problem: {}", &[&e]); self.st.ow_ok = Some(false); }
                openwrt::Msg::Speed(e) => if self.st.on_speed(e) { self.speed_test_here(ctx); },
                openwrt::Msg::Done(label, Ok(_)) => self.st.notify_toast(now_t, i18n::trf("{}: done on the router", &[&i18n::tr(&label)])),
                openwrt::Msg::Done(label, Err(e)) => self.st.notify_toast(now_t, i18n::trf("{} failed: {}", &[&i18n::tr(&label), &e])),
            }
        }
        for cmd in std::mem::take(&mut self.st.cmds) {
            if let (Some(w), true) = (&self.worker, self.sim.real.is_some()) { w.send(cmd); }
        }
        // one chart sample per second of live time
        if self.st.live {
            let now = self.sim.time;
            if let Some(real) = &mut self.sim.real {
                while real.last_push + 1.0 <= now {
                    real.last_push = if real.last_push == 0.0 { now } else { real.last_push + 1.0 };
                    real.push_sample();
                }
            }
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        let full = ui.max_rect();
        let h = 56.0;
        let bar = Rect::from_min_size(full.min, vec2(full.width(), h));
        ui.painter().line_segment([pos2(bar.left(), bar.bottom()), pos2(bar.right(), bar.bottom())], Stroke::new(1.0, p.hairline));
        // logo
        icons::logo(ui.painter(), Rect::from_center_size(pos2(bar.left() + 32.0, bar.center().y), vec2(30.0, 30.0)));
        // tabs
        let tabs = self.st.module.tabs();
        let mi = self.st.module.idx();
        let area = Rect::from_min_size(pos2(bar.left() + 76.0, bar.top() + 8.0), vec2(420.0, 40.0));
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ui.set_height(40.0);
            ui.horizontal_centered(|ui| {
                let mut s = self.st.tab[mi];
                widgets::tabs(ui, &mut s, tabs);
                self.st.tab[mi] = s;
            });
        });
        // centre title
        ui.painter().text(pos2(bar.center().x, bar.center().y), Align2::CENTER_CENTER, &self.st.gw_name, FontId::proportional(14.0), p.ink2);
        // right actions
        let right = Rect::from_min_max(pos2(bar.right() - 330.0, bar.top() + 8.0), pos2(bar.right() - 14.0, bar.bottom() - 8.0));
        ui.scope_builder(UiBuilder::new().max_rect(right), |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, Icon::Theme, false, "Switch light / dark").clicked() {
                    self.st.dark = !self.st.dark;
                    self.st.theme_pref = if self.st.dark { 2 } else { 1 };
                    theme::apply(ui.ctx(), self.st.dark);
                }
                let live = self.st.live;
                if icon_button(ui, if live { Icon::Pause } else { Icon::Play }, !live, if live { "Pause live refresh" } else { "Resume live refresh" }).clicked() {
                    self.st.live = !self.st.live;
                }
                if icon_button(ui, Icon::Search, false, &format!("{} ({})", i18n::tr("Search"), search::shortcut_label())).clicked() {
                    self.st.search_open = true;
                }
                ui.add_space(8.0);
                let t = self.sim.time;
                ui.label(rt(format!("{:.0}°C  {:.1}W", self.sim.temp(t), self.sim.power(t)), 13.0, p.ink2));
            });
        });
    }

    fn rail(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        let r = ui.max_rect();
        let open = self.st.rail_open;
        ui.painter().line_segment([pos2(r.right(), r.top()), pos2(r.right(), r.bottom())], Stroke::new(1.0, p.hairline));
        let item_w = r.width() - 16.0;
        let wide = r.width() > 120.0;
        let mut y = r.top() + 10.0;
        let mut row = |ui: &mut egui::Ui, st: &mut State, id: &str, icon: Icon, label: &str, on: bool, y: f32| -> bool {
            let rect = Rect::from_min_size(pos2(r.left() + 8.0, y), vec2(item_w, 38.0));
            let resp = ui.interact(rect, ui.id().with(id), Sense::click());
            if on || resp.hovered() {
                ui.painter().rect_filled(rect, 11.0, if on { p.selected } else { p.hover });
            }
            let col = if on { p.blue } else { p.ink2 };
            icons::draw(ui.painter(), icon, Rect::from_center_size(pos2(rect.left() + 21.0, rect.center().y), vec2(20.0, 20.0)), col);
            if wide {
                ui.painter().with_clip_rect(rect).text(pos2(rect.left() + 46.0, rect.center().y), Align2::LEFT_CENTER, i18n::tr(label), FontId::proportional(13.5), if on { p.blue } else { p.ink });
            }
            let _ = st;
            let resp = if wide { resp } else { resp.on_hover_text(i18n::tr(label)) };
            resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
        };
        if row(ui, &mut self.st, "rail_toggle", Icon::Menu, if open { "Collapse menu" } else { "Expand menu" }, false, y) {
            self.st.rail_open = !self.st.rail_open;
        }
        y += 46.0;
        for (i, m) in Module::ALL.iter().enumerate() {
            if *m == Module::Settings { continue; }
            if i == 5 {
                y += 4.0;
                ui.painter().line_segment([pos2(r.left() + 16.0, y), pos2(r.right() - 16.0, y)], Stroke::new(1.0, p.hairline));
                y += 8.0;
            }
            let on = self.st.module == *m;
            if row(ui, &mut self.st, m.name(), m.icon(), m.name(), on, y) {
                self.st.module = *m;
            }
            y += 40.0;
        }
        let on = self.st.module == Module::Settings;
        if row(ui, &mut self.st, "settings_btn", Icon::Gear, "Gateway settings", on, r.bottom() - 54.0) {
            self.st.module = Module::Settings;
        }
    }

    fn overlays(&mut self, ctx: &egui::Context) {
        let p = pal_for_ctx(ctx);
        let now = ctx.input(|i| i.time);
        if let Some((msg, at)) = self.st.toast.clone() {
            if now - at > 3.0 { self.st.toast = None; } else {
                egui::Area::new("toast".into()).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -28.0)).order(egui::Order::Tooltip).show(ctx, |ui| {
                    egui::Frame::new().fill(Color32::from_rgb(0x14, 0x16, 0x1a)).corner_radius(egui::CornerRadius::same(12)).inner_margin(egui::Margin::symmetric(16, 10)).show(ui, |ui| {
                        ui.label(rt(msg, 13.0, Color32::WHITE));
                    });
                });
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
        if let Some((msg, action)) = self.st.confirm.clone() {
            let mut close = false;
            egui::Window::new("Confirm").title_bar(false).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).fixed_size(vec2(360.0, 0.0)).show(ctx, |ui| {
                ui.label(rt("Please confirm", 15.0, p.ink).strong());
                ui.add_space(4.0);
                ui.label(rt(&msg, 13.0, p.ink2));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if button(ui, "Confirm", true).clicked() {
                        pages::console::run_action(&mut self.sim, &mut self.st, action, now);
                        close = true;
                    }
                    if button(ui, "Cancel", false).clicked() { close = true; }
                });
            });
            if close { self.st.confirm = None; }
        }
    }
}

fn pal_for_ctx(ctx: &egui::Context) -> &'static theme::Pal {
    theme::pal_for(ctx.style().visuals.dark_mode)
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame += 1;
        let dt = self.last.elapsed().as_secs_f64().min(0.5);
        self.last = std::time::Instant::now();
        if self.st.live { self.sim.time += dt; }
        self.router_link(ctx);
        self.speed_test(ctx);
        egui::TopBottomPanel::top("top").exact_height(56.0).frame(egui::Frame::new().fill(pal_for_ctx(ctx).canvas)).show(ctx, |ui| self.top_bar(ui));
        let rail_w = ctx.animate_value_with_time(egui::Id::new("rail_w"), if self.st.rail_open { 232.0 } else { 58.0 }, 0.14);
        egui::SidePanel::left("rail").exact_width(rail_w).resizable(false).frame(egui::Frame::new().fill(pal_for_ctx(ctx).canvas)).show(ctx, |ui| self.rail(ui));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(pal_for_ctx(ctx).canvas)).show(ctx, |ui| {
            pages::show(ui, &mut self.sim, &mut self.st);
        });
        search::handle_shortcut(ctx, &mut self.st);
        search::show(ctx, &mut self.sim, &mut self.st);
        self.overlays(ctx);

        if self.st.live || self.shot.is_some() { ctx.request_repaint_after(std::time::Duration::from_millis(33)); }
        if matches!(self.st.speed, SpeedPhase::Running { .. }) { ctx.request_repaint_after(std::time::Duration::from_millis(100)); }

        if let Some(path) = self.shot.clone() {
            if self.frame >= 120 && !self.shot_requested {
                self.shot_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            }
            let img = ctx.input(|i| i.events.iter().find_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }));
            if let Some(img) = img {
                save_png(&path, &img);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ctx.request_repaint();
        }
    }
}

fn save_png(path: &std::path::Path, img: &Arc<egui::ColorImage>) {
    if let Some(dir) = path.parent() { let _ = std::fs::create_dir_all(dir); }
    let [w, h] = img.size;
    let mut raw = Vec::with_capacity(w * h * 4);
    for c in &img.pixels { raw.extend_from_slice(&[c.r(), c.g(), c.b(), c.a()]); }
    if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, raw) {
        if let Err(e) = buf.save(path) { eprintln!("could not save screenshot: {e}"); }
    }
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    if server::wants_cli(&args) {
        server::cli_main(&args);
        return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--mock-openwrt") {
        let port = args.get(i + 1).cloned().unwrap_or_else(|| "8080".into());
        let addr = openwrt::serve_mock(&format!("0.0.0.0:{port}")).expect("cannot start the stand-in router");
        println!("stand-in OpenWrt router listening on {addr} (user {}, password {})", openwrt::MOCK_USER, openwrt::MOCK_PASS);
        loop { std::thread::sleep(std::time::Duration::from_secs(3600)); }
    }
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    for (name, var) in [("--openwrt-url", "RUSTYLAB_OPENWRT_URL"), ("--openwrt-user", "RUSTYLAB_OPENWRT_USER"), ("--openwrt-pass", "RUSTYLAB_OPENWRT_PASS"), ("--openwrt-wan", "RUSTYLAB_OPENWRT_WAN")] {
        if let Some(v) = flag(name) { std::env::set_var(var, v); }
    }
    let shot = args.iter().position(|a| a == "--screenshot").and_then(|i| args.get(i + 1)).map(std::path::PathBuf::from);
    let mut vb = egui::ViewportBuilder::default().with_inner_size([1280.0, 820.0]).with_min_inner_size([980.0, 620.0]).with_title("RustyLab OS");
    // dock, taskbar and title bar
    // macOS icons keep a transparent margin around the tile, others fill the square
    #[cfg(target_os = "macos")]
    let png: &[u8] = include_bytes!("icon-macos.png");
    #[cfg(not(target_os = "macos"))]
    let png: &[u8] = include_bytes!("icon.png");
    if let Ok(icon) = eframe::icon_data::from_png_bytes(png) {
        vb = vb.with_icon(icon);
    }
    let mut opts = eframe::NativeOptions::default();
    if shot.is_some() {
        vb = vb.with_active(false);
        #[cfg(windows)]
        { vb = vb.with_window_level(egui::WindowLevel::AlwaysOnBottom); }
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            opts.event_loop_builder = Some(Box::new(|b| { b.with_activate_ignoring_other_apps(false); }));
        }
    }
    opts.viewport = vb;
    eframe::run_native("RustyLab OS", opts, Box::new(move |cc| Ok(Box::new(App::new(cc, shot)))))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws every page once without a window to make sure none of them panics.
    #[test]
    fn every_page_draws() {
        let ctx = egui::Context::default();
        theme::apply(&ctx, false);
        let mut sim = Sim::new();
        let mut st = State::default();
        for dark in [false, true] {
            theme::apply(&ctx, dark);
            for m in Module::ALL {
                for tab in 0..m.tabs().len() {
                    st.go(m, tab);
                    sim.time += 1.0;
                    let _ = ctx.run(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))), ..Default::default() }, |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| pages::show(ui, &mut sim, &mut st));
                    });
                }
            }
        }
    }

    #[test]
    fn speed_page_draws_every_state() {
        use speedtest::{Part, Report};
        let ctx = egui::Context::default();
        let mut sim = Sim::new();
        let mut st = State::default();
        st.go(Module::Speed, 0);
        st.speed_note = Some("no answer".into());
        let run = |router, part, live| SpeedPhase::Running { router, part, live };
        for s in [
            SpeedPhase::Idle, run(true, Part::Latency, None), run(false, Part::Download, Some(0.4)), run(false, Part::Upload, Some(99_000.0)),
            SpeedPhase::Done { place: Some("router".into()), report: Report::default() },
            SpeedPhase::Done { place: None, report: Report { latency_ms: Some(3.0), down_mbps: Some(500.0), up_mbps: None, problem: Some("upload: x".into()) } },
            SpeedPhase::Failed("cannot reach".into()),
        ] {
            st.speed = s;
            let _ = ctx.run(egui::RawInput::default(), |ctx| { egui::CentralPanel::default().show(ctx, |ui| pages::show(ui, &mut sim, &mut st)); });
        }
    }

    #[test]
    fn speed_test_moves_to_this_computer_only_when_automatic() {
        use speedtest::{Event, Part, Report};
        let started = || SpeedPhase::Running { router: true, part: Part::Latency, live: None };
        let mut st = State { speed: started(), ..Default::default() };
        assert!(st.on_speed(Event::Done(Err("denied".into()))));
        assert_eq!(st.speed_note.as_deref(), Some("denied"));
        st = State { speed: started(), speed_where: 1, ..Default::default() };
        assert!(!st.on_speed(Event::Done(Err("denied".into()))));
        assert_eq!(st.speed, SpeedPhase::Failed("denied".into()));
        st = State { speed: started(), gw_name: "gw".into(), ..Default::default() };
        assert!(!st.on_speed(Event::Done(Ok(Report::default()))));
        assert_eq!(st.speed, SpeedPhase::Done { place: Some("gw".into()), report: Report::default() });
        // late news after the test ended changes nothing
        assert!(!st.on_speed(Event::Done(Err("late".into()))));
        assert!(matches!(st.speed, SpeedPhase::Done { .. }));
    }

    #[test]
    fn client_detail_and_search_targets_exist() {
        let ctx = egui::Context::default();
        let mut sim = Sim::new();
        let mut st = State::default();
        st.go(Module::Clients, 0);
        for i in 0..sim.devices.len() {
            st.cl_sel = Some(i);
            let _ = ctx.run(egui::RawInput::default(), |ctx| { egui::CentralPanel::default().show(ctx, |ui| pages::show(ui, &mut sim, &mut st)); });
        }
    }
}
