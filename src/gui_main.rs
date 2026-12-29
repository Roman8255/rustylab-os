mod i18n;
mod icons;
mod keychain;
mod pages;
mod search;
mod settings;
mod sim;
mod theme;
mod watch;
mod widgets;
mod widgets_controls;

use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, UiBuilder};
use icons::Icon;
use sim::Sim;
use clock::Instant;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;
use theme::pal;
use widgets::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Module { Overview, Topology, Clients, Traffic, Hardware, Timeline, Proxy, Policy, Speed, Docker, Drive, Console, Settings }

impl Module {
    pub const ALL: [Module; 13] = [
        Module::Overview, Module::Topology, Module::Clients, Module::Traffic, Module::Hardware, Module::Timeline, Module::Proxy,
        Module::Policy, Module::Speed, Module::Docker, Module::Drive, Module::Console, Module::Settings,
    ];
    pub fn idx(self) -> usize { Module::ALL.iter().position(|m| *m == self).unwrap() }
    pub fn name(self) -> &'static str {
        match self {
            Module::Overview => "Overview", Module::Topology => "Topology & floor plan", Module::Clients => "Network clients", Module::Traffic => "Traffic inspector",
            Module::Hardware => "Hardware & radio", Module::Timeline => "Time machine", Module::Proxy => "Proxy & routing",
            Module::Policy => "Security & policy", Module::Speed => "Speed test", Module::Docker => "Containers",
            Module::Drive => "Shared storage", Module::Console => "Console", Module::Settings => "Gateway settings",
        }
    }
    /// Page name for the `--page` option: `overview`, `topology`, `clients`, ...
    pub fn from_arg(s: &str) -> Option<Module> {
        Module::ALL.into_iter().find(|m| format!("{m:?}").eq_ignore_ascii_case(s))
    }
    pub fn tabs(self) -> &'static [&'static str] {
        match self {
            Module::Overview => &["Overview"],
            Module::Topology => &["Topology", "Floor plan"],
            Module::Clients => &["Network clients", "Bluetooth"],
            Module::Traffic => &["Packets", "Connections", "Statistics"],
            Module::Hardware => &["Ports & hardware", "Radio & channels"],
            Module::Timeline => &["Time machine"],
            Module::Proxy => &["Global flow", "Routing policy", "Live connections"],
            Module::Policy => &["Zone matrix", "Policy table", "Device limits"],
            Module::Speed => &["Internet", "LAN", "Proxy"],
            Module::Docker => &["Containers"],
            Module::Drive => &["Overview & space", "File manager", "Sleep & wake", "SMART health", "Network shares"],
            Module::Console => &["Console"],
            // the further ones are in the page's own side list, the top bar shows one
            Module::Settings => &["Gateway settings", "Firewall", "Broadband WAN", "LAN & DHCP", "Custom DNS", "Port forwarding", "Exposure & notifications", "VPN", "SQM traffic shaping", "Scheduled tasks", "AI & API", "System & firmware", "Ad blocker", "Easy setup"],
        }
    }
    pub fn icon(self) -> Icon {
        match self {
            Module::Overview => Icon::Home, Module::Topology => Icon::Topology, Module::Clients => Icon::Laptop, Module::Traffic => Icon::Traffic,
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

/// `State::auto_status` while the kind of the router is being found out; other texts are failures.
pub const LOOKING: &str = "Looking for your router…";

/// Where the speed test runs (`State::speed_where`).
pub const SPEED_WHERE: [&str; 3] = ["Automatic", "Router", "This computer"];

pub struct State {
    pub module: Module,
    pub tab: [usize; 13],
    pub dark: bool,
    /// 0 follows the system, 1 light, 2 dark. `dark` is what that gives right now.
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
    /// The device an address asked for, until the router has named it.
    pub route_client: Option<String>,
    /// Further requests to the router agent, see `agent.rs`.
    pub agent: agent::Agent,
    pub safety: pages::safety::SafetyState,
    /// What the client and policy pages remember, see `pages/control.rs`.
    pub control: pages::control::View,
    pub ops: pages::ops::Ops,
    pub events: pages::events::Events,
    /// Where that agent is for the window app, e.g. `http://192.168.1.1:4180`; empty: none.
    /// The password is kept only while the app runs.
    pub agent_url: String,
    pub agent_pass: String,
    /// The device the policy or timeline page is about (`?mac=`).
    pub route_mac: Option<String>,
    pub proxy_chart: usize,
    pub docker: pages::docker::View,
    pub proxy: pages::proxy::View,
    pub drive: pages::drive::View,
    pub topology: pages::topology_flow::View,
    pub net: pages::settings_net::View,
    pub hardware: pages::hardware::View,
    pub floorplan: pages::floorplan::View,
    pub speed: SpeedPhase,
    pub speed_where: usize,
    pub speed_start: bool,
    /// LAN and proxy test, history and the picture of a result.
    pub speed_page: pages::speed::View,
    /// Keep the router's password in the system's safe, and connect with it at the start.
    pub remember: bool,
    /// The router was connected and the user did not disconnect.
    pub reconnect: bool,
    /// This system has a safe for passwords.
    pub keychain: bool,
    /// The live values of the running or last test, download and upload, oldest first.
    pub speed_trace: [Vec<(f32, clock::SystemTime)>; 2],
    /// Why the router could not run the test and this computer did.
    pub speed_note: Option<String>,
    pub toast: Option<(String, f64)>,
    /// The console action that waits for a yes.
    pub confirm: Option<usize>,
    pub tl_pos: f32,
    pub zone: [[bool; 4]; 4],
    /// See `watch::DEVICE` and the others.
    pub notify: [bool; 3],
    /// The user's own name for the gateway; may be empty, see `title`.
    pub gw_name: String,
    /// What the connected router calls itself; empty when there is none.
    pub hostname: String,
    pub tokens: Vec<(String, String)>,
    pub docker_filter: String,
    pub conn_query: String,
    pub ow_url: String,
    pub ow_user: String,
    pub ow_pass: String,
    /// Empty: the router's own WAN device.
    pub ow_dev: String,
    pub ow_status: String,
    pub ow_connect: Option<bool>,
    pub ow_ok: Option<bool>,
    pub cmds: Vec<openwrt::Cmd>,
    /// Settings for a router that is not OpenWrt, and what it reported while connected.
    pub rt_kind: usize,
    pub rt_host: String,
    /// Empty when the user typed none: every kind of router has its own usual name.
    pub rt_user: String,
    pub rt_pass: String,
    pub rt_connect: Option<bool>,
    pub rt: Option<(Option<connect::Kind>, connect::worker::Live)>,
    /// `Some(true)`: find out what answers at `rt_host`, then connect to it.
    pub auto_connect: Option<bool>,
    pub auto_status: String,
    /// Show the made-up sample home. Off: only real data.
    pub sample: bool,
    /// This is the console in a browser, handed out by the router's agent: it belongs to that
    /// router, so there is no connection to set up, no sample home and no test from here.
    pub web: bool,
    pub rail_open: bool,
    pub traffic: pages::traffic::TrafficState,
}

impl Default for State {
    fn default() -> Self {
        State {
            module: Module::Overview, tab: [0; 13], dark: false, theme_pref: 1, live: true,
            search_open: false, search: String::new(), search_sel: 0, settings_focus: None, lang: 0, ov_wan: 0, ov_band: 0, cl_filter: 0, cl_query: String::new(),
            cl_sel: None, route_client: None, route_mac: None, agent: Default::default(), safety: Default::default(), ops: Default::default(), events: Default::default(), control: Default::default(), agent_url: String::new(), agent_pass: String::new(), proxy_chart: 0, docker: Default::default(), proxy: Default::default(), floorplan: Default::default(), hardware: Default::default(), net: Default::default(), drive: Default::default(), topology: Default::default(), speed: SpeedPhase::Idle, speed_where: 0,
            speed_start: false, speed_page: Default::default(), speed_trace: Default::default(), remember: true, reconnect: false, keychain: false, speed_note: None, toast: None, confirm: None, tl_pos: 1.0,
            zone: [[true, true, true, true], [false, true, true, true], [false, false, true, true], [false, false, false, true]],
            notify: [true, true, false], gw_name: String::new(), hostname: String::new(),
            tokens: vec![("Dashboard widget".into(), "read-only · 30 days".into()), ("Automation script".into(), "read + control · 7 days".into())],
            docker_filter: String::new(), conn_query: String::new(),
            ow_url: "http://192.168.1.1".into(), ow_user: "root".into(), ow_pass: String::new(), ow_dev: String::new(),
            ow_status: "Not connected.".into(), ow_connect: None, ow_ok: None, cmds: Vec::new(), rail_open: false, traffic: Default::default(),
            rt_kind: 0, rt_host: "192.168.1.1".into(), rt_user: String::new(), rt_pass: String::new(), rt_connect: None, rt: None, auto_connect: None, auto_status: String::new(), sample: false, web: false,
        }
    }
}

impl State {
    pub fn go(&mut self, m: Module, tab: usize) {
        self.module = m;
        self.tab[m.idx()] = tab;
    }
    /// The address of what is shown (`route.rs`).
    pub fn route(&self, devices: &[sim::Device]) -> route::Route {
        let client = (self.module == Module::Clients).then(|| self.cl_sel.and_then(|i| devices.get(i)).map(|d| d.mac.to_ascii_uppercase()).or_else(|| self.route_client.clone())).flatten();
        let mac = matches!(self.module, Module::Policy | Module::Timeline).then(|| self.route_mac.clone()).flatten();
        route::Route { page: self.module.idx(), tab: self.tab[self.module.idx()], client, mac }
    }
    /// Shows what an address names. A tab the window app has not drawn yet gives the first one.
    pub fn open(&mut self, to: &route::Route) {
        let Some(&module) = Module::ALL.get(to.page) else { return };
        self.go(module, if to.tab < module.tabs().len() { to.tab } else { 0 });
        self.cl_sel = None;
        self.route_client = to.client.clone();
        self.route_mac = to.mac.clone();
        self.search_open = false;
    }
    /// The device asked for by address is opened once it is known; leaving the page forgets it.
    pub fn find_route_client(&mut self, devices: &[sim::Device]) {
        if self.module != Module::Clients { self.route_client = None; }
        let Some(mac) = &self.route_client else { return };
        if let Some(i) = devices.iter().position(|d| d.mac.eq_ignore_ascii_case(mac)) {
            self.cl_sel = Some(i);
            self.route_client = None;
        }
    }
    /// Name shown for the gateway: the user's, else the router's own.
    pub fn title(&self) -> &str {
        Some(self.gw_name.trim()).filter(|n| !n.is_empty()).unwrap_or(self.own_name())
    }
    /// The name without the user's say.
    pub fn own_name(&self) -> &str {
        Some(self.hostname.trim()).filter(|n| !n.is_empty()).unwrap_or("RustyLab")
    }
    /// `RUSTYLAB_*` variables and the start options about the router and the sample home.
    /// They win over the saved settings.
    pub fn apply_env(&mut self, args: &[String], env: impl Fn(&str) -> Option<String>) {
        for (name, to) in [
            ("RUSTYLAB_OPENWRT_URL", &mut self.ow_url), ("RUSTYLAB_OPENWRT_USER", &mut self.ow_user), ("RUSTYLAB_OPENWRT_PASS", &mut self.ow_pass), ("RUSTYLAB_OPENWRT_WAN", &mut self.ow_dev),
            ("RUSTYLAB_AGENT_URL", &mut self.agent_url), ("RUSTYLAB_AGENT_PASS", &mut self.agent_pass),
            ("RUSTYLAB_ROUTER_HOST", &mut self.rt_host), ("RUSTYLAB_ROUTER_USER", &mut self.rt_user), ("RUSTYLAB_ROUTER_PASS", &mut self.rt_pass),
        ] {
            if let Some(v) = env(name) { *to = v; }
        }
        if let Some(l) = env("RUSTYLAB_LANG") { self.lang = i18n::from_locale(&l); }
        if env("RUSTYLAB_OPENWRT_URL").is_some() {
            self.rt_kind = 1;
            self.ow_connect = Some(true);
        }
        // --router kind@address connects at start (password in RUSTYLAB_ROUTER_PASS)
        if let Some((kind, host)) = args.iter().position(|a| a == "--router").and_then(|i| args.get(i + 1)).and_then(|v| v.split_once('@')) {
            if let Some(i) = connect::Kind::ALL.iter().position(|k| k.id() == kind) {
                self.rt_kind = i + 2;
                self.rt_host = host.into();
                self.rt_connect = Some(true);
            }
        }
        // whoever names a router at the start wants to see it
        if self.ow_connect.is_some() || self.rt_connect.is_some() { self.sample = false; }
        if args.iter().any(|a| a == "--sample") { self.sample = true; }
        if args.iter().any(|a| a == "--expand-menu") { self.rail_open = true; }
    }
    /// Start options that choose what is on screen: `--page <name>`, `--tab <number from 1>`, `--dark`.
    pub fn apply_args(&mut self, args: &[String]) -> Result<(), String> {
        let value = |name: &str| args.iter().position(|a| a == name).map(|i| args.get(i + 1).map(String::as_str).unwrap_or(""));
        if let Some(v) = value("--page") {
            self.module = Module::from_arg(v).ok_or_else(|| format!("unknown page '{v}', use one of: {}", Module::ALL.map(|m| format!("{m:?}").to_lowercase()).join(", ")))?;
        }
        if let Some(v) = value("--tab") {
            let count = self.module.tabs().len();
            let n = v.parse::<usize>().ok().filter(|n| (1..=count).contains(n)).ok_or_else(|| format!("bad tab '{v}', this page has 1 to {count}"))?;
            self.go(self.module, n - 1);
        }
        if args.iter().any(|a| a == "--dark") {
            self.dark = true;
            self.theme_pref = 2;
        }
        Ok(())
    }
    /// One sample for the chart of the test; the latency has no speed to draw.
    pub fn trace_speed(&mut self, part: speedtest::Part, mbps: f32) {
        let i = match part { speedtest::Part::Download => 0, speedtest::Part::Upload => 1, speedtest::Part::Latency => return };
        if self.speed_trace[i].len() < 600 { self.speed_trace[i].push((mbps, clock::SystemTime::now())); }
    }

    /// A test on the router tells no live speed; the WAN counters read during it do.
    pub fn trace_router(&mut self, up: Option<f32>, down: Option<f32>) {
        let SpeedPhase::Running { router: true, part, live: None } = self.speed else { return };
        if let Some(v) = if part == speedtest::Part::Upload { up } else { down } { self.trace_speed(part, v); }
    }

    /// Takes in news of a running speed test. True: the router could not do it, so measure
    /// from this computer instead.
    pub fn on_speed(&mut self, e: speedtest::Event) -> bool {
        let SpeedPhase::Running { router, .. } = self.speed else { return false };
        match e {
            speedtest::Event::Progress(part, live) => {
                if let Some(v) = live { self.trace_speed(part, v); }
                self.speed = SpeedPhase::Running { router, part, live };
            }
            speedtest::Event::Done(Ok(report)) => {
                pages::speed::record(self, router, &report);
                self.speed = SpeedPhase::Done { place: router.then(|| self.title().into()), report };
            }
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

/// One answer of the connected router.
enum Reading {
    OpenWrt(Box<openwrt::Snapshot>),
    Other(connect::Status),
}

/// What the router sent while the screen is paused, with the time it came.
#[derive(Default)]
struct Held {
    reading: Option<(Reading, Instant)>,
    /// A failure after `reading`.
    error: Option<(String, Instant)>,
}

impl Held {
    /// Keeps the newest reading. Containers, connections, ports and Wi-Fi are not asked for every time, so
    /// they are taken over from the one it replaces, by the rules of `openwrt::Real::update`.
    fn keep(&mut self, mut new: Reading, at: Instant) {
        if let (Reading::OpenWrt(new), Some((Reading::OpenWrt(old), _))) = (&mut new, &mut self.reading) {
            // as in `Real::update`: what the agent leaves out is no longer known
            if new.containers.is_none() && new.taken_ms.is_none() { new.containers = old.containers.take(); }
            if new.hw.is_none() && new.taken_ms.is_none() { new.hw = old.hw.take(); }
            if new.conntrack.is_none() && !new.conntrack_asked {
                new.conntrack = old.conntrack.take();
                new.conntrack_asked = old.conntrack_asked;
            }
        }
        *self = Held { reading: Some((new, at)), error: None };
    }
}

struct App {
    /// What the connected router feeds.
    sim: Sim,
    /// The made-up home, kept apart so that nothing real ever shows in it.
    sample_sim: Sim,
    st: State,
    last: Instant,
    frame: u32,
    shot: Option<std::path::PathBuf>,
    shot_requested: bool,
    /// The agent's latest speed history and when it came.
    past: (serde_json::Value, clock::Instant),
    worker: Option<openwrt::Worker>,
    /// The clock of the router agent, when it tells it.
    router_clock: clock::Elsewhere,
    /// News from a speed test on this computer.
    speed_rx: Option<std::sync::mpsc::Receiver<speedtest::Event>>,
    #[cfg(not(target_arch = "wasm32"))]
    other: Option<connect::worker::Worker>,
    #[cfg(not(target_arch = "wasm32"))]
    detecting: Option<std::sync::mpsc::Receiver<Result<connect::detect::Found, String>>>,
    held: Held,
    watch: watch::Watch,
    /// `None`: nothing is remembered (screenshots, tests).
    store: Option<settings::Store>,
    memory: keychain::Memory,
    #[cfg(target_arch = "wasm32")]
    address: webapp::address::Address,
}

impl App {
    /// In a browser: connected to the agent that handed out the page, nothing else to set up.
    #[cfg(target_arch = "wasm32")]
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // only the router's own test can be run from a browser
        let mut st = State { web: true, lang: webapp::start::language(), theme_pref: 0, rt_kind: 1, speed_where: 1, ow_connect: Some(true), ..State::default() };
        // what was chosen here before wins over the browser's language
        let mut store = settings::Store::load(settings::BROWSER_KEY.into(), &mut st);
        store.begin(&st);
        theme::apply_choice(&cc.egui_ctx, st.theme_pref);
        i18n::set(st.lang);
        st.agent.connect_here();
        let ctx = cc.egui_ctx.clone();
        st.agent.set_wake(std::sync::Arc::new(move || ctx.request_repaint()));
        App { store: Some(store), ..App::with_state(st) }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn new(cc: &eframe::CreationContext<'_>, shot: Option<std::path::PathBuf>) -> Self {
        let args: Vec<String> = std::env::args().collect();
        let env = |name: &str| std::env::var(name).ok();
        // the later one wins: system language, saved settings, variables, start options
        let mut st = State { lang: i18n::from_locale(&env("LANG").unwrap_or_default()), ..State::default() };
        let path = if shot.is_none() { settings::path(std::env::consts::OS, |n| std::env::var_os(n)) } else { None };
        let mut store = path.map(|p| settings::Store::load(p, &mut st));
        st.apply_env(&args, env);
        if let Err(e) = st.apply_args(&args) {
            eprintln!("{e}");
            std::process::exit(2);
        }
        if let Some(s) = &mut store { s.begin(&st); }
        theme::apply_choice(&cc.egui_ctx, st.theme_pref);
        i18n::set(st.lang);
        if let Some(i) = args.iter().position(|a| a == "--open-search") {
            st.search_open = true;
            st.search = args.get(i + 1).filter(|q| !q.starts_with("--")).cloned().unwrap_or_default();
        }
        // a router given by a start option or variable is not remembered, and nothing replaces it
        let given = ["RUSTYLAB_OPENWRT_URL", "RUSTYLAB_OPENWRT_PASS", "RUSTYLAB_ROUTER_HOST", "RUSTYLAB_ROUTER_PASS"].iter().any(|n| env(n).is_some())
            || args.iter().any(|a| a == "--router");
        let vault = if store.is_some() && !given { keychain::system() } else { None };
        let wake = cc.egui_ctx.clone();
        st.agent.set_wake(Arc::new(move || wake.request_repaint()));
        let ctx = cc.egui_ctx.clone();
        let memory = keychain::Memory::start(vault, &mut st, move || ctx.request_repaint());
        App { shot, store, memory, ..App::with_state(st) }
    }

    fn with_state(st: State) -> Self {
        App {
            sample_sim: Sim::new(), sim: Sim::empty(), st, past: (Default::default(), Instant::now()), last: Instant::now(), frame: 0, shot: None, shot_requested: false, worker: None, router_clock: Default::default(),
            memory: Default::default(), speed_rx: None, held: Held::default(), watch: Default::default(), store: None,
            #[cfg(not(target_arch = "wasm32"))]
            other: None,
            #[cfg(not(target_arch = "wasm32"))]
            detecting: None,
            #[cfg(target_arch = "wasm32")]
            address: Default::default(),
        }
    }

    /// Nothing of the router that was connected may show beside the next one.
    fn forget_router(&mut self) {
        self.sim.real = None;
        self.sim.devices.clear();
        self.sim.containers.clear();
        self.st.hostname.clear();
        self.st.cl_sel = None;
        self.held = Held::default();
        self.watch = Default::default();
        self.st.traffic.router_changed();
    }

    /// Ends the connection to a router that is not OpenWrt.
    fn drop_other(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        { self.other = None; }
    }

    fn has_other(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.other.is_some();
        #[cfg(target_arch = "wasm32")]
        false
    }

    /// Takes in an answer of the router. While paused the screen keeps what it shows and the
    /// newest reading waits; only the very first one is shown, it is what the user waits for.
    fn receive(&mut self, answer: Result<Reading, String>, at: Instant, now: f64) {
        match &answer {
            Ok(r) => {
                self.tell_news(r, at, now);
                self.memory.worked(&mut self.st);
            }
            // the screen keeps saying why; only the asking stops
            Err(e) => if self.memory.failed(&mut self.st, e) {
                self.worker = None;
                self.drop_other();
            },
        }
        let Some((_, live)) = &mut self.st.rt else { return };
        if self.st.live || live.status.is_none() {
            return self.show(answer, at);
        }
        match answer {
            Ok(r) => {
                live.error = None;
                self.held.keep(r, at);
            }
            // seen at once, the chart gets its gap later
            Err(e) => {
                live.error = Some(e.clone());
                self.held.error = Some((e, at));
            }
        }
    }

    fn show(&mut self, answer: Result<Reading, String>, at: Instant) {
        if let (Err(_), Some(real)) = (&answer, &mut self.sim.real) { real.missed(); }
        let status = answer.map(|r| match r {
            Reading::Other(s) => s,
            Reading::OpenWrt(snap) => {
                if let Some(leases) = &snap.leases { self.sim.adopt_leases(leases); }
                if let Some(paused) = &snap.paused { for d in &mut self.sim.devices { d.paused = paused.iter().any(|m| m.eq_ignore_ascii_case(&d.mac)); } }
                match &snap.containers {
                    Some(c) => self.sim.adopt_containers(c),
                    // the agent says it cannot tell any more
                    None if snap.taken_ms.is_some() => self.sim.adopt_containers(&[]),
                    None => {}
                }
                let real = match &mut self.sim.real {
                    Some(real) => { real.update(*snap, at); real }
                    None => self.sim.real.insert(openwrt::Real::read_at(*snap, at)),
                };
                pages::router::from_openwrt(&real.snap)
            }
        });
        if let Some((_, live)) = &mut self.st.rt { live.update(status, at); }
    }

    /// Live again: show what waited.
    fn show_held(&mut self) {
        if !self.st.live { return; }
        let held = std::mem::take(&mut self.held);
        if let Some((r, at)) = held.reading { self.show(Ok(r), at); }
        if let Some((e, at)) = held.error { self.show(Err(e), at); }
    }

    fn tell_news(&mut self, r: &Reading, at: Instant, now: f64) {
        let of_openwrt;
        let (status, containers) = match r {
            Reading::Other(s) => (s, None),
            Reading::OpenWrt(snap) => {
                of_openwrt = pages::router::from_openwrt(snap);
                (&of_openwrt, snap.containers.as_deref())
            }
        };
        let news = self.watch.compare(status.clients.as_deref(), status.wan_ip.as_deref(), containers, at);
        // real names do not belong over the made-up home
        if let (Some(text), false) = (watch::message(&news, &self.st.notify), self.st.sample) { self.st.notify_toast(now, text); }
    }

    #[cfg(target_arch = "wasm32")]
    fn speed_test_here(&mut self, _: &egui::Context) {
        self.st.speed = SpeedPhase::Failed(i18n::tr("The connected router cannot run the test."));
    }

    #[cfg(not(target_arch = "wasm32"))]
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
            self.st.speed_trace = Default::default();
            match (&self.worker, self.st.speed_where) {
                (Some(w), 0 | 1) if self.sim.real.is_some() && !self.st.sample => {
                    w.send(openwrt::Cmd::SpeedTest);
                    self.st.speed = SpeedPhase::Running { router: true, part: speedtest::Part::Latency, live: None };
                }
                (_, 1) if self.st.web => self.st.speed = SpeedPhase::Failed(i18n::tr("cannot reach the router")),
                (_, 1) if self.has_other() && !self.st.sample => self.st.speed = SpeedPhase::Failed(i18n::tr("The connected router cannot run the test.")),
                (_, 1) => self.st.speed = SpeedPhase::Failed(i18n::tr("Connect a router in Settings first.")),
                _ => self.speed_test_here(ctx),
            }
        }
        let news: Vec<_> = self.speed_rx.iter().flat_map(|rx| rx.try_iter()).collect();
        for e in news { self.st.on_speed(e); }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn auto_link(&mut self, ctx: &egui::Context) {
        match self.st.auto_connect.take() {
            Some(true) => {
                let (tx, rx) = std::sync::mpsc::channel();
                let (host, c) = (self.st.rt_host.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let _ = tx.send(connect::detect::detect(&host));
                    c.request_repaint();
                });
                self.detecting = Some(rx);
                self.st.auto_status = LOOKING.into();
            }
            Some(false) => {
                self.detecting = None;
                self.st.auto_status.clear();
            }
            None => {}
        }
        let Some(found) = self.detecting.as_ref().and_then(|rx| rx.try_recv().ok()) else { return };
        self.detecting = None;
        self.connect_found(found);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn connect_found(&mut self, found: Result<connect::detect::Found, String>) {
        use connect::detect::Found;
        match found {
            Ok(Found::OpenWrt) => {
                self.st.rt_kind = 1;
                self.st.ow_url = format!("http://{}", connect::host_of(&self.st.rt_host).unwrap_or_default());
                // nothing typed: OpenWrt's own user stays
                if !self.st.rt_user.trim().is_empty() { self.st.ow_user = self.st.rt_user.trim().into(); }
                self.st.ow_pass = self.st.rt_pass.clone();
                self.st.ow_connect = Some(true);
                self.st.auto_status.clear();
                self.st.go(Module::Overview, 0);
            }
            Ok(Found::Router(kind)) => {
                self.st.rt_kind = 2 + connect::Kind::ALL.iter().position(|k| *k == kind).unwrap_or(0);
                // SNMP was found with the public community; the password must not be sent as one
                if kind == connect::Kind::Snmp {
                    self.st.rt_pass = "public".into();
                }
                self.st.rt_connect = Some(true);
                self.st.auto_status.clear();
            }
            Err(e) => self.st.auto_status = i18n::trf("Router problem: {}", &[&pages::messages::error(&e)]),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn other_link(&mut self, ctx: &egui::Context) {
        match self.st.rt_connect.take() {
            Some(true) => {
                let kind = connect::Kind::ALL[self.st.rt_kind.saturating_sub(2).min(connect::Kind::ALL.len() - 1)];
                let user = if self.st.rt_user.trim().is_empty() { "admin".into() } else { self.st.rt_user.clone() };
                let config = connect::Config { host: self.st.rt_host.trim().into(), user, password: self.st.rt_pass.clone() };
                self.forget_router();
                // one router at a time
                if self.worker.is_some() {
                    self.st.ow_connect = Some(false);
                }
                let c = ctx.clone();
                self.memory.connecting(&self.st, Some(kind));
                self.other = Some(connect::worker::Worker::start(kind, config, move || c.request_repaint()));
                self.st.rt = Some((Some(kind), Default::default()));
                self.st.go(Module::Overview, 0);
            }
            Some(false) => {
                self.other = None;
                if matches!(self.st.rt, Some((Some(_), _))) {
                    self.st.rt = None;
                    self.forget_router();
                }
            }
            None => {}
        }
        let got: Vec<_> = self.other.iter().flat_map(|w| w.rx.try_iter()).collect();
        let now = ctx.input(|i| i.time);
        for r in got { self.receive(r.map(Reading::Other), Instant::now(), now); }
    }

    fn router_link(&mut self, ctx: &egui::Context) {
        if self.st.ow_connect.is_some() && matches!(self.st.speed, SpeedPhase::Running { router: true, .. }) {
            self.st.speed = SpeedPhase::Failed(i18n::tr("The router was disconnected during the test."));
        }
        if self.st.ow_connect == Some(true) {
            self.drop_other();
            self.forget_router();
        }
        match self.st.ow_connect.take() {
            Some(true) => {
                self.memory.connecting(&self.st, None);
                self.worker = Some(openwrt::Worker::start(self.st.ow_url.clone(), self.st.ow_user.clone(), self.st.ow_pass.clone(), self.st.ow_dev.clone(), { let c = ctx.clone(); move || c.request_repaint() }));
                self.st.ow_status = "Connecting…".into();
                self.st.rt = Some((None, Default::default()));
                self.st.ow_ok = None;
            }
            Some(false) => {
                self.worker = None;
                // another kind of router may have taken over in this very frame
                if matches!(self.st.rt, Some((None, _))) {
                    self.st.rt = None;
                    self.forget_router();
                }
                self.st.ow_status = "Not connected.".into();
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
                    self.st.hostname = snap.hostname.clone();
                    let at = self.router_clock.at(snap.taken_ms, Instant::now());
                    self.receive(Ok(Reading::OpenWrt(Box::new(snap))), at, now_t);
                    // a new reading of the WAN counters shows what a test on the router moves
                    if let Some(rate) = self.sim.real.as_ref().map(|r| r.rate) { self.st.trace_router(rate.0, rate.1); }
                }
                openwrt::Msg::Snapshot(Err(e)) => {
                    self.st.ow_status = i18n::trf("Router problem: {}", &[&pages::messages::error(&e)]);
                    self.st.ow_ok = Some(false);
                    self.receive(Err(e), Instant::now(), now_t);
                }
                openwrt::Msg::Speed(e) => if self.st.on_speed(e) { self.speed_test_here(ctx); },
                openwrt::Msg::Done(label, r) => self.st.notify_toast(now_t, pages::messages::done(&label, &r)),
            }
        }
        for cmd in std::mem::take(&mut self.st.cmds) {
            if let (Some(w), true) = (&self.worker, self.sim.real.is_some()) {
                if let openwrt::Cmd::Docker { name, .. } = &cmd { self.watch.asked(name, Instant::now()); }
                w.send(cmd);
            }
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

    /// The speed chart of the router starts with what its agent saw, also before we looked.
    fn fill_history(&mut self) {
        // a connector reads another router, whose history the agent does not have
        if self.st.sample || !self.st.live || !matches!(self.st.rt, Some((None, _))) { return; }
        let agent::Reply::Ready(v) = self.st.agent.get("/api/history/wan?secs=1200", std::time::Duration::from_secs(30)) else { return };
        // an answer is taken in when it comes: its ages are counted from then
        let fresh = *v != self.past.0;
        if fresh { self.past = (v.clone(), clock::Instant::now()); }
        let Some((_, live)) = &mut self.st.rt else { return };
        let Some(real) = &mut self.sim.real else { return };
        // again after the first poll, and when the router was connected anew
        if !fresh && live.hist.len() >= connect::worker::HISTORY.min(self.past.0["points"].as_array().map_or(0, Vec::len)) { return; }
        let since = self.past.1.elapsed().as_secs();
        let past: Vec<_> = connect::worker::past(&self.past.0).into_iter().map(|(age, rate)| (age + since, rate)).collect();
        live.backfill(&past, clock::SystemTime::now());
        real.backfill(&past);
    }

    fn tick(&mut self, ctx: &egui::Context) {
        // under "System" the theme can change at any time
        self.st.dark = ctx.theme() == egui::Theme::Dark;
        #[cfg(target_arch = "wasm32")]
        webapp::worker::TABLE_WANTED.store(self.st.module == Module::Traffic, std::sync::atomic::Ordering::Relaxed);
        let dt = self.last.elapsed().as_secs_f64().min(0.5);
        self.last = Instant::now();
        if self.st.live {
            self.sim.time += dt;
            self.sample_sim.time += dt;
        }
        self.show_held();
        self.memory.poll(&mut self.st);
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.auto_link(ctx);
            self.other_link(ctx);
        }
        self.router_link(ctx);
        self.fill_history();
        self.speed_test(ctx);
        // drains the agent link and feeds sample traffic even while another page is open
        let sample = self.st.sample;
        let sim = if sample { &self.sample_sim } else { &self.sim };
        self.st.traffic.poll(sim, self.st.live, sample);
        if self.st.live || self.shot.is_some() { ctx.request_repaint_after(std::time::Duration::from_millis(33)); }
        if matches!(self.st.speed, SpeedPhase::Running { .. }) { ctx.request_repaint_after(std::time::Duration::from_millis(100)); }
        if let Some(wait) = self.store.as_mut().and_then(|s| s.track(&self.st, Instant::now())) { ctx.request_repaint_after(wait); }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        let full = ui.max_rect();
        let bar = Rect::from_min_size(full.min, vec2(full.width(), theme::TOP_H));
        ui.painter().line_segment([pos2(bar.left(), bar.bottom() - 0.5), pos2(bar.right(), bar.bottom() - 0.5)], Stroke::new(1.0, p.hairline));
        icons::logo(ui.painter(), Rect::from_center_size(pos2(bar.left() + theme::RAIL_W / 2.0, bar.center().y), vec2(23.0, 23.0)));
        let tabs = pages::router::tabs(&self.st, self.st.module);
        let mi = self.st.module.idx();
        let tabs_end = if self.st.module == Module::Settings {
            // one tab, whatever section is open; it leads back to the first
            let mut sel = 0;
            let end = top_tabs(ui, bar, &mut sel, tabs);
            if ui.input(|i| i.pointer.primary_clicked()) && ui.input(|i| i.pointer.interact_pos()).is_some_and(|at| bar.contains(at) && at.x >= bar.left() + theme::RAIL_W && at.x <= end) {
                self.st.tab[mi] = 0;
            }
            end
        } else {
            top_tabs(ui, bar, &mut self.st.tab[mi], tabs)
        };
        // right actions
        let right = Rect::from_min_max(pos2(tabs_end + 8.0, bar.top()), pos2(bar.right() - 12.0, bar.bottom()));
        let right_start = ui.scope_builder(UiBuilder::new().max_rect(right), |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if icon_button(ui, Icon::Theme, false, "Switch light / dark").clicked() {
                    self.st.dark = !self.st.dark;
                    self.st.theme_pref = if self.st.dark { 2 } else { 1 };
                    theme::apply(ui.ctx(), self.st.dark);
                }
                let live = self.st.live;
                if icon_button(ui, if live { Icon::Pause } else { Icon::Play }, !live, if live { "Pause live refresh" } else { "Resume live refresh" }).clicked() {
                    self.st.live = !self.st.live;
                }
                if icon_button(ui, Icon::Search, false, &format!("{} ({})", i18n::tr("Search"), search::shortcut_label(ui.ctx().os()))).clicked() {
                    self.st.search_open = true;
                }
                self.readings(ui);
                ui.min_rect().left()
            })
            .inner
        })
        .inner;
        // the name stays in the middle, and gives way to long tabs in a narrow window
        let p = pal(ui);
        let galley = ui.painter().layout_no_wrap(pages::router::centre_title(&self.st), FontId::proportional(theme::fs::BASE), p.ink3);
        let left = bar.center().x - galley.size().x / 2.0;
        if left > tabs_end + 16.0 && left + galley.size().x < right_start - 16.0 {
            ui.painter().galley(pos2(left, bar.center().y - galley.size().y / 2.0), galley, p.ink3);
        }
    }

    /// Temperature and power, where they are known; a click opens the hardware page.
    fn readings(&mut self, ui: &mut egui::Ui) {
        // sample readings must not sit beside a connected router's data
        let text = if self.st.sample {
            let t = self.sim.time;
            format!("{:.0}°C  {:.1}W", self.sim.temp(t), self.sim.power(t))
        } else {
            let Some(t) = self.sim.real.as_ref().and_then(|r| r.snap.temp_c) else { return };
            format!("{t:.0}°C")
        };
        ui.add_space(6.0);
        let p = pal(ui);
        let can_open = pages::router::available(&self.sim, &self.st, Module::Hardware);
        let r = ui.add(egui::Label::new(raw(text, theme::fs::SM, p.ink3)).sense(if can_open { Sense::click() } else { Sense::hover() }));
        if can_open && r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.st.module = Module::Hardware;
        }
    }

    fn rail(ui: &mut egui::Ui, sim: &Sim, st: &mut State) {
        let p = pal(ui);
        let r = ui.max_rect();
        let open = st.rail_open;
        ui.painter().line_segment([pos2(r.right() - 0.5, r.top()), pos2(r.right() - 0.5, r.bottom())], Stroke::new(1.0, p.hairline));
        let item_w = r.width() - 16.0;
        let wide = r.width() > 120.0;
        let mut y = r.top() + 10.0;
        let row = |ui: &mut egui::Ui, id: &str, icon: Icon, label: &str, on: bool, off: Option<&str>, y: f32| -> bool {
            let rect = Rect::from_min_size(pos2(r.left() + 8.0, y), vec2(item_w, 34.0));
            let resp = ui.interact(rect, ui.scope_id().with(id), if off.is_some() { Sense::hover() } else { Sense::click() });
            let hovered = off.is_none() && resp.hovered();
            if off.is_none() && (on || hovered) {
                ui.painter().rect_filled(rect, f32::from(theme::r::SM), if on { p.selected } else { p.hover });
            }
            let col = if off.is_some() { p.offline.gamma_multiply(0.6) } else if on { p.blue } else if hovered { p.ink } else { p.rail_ink };
            icons::draw(ui.painter(), icon, Rect::from_center_size(pos2(rect.left() + 17.0, rect.center().y), vec2(18.0, 18.0)), col);
            if wide {
                ui.painter().with_clip_rect(rect).text(pos2(rect.left() + 40.0, rect.center().y), Align2::LEFT_CENTER, i18n::tr(label), FontId::proportional(theme::fs::BASE), if off.is_some() { p.offline } else if on { p.blue } else { p.ink });
            }
            if let Some(why) = off {
                let why = i18n::tr(why);
                resp.on_hover_text(if wide { why } else { format!("{}\n{why}", i18n::tr(label)) });
                return false;
            }
            let resp = if wide { resp } else { resp.on_hover_text(i18n::tr(label)) };
            focus_ring(ui, rect.shrink(1.0), f32::from(theme::r::SM), &resp);
            resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
        };
        for (i, m) in Module::ALL.iter().enumerate() {
            if *m == Module::Settings { continue; }
            if i == 6 {
                let half = if wide { r.width() / 2.0 - 16.0 } else { 10.0 };
                ui.painter().line_segment([pos2(r.center().x - half, y + 2.0), pos2(r.center().x + half, y + 2.0)], Stroke::new(1.0, p.hairline));
                y += 9.0;
            }
            let on = st.module == *m;
            // a page without data is grey and cannot be opened
            let off = (!pages::router::available(sim, st, *m)).then_some(if st.rt.is_some() { "Your router does not provide data for this page." } else { "No router connected" });
            if row(ui, m.name(), m.icon(), m.name(), on, off, y) {
                st.module = *m;
            }
            y += 38.0;
        }
        let on = st.module == Module::Settings;
        if row(ui, "settings_btn", Icon::Gear, "Gateway settings", on, None, r.bottom() - 84.0) {
            st.module = Module::Settings;
        }
        // at the very bottom: at the top it was hit instead of the first page
        if row(ui, "rail_toggle", Icon::Menu, if open { "Collapse menu" } else { "Expand menu" }, false, None, r.bottom() - 46.0) {
            st.rail_open = !st.rail_open;
        }
    }

    fn overlays(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        if let Some((msg, at)) = self.st.toast.clone() {
            // a long text needs more time to read
            if now - at > 3.0 + msg.chars().count() as f64 / 25.0 { self.st.toast = None; } else {
                egui::Area::new(egui::Id::unique("toast")).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -28.0)).order(egui::Order::Tooltip).show(ctx, |ui| {
                    egui::Frame::new().fill(Color32::from_rgb(0x14, 0x16, 0x1a)).corner_radius(egui::CornerRadius::same(12)).inner_margin(egui::Margin::symmetric(16, 10)).show(ui, |ui| {
                        ui.label(raw(msg, 13.0, Color32::WHITE));
                    });
                });
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
        pages::console::confirm_dialog(ctx, &mut self.sim, &mut self.st);
    }
}

/// The page's tabs in the top bar, underlined on its lower edge. Returns where they end.
fn top_tabs(ui: &mut egui::Ui, bar: Rect, sel: &mut usize, labels: &[&str]) -> f32 {
    let p = pal(ui);
    let mut x = bar.left() + theme::RAIL_W + 16.0;
    for (i, l) in labels.iter().enumerate() {
        let galley = ui.painter().layout_no_wrap(i18n::tr(l), FontId::proportional(theme::fs::BASE), Color32::PLACEHOLDER);
        let rect = Rect::from_min_size(pos2(x, bar.top()), vec2(galley.size().x, bar.height()));
        let resp = ui.interact(rect.expand2(vec2(6.0, 0.0)), ui.scope_id().with(("top-tab", i)), Sense::click());
        let on = *sel == i;
        let color = if on { p.blue } else if resp.hovered() { p.ink } else { p.ink2 };
        ui.painter().galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, color);
        if on {
            ui.painter().rect_filled(Rect::from_min_max(pos2(rect.left(), rect.bottom() - 2.0), rect.right_bottom()), egui::CornerRadius { nw: 2, ne: 2, sw: 0, se: 0 }, p.blue);
        }
        focus_ring(ui, rect.shrink2(vec2(-4.0, 8.0)), f32::from(theme::r::XS), &resp);
        if resp.clicked() {
            *sel = i;
        }
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        x = rect.right() + 20.0;
    }
    x - 20.0
}

fn pal_for_ctx(ctx: &egui::Context) -> &'static theme::Pal {
    theme::pal_for(ctx.global_style().visuals.dark_mode)
}

impl eframe::App for App {
    /// Everything that is not drawing. Also runs while the window is hidden.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.tick(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(s) = &mut self.store {
            s.track(&self.st, Instant::now());
            s.flush();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        self.frame += 1;
        #[cfg(target_arch = "wasm32")]
        if let Some(to) = self.address.read(ctx) { self.st.open(&to); }
        pages::router::leave_empty_page(&self.sim, &mut self.st);
        // with sample data on, everything drawn below sees only the made-up home
        let sample = self.st.sample;
        if sample {
            std::mem::swap(&mut self.sim, &mut self.sample_sim);
        }
        let p = pal_for_ctx(ctx);
        let plain = egui::Frame::new().fill(p.canvas);
        // the bar and the rail stand a shade above the page in the dark theme
        let chrome = egui::Frame::new().fill(p.surface);
        egui::Panel::top("top").exact_size(theme::TOP_H).frame(chrome).show_separator_line(false).show(ui, |ui| self.top_bar(ui));
        let rail_w = ctx.animate_value_with_time(egui::Id::unique("rail_w"), if self.st.rail_open { theme::RAIL_WIDE } else { theme::RAIL_W }, 0.14);
        egui::Panel::left("rail").exact_size(rail_w).resizable(false).show_separator_line(false).frame(chrome).show(ui, |ui| Self::rail(ui, &self.sim, &mut self.st));
        #[cfg(not(target_arch = "wasm32"))]
        self.st.agent.connect(&self.st.agent_url, &self.st.agent_pass);
        // only the sample home has places to remember; a router's device stays an address
        self.st.find_route_client(if sample { &self.sim.devices } else { &[] });
        pages::control::status_bar(ui, &mut self.sim, &mut self.st);
        egui::CentralPanel::default().frame(plain).show(ui, |ui| {
            pages::show(ui, &mut self.sim, &mut self.st);
        });
        search::handle_shortcut(ctx, &mut self.st);
        search::show(ctx, &mut self.sim, &mut self.st);
        self.overlays(ctx);
        pages::control::overlays(ctx, &mut self.sim, &mut self.st);
        if !sample {
            pages::settings_net::follow_setup(ctx, &mut self.st);
            pages::safety::dialog(ctx, &mut self.st);
        }
        #[cfg(target_arch = "wasm32")]
        self.address.write(&self.st.route(&self.sim.devices));
        if sample {
            std::mem::swap(&mut self.sim, &mut self.sample_sim);
            // nothing done on made-up devices may reach the router
            self.st.cmds.clear();
        }

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(path) = self.shot.clone() {
            // with a router, wait for its first answer so the picture does not show "Connecting…"
            let router_answered = self.worker.is_none() || self.st.ow_ok.is_some();
            if self.frame >= 120 && router_answered && !self.shot_requested {
                self.shot_requested = true;
                let ctx2 = ctx.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    save_png(&path, &img);
                    ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
                    ctx2.request_repaint();
                })));
            }
            ctx.request_repaint();
        }
    }
}

/// Draws one frame without a window. The textures are thrown away: nothing shows them.
#[cfg(test)]
pub fn draw_frame(ctx: &egui::Context, input: egui::RawInput, add: impl FnMut(&mut egui::Ui)) -> egui::FullOutput {
    let mut out = ctx.run_ui(input, add);
    out.textures_delta.clear();
    out
}

#[cfg(not(target_arch = "wasm32"))]
fn save_png(path: &std::path::Path, img: &Arc<egui::ColorImage>) {
    if let Some(dir) = path.parent() { let _ = std::fs::create_dir_all(dir); }
    let [w, h] = img.resolution();
    let mut raw = Vec::with_capacity(w * h * 4);
    for c in img.pixels() { raw.extend_from_slice(&[c.r(), c.g(), c.b(), c.a()]); }
    if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, raw) {
        if let Err(e) = buf.save(path) { eprintln!("could not save screenshot: {e}"); }
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {
    webapp::start::run(|cc| Box::new(App::new(cc)));
}

#[cfg(not(target_arch = "wasm32"))]
/// `--size 1440x1300`: a taller window shows a whole page in one screenshot.
fn window_size(given: Option<String>) -> [f32; 2] {
    let size = given.and_then(|v| v.split_once('x').and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?])));
    size.unwrap_or([1280.0, 820.0])
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--probe") {
        match connect::probe(&args) {
            Ok(text) => println!("{text}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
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
    let mut vb = egui::ViewportBuilder::default().with_inner_size(window_size(flag("--size"))).with_min_inner_size([980.0, 640.0]).with_title("RustyLab OS");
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

    /// Without this feature copy and paste stay inside the window: pasting a password does nothing.
    #[test]
    fn the_system_clipboard_is_compiled_in() {
        let eframe = include_str!("../Cargo.toml").lines().find(|l| l.starts_with("eframe")).unwrap();
        assert!(eframe.contains(r#""clipboard""#), "{eframe}");
    }

    #[test]
    fn start_options_choose_page_tab_and_theme() {
        let run = |a: &[&str]| { let mut st = State::default(); st.apply_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>()).map(|_| st) };
        for m in Module::ALL { assert_eq!(Module::from_arg(&format!("{m:?}").to_lowercase()), Some(m)); }
        let st = run(&["app", "--page", "topology", "--tab", "2", "--dark"]).ok().unwrap();
        assert!(st.module == Module::Topology && st.tab[Module::Topology.idx()] == 1 && st.dark);
        let st = run(&["app"]).ok().unwrap();
        assert!(st.module == Module::Overview && !st.dark);
        for bad in [&["--page", "nope"][..], &["--page"], &["--tab", "0"], &["--page", "topology", "--tab", "3"]] { assert!(run(bad).is_err()); }
    }

    /// The bar at the top and the address say the same, both ways.
    #[test]
    fn a_page_and_its_address_agree() {
        let devices = Sim::new().devices;
        let mac = devices[2].mac.to_ascii_uppercase();
        let mut st = State::default();
        for m in Module::ALL {
            assert_eq!(route::PAGES[m.idx()].0, format!("{m:?}").to_lowercase(), "the two lists are in the same order");
            assert!(m.tabs().len() <= route::PAGES[m.idx()].1.len(), "{m:?} has a tab without an address");
            for tab in 0..m.tabs().len() {
                st.go(m, tab);
                let url = route::build(&st.route(&devices));
                let mut other = State::default();
                let (path, query) = url.split_once('?').unwrap_or((&url, ""));
                other.open(&route::parse(path, query).unwrap());
                assert_eq!((other.module, other.tab[m.idx()]), (m, tab), "{url}");
            }
        }
        // a device named by an address is opened when the router has told about it
        st.open(&route::parse("/clients", &format!("client={mac}")).unwrap());
        st.find_route_client(&[]);
        assert_eq!((st.cl_sel, route::build(&st.route(&[]))), (None, format!("/clients?client={mac}")));
        st.find_route_client(&devices);
        assert_eq!((st.cl_sel, st.route_client.as_deref()), (Some(2), None));
        assert_eq!(route::build(&st.route(&devices)), format!("/clients?client={mac}"));
        // and an address can name a tab
        st.open(&route::parse("/speed", "mode=lan").unwrap());
        assert_eq!(st.tab[Module::Speed.idx()], 1);
    }

    /// Draws every page once without a window to make sure none of them panics.
    #[test]
    fn every_page_draws() {
        let ctx = egui::Context::default();
        theme::apply(&ctx, false);
        let mut sim = Sim::new();
        let mut st = State { sample: true, ..State::default() };
        for dark in [false, true] {
            theme::apply(&ctx, dark);
            for m in Module::ALL {
                for tab in 0..m.tabs().len() {
                    st.go(m, tab);
                    sim.time += 1.0;
                    let _ = crate::draw_frame(&ctx, egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))), ..Default::default() }, |ui| {
                        egui::CentralPanel::default().show(ui, |ui| pages::show(ui, &mut sim, &mut st));
                    });
                }
            }
        }
    }

    /// In a browser the pages of an OpenWrt router open, the made-up ones do not, and nothing is
    /// offered that needs a computer: another router, sample data or a test from here.
    #[test]
    fn the_browser_console_has_the_router_pages_and_nothing_made_up() {
        let ctx = egui::Context::default();
        theme::apply(&ctx, false);
        let mut sim = Sim::empty();
        let snap = openwrt::Snapshot {
            hostname: "box".into(), mem_total: 100, leases: Some(vec![openwrt::Lease { hostname: "studio".into(), ip: "192.0.2.4".into(), mac: "02:00:00:00:00:04".into() }]),
            paused: Some(Vec::new()), containers: Some(vec![openwrt::ContainerInfo { name: "media".into(), image: "i".into(), running: true, port: String::new(), status: "Up".into() }]),
            hw: Some(openwrt::Hardware { ports: Ok(Vec::new()), wan_port: None, radios: Ok(Vec::new()), at: Instant::now() }), ..Default::default()
        };
        let mut answered = connect::worker::Live::default();
        answered.update(Ok(pages::router::from_openwrt(&snap)), Instant::now());
        sim.real = Some(openwrt::Real::new(snap));
        let mut st = State { web: true, rt: Some((None, answered)), ..State::default() };
        for m in Module::ALL {
            st.go(m, 0);
            pages::router::leave_empty_page(&sim, &mut st);
            let works = matches!(m, Module::Overview | Module::Topology | Module::Clients | Module::Docker | Module::Hardware | Module::Console | Module::Speed | Module::Settings | Module::Traffic);
            assert_eq!(st.module == m, works, "{m:?}");
            if m != Module::Traffic && works {
                let text = texts(&mut sim, &mut st);
                for absent in ["Show sample data", "Router connection", "This computer", "Router password"] {
                    assert!(!text.contains(absent), "{m:?}: {absent}");
                }
            }
        }
        st.go(Module::Clients, 0);
        assert!(texts(&mut sim, &mut st).contains("Pause internet"));
        st.go(Module::Settings, 0);
        let text = texts(&mut sim, &mut st);
        assert!(text.contains("Language") && text.contains("Open the light page"), "{text}");

        let found = |q: &str| search::results(&sim, &st, q).into_iter().map(|i| (i.title, i.action)).collect::<Vec<_>>();
        assert!(found("studio").contains(&("studio".into(), search::Action::Find(Module::Clients, "studio".into()))));
        assert!(found("media").contains(&("media".into(), search::Action::Find(Module::Docker, "media".into()))));
        assert!(found("language").contains(&("Language".into(), search::Action::Setting(0))));
        for q in ["password", "sample", "connect to router", "token"] {
            assert!(!found(q).iter().any(|(_, a)| matches!(a, search::Action::Setting(_))), "{q}");
        }
    }

    /// A browser cannot measure by itself: why the router did not is what is said.
    #[test]
    fn a_speed_test_in_a_browser_never_runs_from_here() {
        let ctx = egui::Context::default();
        let mut app = App::with_state(State { web: true, speed_where: 1, speed_start: true, ..State::default() });
        app.speed_test(&ctx);
        assert!(matches!(app.st.speed, SpeedPhase::Failed(_)) && app.speed_rx.is_none());
        app.st.speed = SpeedPhase::Running { router: true, part: speedtest::Part::Latency, live: None };
        assert!(!app.st.on_speed(speedtest::Event::Done(Err("the speed test was lost".into()))));
        assert_eq!(app.st.speed, SpeedPhase::Failed("the speed test was lost".into()));
    }

    /// A connected router that reports nothing, and one that reports everything.
    #[test]
    fn router_page_draws_with_and_without_data() {
        let ctx = egui::Context::default();
        theme::apply(&ctx, false);
        let mut sim = Sim::new();
        let full = connect::Status {
            model: Some("Sample".into()), uptime_s: Some(90), load1: Some(0.5), mem_total: Some(100), mem_free: Some(40),
            wan_ip: Some("203.0.113.9".into()), wan_rx_bytes: Some(10), wan_tx_bytes: Some(5),
            clients: Some(vec![connect::Client { name: "a".into(), ..Default::default() }]),
            extra: vec![("Software version", "1".into())],
        };
        for kind in connect::Kind::ALL {
            for result in [None, Some(Ok(connect::Status::default())), Some(Ok(full.clone())), Some(Err("no answer".into()))] {
                let mut live = connect::worker::Live::default();
                if let Some(r) = result {
                    live.update(r, std::time::Instant::now());
                }
                let mut st = State { rt: Some((Some(kind), live)), ..State::default() };
                let _ = crate::draw_frame(&ctx, egui::RawInput::default(), |ui| {
                    egui::CentralPanel::default().show(ui, |ui| pages::show(ui, &mut sim, &mut st));
                });
            }
        }
    }

    /// Every text on the screen for one page.
    fn texts(sim: &mut Sim, st: &mut State) -> String {
        texts_at(sim, st, 800.0)
    }

    /// The same in a window of this height: what is below its edge is not painted.
    fn texts_at(sim: &mut Sim, st: &mut State, height: f32) -> String {
        fn walk(shape: &egui::Shape, out: &mut String) {
            match shape {
                egui::Shape::Text(t) => { out.push_str(t.galley.text()); out.push('\n'); }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        theme::apply(&ctx, false);
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, height))), ..Default::default() };
        let mut out = String::new();
        // the second frame has the final layout
        for _ in 0..2 {
            out.clear();
            let full = crate::draw_frame(&ctx, input.clone(), |ui| { egui::CentralPanel::default().show(ui, |ui| pages::show(ui, sim, st)); });
            full.shapes.iter().for_each(|c| walk(&c.shape, &mut out));
        }
        out
    }

    #[test]
    fn no_sample_data_unless_asked_for() {
        let mut sim = Sim::new();
        let mut st = State::default();
        assert!(!st.sample);
        for m in Module::ALL.into_iter().filter(|m| !matches!(m, Module::Settings | Module::Speed | Module::Traffic)) {
            st.go(m, 0);
            let shown = texts(&mut sim, &mut st);
            assert!(shown.contains("No router connected"), "{}: {shown}", m.name());
            assert!(sim.devices.iter().all(|d| !shown.contains(d.name)) && !shown.contains("203.0.113.24"), "{}: {shown}", m.name());
        }
    }

    #[test]
    fn sample_data_shows_nothing_real() {
        let status = connect::Status { wan_ip: Some("198.51.100.200".into()), clients: Some(vec![connect::Client { name: "real-laptop".into(), mac: "02:00:00:00:00:01".into(), ..Default::default() }]), ..Default::default() };
        let mut live = connect::worker::Live::default();
        live.update(Ok(status), std::time::Instant::now());
        let mut st = State { sample: true, rt: Some((Some(connect::Kind::HuaweiOnt), live)), ..State::default() };
        let mut sim = Sim::new();
        for m in Module::ALL {
            st.go(m, 0);
            let shown = texts(&mut sim, &mut st);
            assert!(!shown.contains("real-laptop") && !shown.contains("198.51.100.200"), "{}: {shown}", m.name());
        }
    }

    #[test]
    fn openwrt_shows_its_own_data_without_the_samples() {
        let snap = openwrt::Snapshot {
            model: "Sample box".into(), mem_total: 100, mem_free: 50, paused: Some(vec![]),
            leases: Some(vec![openwrt::Lease { hostname: "real-laptop".into(), ip: "192.0.2.5".into(), mac: "02:00:00:00:00:01".into() }]),
            containers: Some(vec![openwrt::ContainerInfo { name: "real-web".into(), image: "i".into(), running: true, port: String::new(), status: "Up".into() }]),
            ..Default::default()
        };
        let mut sim = Sim::new();
        let mut live = connect::worker::Live::default();
        live.update(Ok(pages::router::from_openwrt(&snap)), std::time::Instant::now());
        assert_eq!(live.status.as_ref().unwrap().wan_rx_bytes, None, "no counters is not zero");
        sim.real = Some(openwrt::Real::new(snap));
        let mut st = State { rt: Some((None, live)), ..State::default() };
        let shown = texts(&mut sim, &mut st);
        for want in ["Sample box", "real-laptop", "real-web", "Pause internet", "not reported"] {
            assert!(shown.contains(want), "missing {want}: {shown}");
        }
        assert!(sim.devices.iter().filter(|d| d.name != "real-laptop").all(|d| !shown.contains(d.name)), "{shown}");
        // an unread firewall says nothing about a pause, so neither button may claim to know
        sim.real.as_mut().unwrap().snap.paused = None;
        let shown = texts(&mut sim, &mut st);
        assert!(shown.contains("real-laptop") && !shown.contains("Pause internet") && !shown.contains("Resume internet"), "{shown}");
    }

    #[test]
    fn hardware_page_shows_the_ports_and_radios_of_the_router() {
        let (addr, router_side) = openwrt::serve_mock_state("127.0.0.1:0").unwrap();
        let mut c = openwrt::Client::new(&addr.to_string(), openwrt::MOCK_USER, openwrt::MOCK_PASS, "");
        c.login().unwrap();
        let mut sim = Sim::new();
        let mut show = |tab| {
            let snap = openwrt::Snapshot { hw: Some(c.hardware()), ..c.snapshot(false).unwrap() };
            let mut st = router(None, Some(pages::router::from_openwrt(&snap)));
            sim.real = Some(openwrt::Real::new(snap));
            st.go(Module::Hardware, tab);
            pages::router::leave_empty_page(&sim, &mut st);
            assert_eq!(st.module, Module::Hardware);
            texts_at(&mut sim, &mut st, 2400.0)
        };
        let (ports, radios) = (show(0), show(1));
        for want in ["ETH0 (WAN)", "ETH4", "Nothing connected", "2.5 Gbps", "100 Mbps, half duplex", "Mock x86 Gateway"] {
            assert!(ports.contains(want), "missing {want}: {ports}");
        }
        assert!(!ports.contains("veth") && !ports.contains("Studio"), "{ports}");
        for want in ["2.4 GHz", "5 GHz", "Example-Guest", "0 clients", "studio-mac", "-66 dBm", "Channel 36"] {
            assert!(radios.contains(want), "missing {want}: {radios}");
        }
        assert!(!format!("{ports}{radios}").contains(openwrt::MOCK_WIFI_KEY));
        // the first station is received at 26 and sent to at 52 Mbps
        let order = |text: &str| text.find("26.0 Mbps") < text.find("52.0 Mbps");
        assert!(order(&radios), "{radios}");
        router_side.lock().unwrap().no_iwinfo = true;
        let shown = show(1);
        assert!(shown.contains("rpcd-mod-iwinfo") && !shown.contains("0 clients"), "{shown}");
        router_side.lock().unwrap().deny_hardware = true;
        for tab in [0, 1] {
            assert!(show(tab).contains("permission file"));
        }
        // the other end of a Wi-Fi uplink is no client, and its directions are the other way round
        *router_side.lock().unwrap() = Default::default();
        let mut hw = c.hardware();
        hw.radios.as_mut().unwrap().truncate(1);
        hw.radios.as_mut().unwrap()[0].networks[0].mode = "sta".into();
        let mut st = router(None, None);
        sim.real = Some(openwrt::Real::new(openwrt::Snapshot { hw: Some(hw), ..Default::default() }));
        st.go(Module::Hardware, 1);
        let shown = texts_at(&mut sim, &mut st, 2400.0);
        assert!(shown.contains("client of that network") && !shown.contains("1 clients") && !order(&shown), "{shown}");
    }

    #[test]
    fn unread_leases_are_not_an_empty_list() {
        let mut sim = Sim::new();
        let snap = openwrt::Snapshot::default();
        let mut st = router(None, Some(pages::router::from_openwrt(&snap)));
        sim.real = Some(openwrt::Real::new(snap));
        st.go(Module::Clients, 0);
        pages::router::leave_empty_page(&sim, &mut st);
        assert_eq!(st.module, Module::Clients, "one failed read must not close the page");
        assert!(texts(&mut sim, &mut st).contains("This router does not report its clients."));
    }

    fn router(kind: Option<connect::Kind>, status: Option<connect::Status>) -> State {
        let mut live = connect::worker::Live::default();
        if let Some(s) = status {
            live.update(Ok(s), std::time::Instant::now());
        }
        State { rt: Some((kind, live)), rail_open: true, ..State::default() }
    }

    fn open_pages(sim: &Sim, st: &State) -> Vec<Module> {
        Module::ALL.into_iter().filter(|m| pages::router::available(sim, st, *m)).collect()
    }

    #[test]
    fn a_connected_router_shows_who_is_on_its_wifi() {
        use openwrt::{Hardware, Lease, Radio, Station, WifiNetwork};
        let lease = |name: &str, mac: &str| Lease { hostname: name.into(), ip: "192.0.2.5".into(), mac: mac.into() };
        let station = Station { mac: "02:00:00:00:00:0A".into(), signal: Some(-50), rx_link: None, tx_link: None, rx_bytes: None, tx_bytes: None, rx_mbps: None, tx_mbps: None };
        let net = WifiNetwork { device: "phy0-ap0".into(), ssid: "Console".into(), mode: "ap".into(), noise: None, stations: Ok(vec![station]) };
        let radio = Radio { name: "radio0".into(), up: Some(true), band: Some("5 GHz"), channel: Some("36".into()), width_mhz: Some(80), networks: vec![net] };
        let snap = openwrt::Snapshot {
            leases: Some(vec![lease("on-air", "02:00:00:00:00:0a"), lease("on-wire", "02:00:00:00:00:0b")]),
            hw: Some(Hardware { ports: Ok(vec![]), radios: Ok(vec![radio]), wan_port: None, at: std::time::Instant::now() }),
            ..Default::default()
        };
        let status = pages::router::from_openwrt(&snap);
        let links: Vec<_> = status.clients.iter().flatten().map(|c| c.link.as_str()).collect();
        assert_eq!(links, ["Wi-Fi Console", ""]);
        let mut sim = Sim::new();
        sim.real = Some(openwrt::Real::new(snap));
        let mut st = router(None, Some(status));
        st.go(Module::Topology, 0);
        let shown = texts(&mut sim, &mut st);
        for expected in ["on-air", "on-wire", "Wi-Fi Console", "Wired or unknown"] {
            assert!(shown.contains(expected), "{expected} is missing in {shown}");
        }
        st.go(Module::Overview, 0);
        let shown = texts(&mut sim, &mut st);
        assert!(shown.contains("Wireless experience") && shown.contains("Good 1"), "{shown}");
    }

    #[test]
    fn only_pages_with_data_are_available() {
        use Module::*;
        let mut sim = Sim::new();
        let listed = || connect::Status { clients: Some(vec![]), ..Default::default() };
        assert_eq!(open_pages(&sim, &State::default()), [Overview, Traffic, Speed, Settings]);
        assert_eq!(open_pages(&sim, &State { sample: true, ..State::default() }), Module::ALL);
        for kind in connect::Kind::ALL {
            assert_eq!(open_pages(&sim, &router(Some(kind), None)), [Overview, Clients, Traffic, Speed, Settings], "waiting");
            assert_eq!(open_pages(&sim, &router(Some(kind), Some(listed()))), [Overview, Clients, Traffic, Speed, Settings]);
            assert_eq!(open_pages(&sim, &router(Some(kind), Some(Default::default()))), [Overview, Traffic, Speed, Settings]);
        }
        sim.real = Some(openwrt::Real::new(openwrt::Snapshot::default()));
        assert_eq!(open_pages(&sim, &router(None, Some(listed()))), [Overview, Topology, Clients, Traffic, Speed, Console, Settings]);
        sim.real = Some(openwrt::Real::new(openwrt::Snapshot { containers: Some(vec![]), ..Default::default() }));
        let mut st = router(None, Some(listed()));
        assert_eq!(open_pages(&sim, &st), [Overview, Topology, Clients, Traffic, Speed, Docker, Console, Settings]);
        for m in open_pages(&sim, &st) {
            st.go(m, 0);
            assert!(!texts(&mut sim, &mut st).contains("Nothing to show here yet"), "{}", m.name());
        }
        st.go(Proxy, 0);
        pages::router::leave_empty_page(&sim, &mut st);
        assert_eq!(st.module, Overview);
        // the proxy pages come from the agent
        st.agent.connect("http://127.0.0.1:1", "");
        for tab in 0..3 {
            st.go(Proxy, tab);
            pages::router::leave_empty_page(&sim, &mut st);
            assert_eq!(st.module, Proxy);
            assert!(!texts(&mut sim, &mut st).contains("Nothing to show here yet"));
        }
    }

    /// Clicks the menu entry with this name and tells which page is open afterwards.
    fn click_menu(sim: &Sim, st: &mut State, name: &str) -> Module {
        fn find(shape: &egui::Shape, name: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == name => Some(t.visual_bounding_rect().center()),
                egui::Shape::Vec(v) => v.iter().find_map(|s| find(s, name)),
                _ => None,
            }
        }
        let ctx = egui::Context::default();
        theme::apply(&ctx, false);
        let mut frame = |events| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 800.0))), events, ..Default::default() };
            crate::draw_frame(&ctx, input, |ui| { egui::Panel::left("rail").exact_size(232.0).show(ui, |ui| App::rail(ui, sim, st)); })
        };
        frame(vec![]);
        let pos = frame(vec![]).shapes.iter().find_map(|c| find(&c.shape, name)).expect("menu entry");
        let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(vec![egui::Event::PointerMoved(pos)]);
        frame(vec![press(true)]);
        frame(vec![press(false)]);
        st.module
    }

    #[test]
    fn a_click_on_a_top_tab_changes_the_address() {
        let ctx = egui::Context::default();
        theme::apply(&ctx, false);
        let mut st = State { sample: true, ..State::default() };
        st.go(Module::Clients, 0);
        let mut frame = |st: &mut State, events| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 800.0))), events, ..Default::default() };
            crate::draw_frame(&ctx, input, |ui| {
                let bar = Rect::from_min_size(ui.max_rect().min, vec2(ui.max_rect().width(), theme::TOP_H));
                let mi = st.module.idx();
                top_tabs(ui, bar, &mut st.tab[mi], st.module.tabs());
            })
        };
        frame(&mut st, vec![]);
        let shown = frame(&mut st, vec![]).shapes;
        let pos = shown.iter().find_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.galley.text() == "Bluetooth" => Some(t.visual_bounding_rect().center()),
            _ => None,
        }).expect("second tab");
        let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut st, vec![egui::Event::PointerMoved(pos)]);
        frame(&mut st, vec![press(true)]);
        frame(&mut st, vec![press(false)]);
        assert_eq!(st.route(&[]).tab, 1);
    }

    #[test]
    fn menu_entries_without_data_cannot_be_opened() {
        let sim = Sim::new();
        let mut st = router(Some(connect::Kind::ALL[0]), Some(connect::Status { clients: Some(vec![]), ..Default::default() }));
        assert_eq!(click_menu(&sim, &mut st, "Shared storage"), Module::Overview);
        assert_eq!(click_menu(&sim, &mut st, "Speed test"), Module::Speed);
        assert_eq!(click_menu(&sim, &mut st, "Network clients"), Module::Clients);
        st.sample = true;
        assert_eq!(click_menu(&sim, &mut st, "Shared storage"), Module::Drive);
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
            let _ = crate::draw_frame(&ctx, egui::RawInput::default(), |ui| { egui::CentralPanel::default().show(ui, |ui| pages::show(ui, &mut sim, &mut st)); });
        }
    }

    #[derive(Default)]
    struct FakeVault(std::sync::Mutex<std::collections::HashMap<String, String>>);
    impl keychain::Vault for FakeVault {
        fn get(&self, key: &str) -> Option<String> { self.0.lock().unwrap().get(key).cloned() }
        fn set(&self, key: &str, password: &str) -> Result<(), String> { self.0.lock().unwrap().insert(key.into(), password.into()); Ok(()) }
        fn delete(&self, key: &str) -> Result<(), String> { self.0.lock().unwrap().remove(key); Ok(()) }
    }

    /// Connect, quit, start again: the second app connects on its own.
    #[test]
    fn after_a_restart_the_router_is_connected_again() {
        let url = format!("http://{}", openwrt::serve_mock("127.0.0.1:0").unwrap());
        let vault = std::sync::Arc::new(FakeVault::default());
        let ctx = egui::Context::default();
        let file = std::env::temp_dir().join(format!("rustylab-restart-{}", std::process::id())).join("settings.json");
        let run = |typed: Option<&str>| {
            let mut st = State::default();
            let mut store = settings::Store::load(file.clone(), &mut st);
            store.begin(&st);
            let memory = keychain::Memory::start(Some(vault.clone()), &mut st, || {});
            let mut app = App { store: Some(store), memory, ..App::with_state(st) };
            if let Some(password) = typed {
                (app.st.rt_kind, app.st.ow_url, app.st.ow_pass, app.st.ow_connect) = (1, url.clone(), password.into(), Some(true));
            }
            let began = Instant::now();
            while app.st.ow_ok != Some(true) && began.elapsed() < std::time::Duration::from_secs(10) {
                app.tick(&ctx);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(app.st.ow_ok, Some(true), "{}", app.st.ow_status);
            assert_eq!(app.st.ow_pass, openwrt::MOCK_PASS);
            app.tick(&ctx);
            app.store.as_mut().unwrap().flush();
        };
        run(Some(openwrt::MOCK_PASS));
        let began = Instant::now();
        while vault.0.lock().unwrap().is_empty() && began.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        run(None);
        assert!(!std::fs::read_to_string(&file).unwrap().contains(openwrt::MOCK_PASS), "never in the file");
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    /// The speeds of the test's chart, without their times.
    fn traced(st: &State) -> [Vec<f32>; 2] {
        st.speed_trace.clone().map(|side| side.iter().map(|s| s.0).collect())
    }

    #[test]
    fn speed_samples_are_kept_for_the_chart() {
        use speedtest::{Event, Part};
        let mut st = State { speed: SpeedPhase::Running { router: false, part: Part::Latency, live: None }, ..Default::default() };
        for (part, live) in [(Part::Latency, Some(3.0)), (Part::Download, None), (Part::Download, Some(90.0)), (Part::Upload, Some(20.0))] {
            st.on_speed(Event::Progress(part, live));
        }
        assert_eq!(traced(&st), [vec![90.0], vec![20.0]], "a missing value is no sample");
    }

    #[test]
    fn a_test_on_the_router_draws_from_the_counters_read_during_it() {
        use speedtest::Part;
        let mut st = State::default();
        st.trace_router(Some(1.0), Some(2.0));
        for (router, part) in [(true, Part::Latency), (false, Part::Download), (true, Part::Download), (true, Part::Upload)] {
            st.speed = SpeedPhase::Running { router, part, live: None };
            st.trace_router(Some(30.0), Some(200.0));
        }
        assert_eq!(traced(&st), [vec![200.0], vec![30.0]]);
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
        let mut st = State { sample: true, ..State::default() };
        st.go(Module::Clients, 0);
        for i in 0..sim.devices.len() {
            st.cl_sel = Some(i);
            let _ = crate::draw_frame(&ctx, egui::RawInput::default(), |ui| { egui::CentralPanel::default().show(ui, |ui| pages::show(ui, &mut sim, &mut st)); });
        }
    }

    // ---- the connected router: switching, pausing, news. Nothing here reaches a network:
    // port 1 of this computer refuses the connection.

    fn snapshot(name: &str, rx_bytes: u64) -> openwrt::Snapshot {
        openwrt::Snapshot {
            hostname: name.into(), rx_bytes: Some(rx_bytes), tx_bytes: Some(rx_bytes), wan_ip: Some("192.0.2.1".into()),
            leases: Some(vec![openwrt::Lease { hostname: format!("{name}-laptop"), ip: "192.0.2.5".into(), mac: "02:00:00:00:00:01".into() }]),
            containers: Some(vec![openwrt::ContainerInfo { name: format!("{name}-web"), image: "i".into(), running: true, port: String::new(), status: "Up".into() }]),
            ..Default::default()
        }
    }

    fn reading(s: openwrt::Snapshot) -> Result<Reading, String> { Ok(Reading::OpenWrt(Box::new(s))) }

    /// The app connected to an OpenWrt router that has answered once.
    fn connected(name: &str) -> App {
        let mut app = App::with_state(State { hostname: name.into(), rt: Some((None, Default::default())), ow_url: "http://127.0.0.1:1".into(), rt_host: "127.0.0.1:1".into(), ..State::default() });
        app.receive(reading(snapshot(name, 1000)), Instant::now(), 0.0);
        assert!(app.sim.real.is_some() && app.sim.devices.len() == 1 && app.sim.containers.len() == 1);
        app
    }

    #[test]
    fn nothing_of_the_old_router_survives_a_switch() {
        let ctx = egui::Context::default();
        let switch: [(&str, fn(&mut State)); 3] = [
            ("OpenWrt", |st| st.ow_connect = Some(true)),
            ("other", |st| { st.rt_kind = 2 + 1; st.rt_connect = Some(true); }),
            ("disconnect", |st| { st.ow_connect = Some(false); st.rt_connect = Some(false); }),
        ];
        for (what, act) in switch {
            let mut app = connected("old");
            act(&mut app.st);
            app.tick(&ctx);
            assert!(app.sim.real.is_none() && app.sim.devices.is_empty() && app.sim.containers.is_empty(), "{what}");
            assert_eq!(app.st.title(), "RustyLab", "{what}");
            assert!(app.held.reading.is_none());
            // the new connection itself was not wiped
            let kind = app.st.rt.as_ref().map(|(k, _)| *k);
            assert_eq!(kind, match what { "OpenWrt" => Some(None), "other" => Some(Some(connect::Kind::TpLink)), _ => None }, "{what}");
            assert!(app.st.rt.iter().all(|(_, l)| l.status.is_none()), "{what}");
        }
    }

    #[test]
    fn a_router_without_clients_shows_no_made_up_ones() {
        let mut app = App::with_state(State { rt: Some((None, Default::default())), ..State::default() });
        assert!(app.sim.devices.is_empty() && app.sim.containers.is_empty());
        app.receive(reading(openwrt::Snapshot::default()), Instant::now(), 0.0);
        assert!(app.sim.devices.is_empty() && app.sim.containers.is_empty());
        assert!(!app.sample_sim.devices.is_empty());
    }

    #[test]
    fn auto_keeps_the_openwrt_user_unless_one_was_typed() {
        use connect::detect::Found;
        for (typed, used) in [("", "root"), (" ", "root"), ("ops", "ops")] {
            let mut app = App::with_state(State { rt_user: typed.into(), rt_pass: "p".into(), ..State::default() });
            app.connect_found(Ok(Found::OpenWrt));
            assert_eq!((app.st.ow_user.as_str(), app.st.ow_pass.as_str(), app.st.ow_connect), (used, "p", Some(true)));
        }
    }

    #[test]
    fn pause_holds_the_readings_and_resume_shows_the_newest() {
        let mut app = connected("gw");
        let t = Instant::now();
        let after = |s| t + std::time::Duration::from_secs(s);
        app.st.live = false;
        let mut with_table = snapshot("gw", 2000);
        with_table.conntrack = Some("table".into());
        with_table.conntrack_asked = true;
        with_table.hw = Some(openwrt::Hardware { ports: Ok(vec![]), radios: Ok(vec![]), wan_port: Some("eth1".into()), at: t });
        with_table.containers.as_mut().unwrap()[0].running = false;
        app.receive(reading(with_table), after(1), 0.0);
        app.receive(reading(openwrt::Snapshot { containers: None, ..snapshot("gw", 3000) }), after(2), 0.0);
        app.show_held();
        let shown = |app: &App| app.sim.real.as_ref().unwrap().snap.rx_bytes.unwrap();
        let polls = |app: &App| app.st.rt.as_ref().unwrap().1.hist.len();
        assert_eq!((shown(&app), polls(&app), app.sim.containers[0].running), (1000, 1, true));
        // a failure is told at once
        app.receive(Err("gone".into()), after(3), 0.0);
        assert_eq!(app.st.rt.as_ref().unwrap().1.error.as_deref(), Some("gone"));
        assert_eq!((shown(&app), polls(&app)), (1000, 1));

        app.st.live = true;
        app.show_held();
        assert_eq!((shown(&app), polls(&app), app.sim.containers[0].running), (3000, 3, false));
        assert_eq!(app.sim.real.as_ref().unwrap().snap.conntrack.as_deref(), Some("table"), "asked for less often, still the newest");
        assert_eq!(app.sim.real.as_ref().unwrap().snap.hw.as_ref().unwrap().wan_port.as_deref(), Some("eth1"));
        assert_eq!(app.st.rt.as_ref().unwrap().1.error.as_deref(), Some("gone"));
        app.show_held();
        assert_eq!(polls(&app), 3, "shown once");
    }

    #[test]
    fn a_router_connected_while_paused_still_appears() {
        let mut app = App::with_state(State { live: false, rt: Some((None, Default::default())), ..State::default() });
        app.receive(reading(snapshot("gw", 1)), Instant::now(), 0.0);
        assert!(app.sim.real.is_some());
        let mut app = App::with_state(State { live: false, rt: Some((Some(connect::Kind::Upnp), Default::default())), ..State::default() });
        app.receive(Ok(Reading::Other(connect::Status { load1: Some(1.0), ..Default::default() })), Instant::now(), 0.0);
        app.receive(Ok(Reading::Other(connect::Status { load1: Some(2.0), ..Default::default() })), Instant::now(), 0.0);
        let load = |app: &App| app.st.rt.as_ref().unwrap().1.status.as_ref().unwrap().load1;
        assert_eq!(load(&app), Some(1.0));
        app.st.live = true;
        app.show_held();
        assert_eq!(load(&app), Some(2.0));
    }

    #[test]
    fn news_of_the_router_become_a_message_but_not_over_the_sample_home() {
        let joined = || { let mut s = snapshot("gw", 2); s.leases.as_mut().unwrap().push(openwrt::Lease { hostname: "guest".into(), ip: "192.0.2.6".into(), mac: "02:00:00:00:00:02".into() }); s };
        for (sample, on, told) in [(false, true, true), (true, true, false), (false, false, false)] {
            let mut app = connected("gw");
            assert!(app.st.toast.is_none(), "the first reading is no news");
            app.st.sample = sample;
            app.st.notify[watch::DEVICE] = on;
            app.receive(reading(joined()), Instant::now(), 5.0);
            assert_eq!(app.st.toast.as_ref().is_some_and(|(m, _)| m.contains("guest")), told);
        }
    }

    #[test]
    fn the_users_name_for_the_gateway_wins() {
        let mut st = State::default();
        assert_eq!(st.title(), "RustyLab");
        st.hostname = "gw".into();
        assert_eq!(st.title(), "gw");
        st.gw_name = "Home".into();
        assert_eq!((st.title(), st.own_name()), ("Home", "gw"));
    }
}
