//! Draws the pages of a connected router without a window and looks at what is on the screen.
use super::{console, router};
use crate::connect::{worker::Live, Client, Kind, Status};
use crate::openwrt::{Cmd, ContainerInfo, Hardware, History, Lease, Metrics, Missing, Ping, Radio, Real, Snapshot, Station, Step, WifiNetwork};
use crate::sim::Sim;
use crate::{i18n, search, theme, Module, State};
use egui::{pos2, vec2, Color32, Event, Key, Pos2, Rect, Shape};
use std::time::Instant;

struct Text {
    text: String,
    rect: Rect,
    clip: Rect,
}

/// The window without its title bar: menu, page, search and dialog.
struct Screen {
    ctx: egui::Context,
    size: egui::Vec2,
    shapes: Vec<egui::epaint::ClippedShape>,
}

/// The smallest window, but high enough to draw every row.
const SMALL: egui::Vec2 = vec2(980.0, 2000.0);

impl Screen {
    fn new(size: egui::Vec2) -> Screen {
        let ctx = egui::Context::default();
        theme::apply(&ctx, false);
        Screen { ctx, size, shapes: Vec::new() }
    }

    fn draw(&mut self, sim: &mut Sim, st: &mut State, events: Vec<Event>) {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)), events, focused: true, ..Default::default() };
        let out = crate::draw_frame(&self.ctx, input, |ui| {
            let ctx = &ui.ctx().clone();
            router::leave_empty_page(sim, st);
            egui::Panel::left("rail").exact_size(if st.rail_open { 232.0 } else { 58.0 }).resizable(false).frame(egui::Frame::new()).show(ui, |ui| crate::App::rail(ui, sim, st));
            egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| super::show(ui, sim, st));
            search::handle_shortcut(ctx, st);
            search::show(ctx, sim, st);
            console::confirm_dialog(ctx, sim, st);
        });
        self.shapes = out.shapes;
    }

    /// Frames until the layout is final.
    fn settle(&mut self, sim: &mut Sim, st: &mut State) {
        for _ in 0..3 {
            self.draw(sim, st, vec![]);
        }
    }

    fn texts(&self) -> Vec<Text> {
        fn walk(shape: &Shape, clip: Rect, out: &mut Vec<Text>) {
            match shape {
                Shape::Text(t) if !t.galley.text().is_empty() => out.push(Text { text: t.galley.text().into(), rect: t.visual_bounding_rect(), clip }),
                Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        self.shapes.iter().for_each(|c| walk(&c.shape, c.clip_rect, &mut out));
        out
    }

    fn shown(&self) -> String {
        self.texts().into_iter().map(|t| t.text + "\n").collect()
    }

    fn click(&mut self, sim: &mut Sim, st: &mut State, text: &str) {
        let pos = self.texts().iter().find(|t| t.text == text).unwrap_or_else(|| panic!("no {text}: {}", self.shown())).rect.center();
        self.click_at(sim, st, pos);
    }

    fn click_at(&mut self, sim: &mut Sim, st: &mut State, pos: Pos2) {
        let button = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.draw(sim, st, vec![Event::PointerMoved(pos)]);
        self.draw(sim, st, vec![button(true)]);
        self.draw(sim, st, vec![button(false)]);
        self.draw(sim, st, vec![]);
    }

    fn key(&mut self, sim: &mut Sim, st: &mut State, key: Key) {
        let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        self.draw(sim, st, vec![event(true)]);
        self.draw(sim, st, vec![event(false)]);
    }

    /// Outlines of the control that has the keyboard.
    fn focus_rings(&self) -> usize {
        fn count(s: &Shape) -> usize {
            match s {
                Shape::Rect(r) if r.stroke.width == 2.0 && r.stroke.color == theme::LIGHT.blue => 1,
                Shape::Vec(v) => v.iter().map(count).sum(),
                _ => 0,
            }
        }
        self.shapes.iter().map(|c| count(&c.shape)).sum()
    }
}

fn client(name: &str, n: u8, link: &str) -> Client {
    Client { name: name.into(), ip: format!("192.168.100.{n}"), mac: format!("02:00:00:00:00:{n:02x}"), rx_bytes: None, tx_bytes: None, link: link.into() }
}

fn state(kind: Option<Kind>, results: Vec<Result<Status, String>>) -> State {
    let mut live = Live::default();
    results.into_iter().for_each(|r| live.update(r, Instant::now()));
    State { rt: Some((kind, live)), gw_name: "gw-1".into(), ..State::default() }
}

fn openwrt() -> (Sim, State) {
    let lease = |name: &str, n: u8| Lease { hostname: name.into(), ip: format!("192.168.100.{n}"), mac: format!("02:00:00:00:00:{n:02x}") };
    let container = |name: &str, running: bool, status: &str| ContainerInfo { name: name.into(), image: "example/web".into(), running, port: String::new(), status: status.into() };
    let snap = Snapshot {
        hostname: "gw-1".into(),
        model: "Example Box 3000".into(),
        uptime_s: 93_784,
        load1: 0.42,
        mem_total: 16_200_000_000,
        mem_free: 9_000_000_000,
        rx_bytes: Some(5_000_000_000),
        tx_bytes: Some(900_000_000),
        wan_ip: Some("203.0.113.77".into()),
        temp_c: Some(46.0),
        leases: Some(vec![lease("Console", 10), lease("a-very-long-device-name-of-the-living-room", 121), lease("", 12)]),
        paused: Some(vec!["02:00:00:00:00:0c".into()]),
        containers: Some(vec![container("Settings", true, "Up 3 hours"), container("a-long-container-name-for-backups", false, "Exited (0) 1 hour ago")]),
        ..Default::default()
    };
    let st = state(None, vec![Ok(router::from_openwrt(&snap)), Ok(router::from_openwrt(&snap))]);
    let mut sim = Sim::new();
    sim.real = Some(Real::new(snap));
    (sim, st)
}

fn fibre() -> State {
    let status = Status {
        model: Some("Example Fibre".into()),
        uptime_s: Some(93_784),
        wan_ip: Some("203.0.113.77".into()),
        wan_rx_bytes: Some(5_000_000_000),
        wan_tx_bytes: Some(900_000_000),
        clients: Some(vec![client("Console", 10, "LAN2"), client("tablet-of-the-upper-floor", 11, "Wi-Fi SSID1")]),
        extra: vec![("Processor", "7%".into()), ("Memory used", "41%".into()), ("Software version", "V5R020C00S115-example".into()), ("Optical signal received", "-19.5 dBm".into())],
        ..Default::default()
    };
    state(Some(Kind::HuaweiOnt), vec![Ok(status.clone()), Ok(status)])
}

const REAL_PAGES: [Module; 4] = [Module::Overview, Module::Clients, Module::Docker, Module::Console];

#[test]
fn everything_fits_the_smallest_window() {
    for lang in 0..i18n::LANGS.len() {
        i18n::set(lang);
        for rail_open in [false, true] {
            for kind in 0..3 {
                let ours = kind != 1;
                for (m, tab) in REAL_PAGES.map(|m| (m, 0)).into_iter().chain([(Module::Hardware, 0), (Module::Hardware, 1), (Module::Timeline, 0)]) {
                    let (mut sim, mut st) = match kind { 0 => openwrt(), 1 => (Sim::new(), fibre()), _ => measured() };
                    if !router::available(&sim, &st, m) {
                        continue;
                    }
                    st.rail_open = rail_open;
                    st.go(m, tab);
                    let mut screen = Screen::new(SMALL);
                    screen.settle(&mut sim, &mut st);
                    let at = format!("{} menu {rail_open} router {kind} {m:?} {tab}", i18n::LANGS[lang].code);
                    let texts = screen.texts();
                    for t in &texts {
                        assert!(t.rect.left() >= t.clip.left() - 1.0 && t.rect.right() <= t.clip.right() + 1.0, "{at}: '{}' is cut off, {:?} in {:?}", t.text, t.rect, t.clip);
                    }
                    for (i, a) in texts.iter().enumerate() {
                        for b in &texts[i + 1..] {
                            let common = a.rect.intersect(b.rect);
                            assert!(common.width() < 2.0 || common.height() < 4.0, "{at}: '{}' lies over '{}'", a.text, b.text);
                        }
                    }
                    if ours && matches!(m, Module::Overview | Module::Clients) {
                        screen.click(&mut sim, &mut st, &i18n::tr("Pause internet"));
                        assert_eq!(st.cmds, [Cmd::Pause { mac: "02:00:00:00:00:0a".into(), pause: true }], "{at}");
                    }
                }
            }
        }
    }
}

/// Every text that is the same in English and in another language must come from the router, or
/// be a word that the language files say is the same.
#[test]
fn real_pages_are_translated() {
    let data = |t: &str| {
        let known = ["host.example", "radio0", "Console", "a-very-long", "Example", "192.168.", "02:00", "203.0.", "Settings", "a-long-con", "Up 3 hours", "Exited", "gw-1", "tablet-of", "LAN2", "Wi-Fi SSID1", "Upload —  /  Download —", "V5R0", "dBm", "°C"];
        known.iter().any(|k| t.contains(k)) || !t.chars().any(char::is_alphabetic)
    };
    let units = |t: &str| t.split(|c: char| !c.is_alphabetic()).all(|w| ["", "GB", "MB", "Mbps", "Kbps", "Gbps", "K", "M", "h", "min", "ms", "GHz", "MHz", "CH", "dBm"].contains(&w));
    let cases: [fn() -> (Sim, State); 6] = [
        measured,
        openwrt,
        || (Sim::new(), fibre()),
        || (Sim::new(), state(None, vec![])),
        || (Sim::new(), state(None, vec![Err("access denied (wrong password or missing permission)".into())])),
        || (Sim::new(), state(Some(Kind::Upnp), vec![Ok(Status::default()), Err("cannot reach the router".into())])),
    ];
    let mut bad = std::collections::BTreeSet::new();
    for (n, case) in cases.iter().enumerate() {
        for m in REAL_PAGES.into_iter().chain([Module::Hardware, Module::Timeline, Module::Topology]) {
            let texts = |lang: usize| {
                i18n::set(lang);
                let (mut sim, mut st) = case();
                st.rail_open = true;
                st.go(m, 0);
                let mut screen = Screen::new(vec2(1280.0, 2000.0));
                screen.settle(&mut sim, &mut st);
                let mut all: Vec<String> = screen.texts().into_iter().map(|t| t.text).collect();
                all.push(router::centre_title(&st));
                if m == Module::Console && st.module == m {
                    for i in console::offered(&sim, &st) {
                        st.confirm = Some(i);
                        screen.settle(&mut sim, &mut st);
                        all.extend(screen.texts().into_iter().map(|t| t.text));
                        console::run_action(&mut sim, &mut st, i, 0.0);
                        all.push(st.toast.take().unwrap().0);
                    }
                }
                all
            };
            let english = texts(0);
            for lang in 1..i18n::LANGS.len() {
                for t in texts(lang) {
                    let same_word = i18n::parse(i18n::LANGS[lang].text()).iter().any(|(k, v)| k == v && *k == t.trim_start_matches(|c: char| c.is_numeric() || c == ' '));
                    if english.contains(&t) && !data(&t) && !units(&t) && !same_word {
                        bad.insert(format!("{} case {n} {m:?}: {t}", i18n::LANGS[lang].code));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "not translated: {bad:#?}");
}

#[test]
fn names_from_the_network_are_not_translated() {
    i18n::set(1);
    let (mut sim, mut st) = openwrt();
    let mut screen = Screen::new(vec2(1280.0, 2000.0));
    screen.settle(&mut sim, &mut st);
    let shown = screen.shown();
    assert!(shown.lines().filter(|l| *l == "Console").count() >= 2 && shown.lines().any(|l| l == "Settings"), "{shown}");
    assert!(!shown.contains("Konzola"), "{shown}");
}

#[test]
fn three_states_of_the_connection() {
    let why = "access denied (wrong password or missing permission)";
    let show = |results, m| {
        let (mut sim, mut st) = (Sim::new(), state(None, results));
        st.go(m, 0);
        let mut screen = Screen::new(vec2(1280.0, 800.0));
        screen.settle(&mut sim, &mut st);
        screen.shown()
    };
    for m in [Module::Overview, Module::Clients] {
        let waiting = show(vec![], m);
        assert!(waiting.contains("Waiting for the first reading…") && !waiting.contains("not reported"), "{waiting}");
        let failed = show(vec![Err(why.into())], m);
        assert!(failed.contains(why) && failed.contains("Could not connect"), "{failed}");
        assert!(!failed.contains("Waiting") && !failed.contains("not reported"), "{failed}");
        // the last reading stays when the router stops answering
        let lost = show(vec![Ok(Status { model: Some("Box".into()), clients: Some(vec![]), ..Default::default() }), Err(why.into())], m);
        assert!(lost.contains("Box") && lost.contains(&format!("Router problem: {why}")) && !lost.contains("Could not connect"), "{lost}");
    }
}

#[test]
fn sockets_are_drawn_only_when_the_ports_are_known() {
    fn sockets(s: &Shape) -> usize {
        match s {
            Shape::Rect(r) if r.fill == Color32::from_rgb(0xc9, 0xcd, 0xd6) => 1,
            Shape::Vec(v) => v.iter().map(sockets).sum(),
            _ => 0,
        }
    }
    let count = |mut sim: Sim, mut st: State| {
        let mut screen = Screen::new(vec2(1280.0, 800.0));
        screen.settle(&mut sim, &mut st);
        screen.shapes.iter().map(|c| sockets(&c.shape)).sum::<usize>()
    };
    let (sim, st) = openwrt();
    assert_eq!(count(sim, st), 0);
    assert_eq!(count(Sim::new(), state(None, vec![])), 0);
    assert_eq!(count(Sim::new(), fibre()), 4);
}

fn found(sim: &Sim, st: &State, query: &str) -> Vec<String> {
    search::results(sim, st, query).into_iter().map(|i| i.title).collect()
}

#[test]
fn search_offers_only_what_works() {
    let sim = Sim::new();
    let none = State::default();
    let sample = State { sample: true, ..State::default() };
    for (st, actions) in [(&none, false), (&fibre(), false), (&sample, true)] {
        assert_eq!(found(&sim, st, "restart gateway").contains(&"Restart gateway".to_string()), actions);
        assert_eq!(found(&sim, st, "token").is_empty(), !actions);
        assert_eq!(found(&sim, st, "bluetooth").is_empty(), !actions);
        assert_eq!(found(&sim, st, "refresh proxy").is_empty(), !actions);
    }
    let (sim, st) = openwrt();
    assert!(found(&sim, &st, "restart gateway").contains(&"Restart gateway".to_string()));
    assert!(found(&sim, &st, "refresh proxy").is_empty() && found(&sim, &st, "bluetooth").is_empty());
    assert!(found(&sim, &st, "playstation").is_empty(), "no sample devices");
}

#[test]
fn search_opens_real_devices_and_containers() {
    let (mut sim, mut st) = openwrt();
    let mut screen = Screen::new(vec2(1280.0, 800.0));
    for (query, page, shown, hidden) in [("living-room", Module::Clients, "a-very-long", "192.168.100.10"), ("02:00:00:00:00:0c", Module::Clients, "192.168.100.12", "a-very-long"), ("backups", Module::Docker, "a-long-container", "Up 3 hours")] {
        st.search_open = true;
        st.search = query.into();
        // a band chosen earlier must not hide what was searched for
        st.cl_filter = 1;
        screen.key(&mut sim, &mut st, Key::Enter);
        screen.settle(&mut sim, &mut st);
        assert_eq!((st.module, st.search_open, st.cl_sel), (page, false, None), "{query}");
        let text = screen.shown();
        assert!(text.contains(shown) && !text.contains(hidden), "{query}: {text}");
    }
    let mut st = fibre();
    assert_eq!(found(&sim, &st, "upper-floor"), ["tablet-of-the-upper-floor"]);
    assert!(found(&sim, &st, "backups").is_empty(), "containers belong to OpenWrt");
    // a card that is not on the page leaves no request behind
    st.settings_focus = Some(4);
    st.go(Module::Settings, 0);
    screen.settle(&mut Sim::new(), &mut st);
    assert_eq!(st.settings_focus, None);
}

#[test]
fn bluetooth_belongs_to_the_sample_home() {
    let mut st = fibre();
    assert_eq!(router::tabs(&st, Module::Clients), ["Network clients"]);
    st.go(Module::Clients, 1);
    router::leave_empty_page(&Sim::new(), &mut st);
    assert_eq!(st.tab[Module::Clients.idx()], 0);
    st.sample = true;
    assert_eq!(router::tabs(&st, Module::Clients).len(), 2);
}

#[test]
fn console_says_what_happens() {
    let toast = |sim: &mut Sim, st: &mut State, i| {
        console::start(sim, st, i, 0.0);
        st.toast.take().map(|t| t.0).unwrap_or_default()
    };
    let (mut sim, mut st) = openwrt();
    assert!(!console::offered(&sim, &st).contains(&2), "no proxy on a real router");
    assert!(console::ACTIONS[3].1.contains(console::SNAPSHOT_FILE));
    toast(&mut sim, &mut st, 3);
    assert!(matches!(&st.cmds[..], [Cmd::Exec { label, params, .. }] if label == console::SNAPSHOT && params[1] == console::SNAPSHOT_FILE));
    st.cmds.clear();
    assert_eq!(toast(&mut sim, &mut st, 4), "");
    assert_eq!((st.confirm, st.cmds.len()), (Some(4), 0), "asks first");

    let mut sim = Sim::new();
    for (results, want) in [(vec![], "still connecting"), (vec![Err("bad reply".into())], "not connected")] {
        let mut st = state(None, results);
        for i in console::offered(&sim, &st) {
            assert!(toast(&mut sim, &mut st, i).contains(want));
            assert!(st.confirm.is_none() && st.cmds.is_empty());
        }
    }
    let mut st = State { sample: true, ..State::default() };
    assert_eq!(console::offered(&sim, &st).len(), console::ACTIONS.len());
    assert!(toast(&mut sim, &mut st, 1).contains("sample data") && st.cmds.is_empty());
}

#[test]
fn keyboard_marks_the_focus_and_answers_the_dialog() {
    let (mut sim, mut st) = openwrt();
    st.go(Module::Console, 0);
    let mut screen = Screen::new(vec2(1280.0, 800.0));
    screen.settle(&mut sim, &mut st);
    assert_eq!(screen.focus_rings(), 0);
    // menu button, 6 open pages, settings, then the first tile: "Restart gateway"
    let stops = 2 + Module::ALL.iter().filter(|m| **m != Module::Settings && router::available(&sim, &st, **m)).count();
    for _ in 0..=stops {
        screen.key(&mut sim, &mut st, Key::Tab);
        assert_eq!(screen.focus_rings(), 1);
    }
    screen.key(&mut sim, &mut st, Key::Enter);
    screen.settle(&mut sim, &mut st);
    assert_eq!((st.confirm, st.cmds.len()), (Some(0), 0));
    // Enter alone does not confirm: "Cancel" has the focus
    screen.key(&mut sim, &mut st, Key::Enter);
    assert_eq!((st.confirm, st.cmds.len()), (None, 0));
    screen.settle(&mut sim, &mut st);
    // the tile has the focus back; Esc cancels too
    screen.key(&mut sim, &mut st, Key::Enter);
    screen.settle(&mut sim, &mut st);
    assert_eq!(st.confirm, Some(0));
    screen.key(&mut sim, &mut st, Key::Escape);
    assert_eq!((st.confirm, st.cmds.len()), (None, 0));
    screen.settle(&mut sim, &mut st);
    // with the focus on "Confirm" Enter runs it
    screen.key(&mut sim, &mut st, Key::Enter);
    screen.settle(&mut sim, &mut st);
    screen.key(&mut sim, &mut st, Key::Tab);
    screen.key(&mut sim, &mut st, Key::Enter);
    assert_eq!((st.confirm, &st.cmds[..]), (None, &[Cmd::Reboot][..]));
}

#[test]
fn the_page_behind_the_dialog_is_blocked() {
    let (mut sim, mut st) = openwrt();
    st.go(Module::Console, 0);
    st.confirm = Some(0);
    let mut screen = Screen::new(vec2(1280.0, 800.0));
    screen.settle(&mut sim, &mut st);
    screen.key(&mut sim, &mut st, Key::Slash);
    assert!(!st.search_open);
    screen.click(&mut sim, &mut st, "Flush DNS cache");
    assert!(st.cmds.is_empty() && st.confirm.is_none(), "a click beside the dialog only closes it");
}

#[test]
fn icon_buttons_and_segments_show_the_focus() {
    let ctx = egui::Context::default();
    theme::apply(&ctx, false);
    let mut screen = Screen { ctx, size: vec2(400.0, 200.0), shapes: vec![] };
    let mut sel = 0;
    for stop in 0..4 {
        let tab = Event::Key { key: Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        for events in [vec![tab], vec![]] {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), screen.size)), events, focused: true, ..Default::default() };
            screen.shapes = crate::draw_frame(&screen.ctx, input, |ui| {
                crate::widgets::icon_button(ui, crate::icons::Icon::Search, false, "Search");
                crate::widgets::seg(ui, &mut sel, &["A", "B"], false);
                crate::widgets::button(ui, "Stop", false);
            })
            .shapes;
        }
        assert_eq!(screen.focus_rings(), 1, "stop {stop}");
    }
}

#[test]
fn sample_container_details_belong_to_the_chosen_one() {
    let mut sim = Sim::new();
    let mut st = State { sample: true, ..State::default() };
    st.go(Module::Docker, 0);
    let mut screen = Screen::new(vec2(1280.0, 2000.0));
    screen.settle(&mut sim, &mut st);
    let second = sim.containers[1].name;
    assert!(screen.shown().contains(second) && !screen.shown().contains("Image version"));
    st.docker.open(second);
    screen.settle(&mut sim, &mut st);
    assert!(screen.shown().contains("Sampled every 5 min"), "{}", screen.shown());
    for (tab, text) in [("Config", "Restart policy"), ("Logs", "request handled in"), ("Trend", "Resource usage, last 24 hours")] {
        screen.click(&mut sim, &mut st, tab);
        screen.settle(&mut sim, &mut st);
        assert!(screen.shown().contains(text), "{tab}: {}", screen.shown());
    }
    screen.click(&mut sim, &mut st, "Close");
    screen.settle(&mut sim, &mut st);
    assert!(!screen.shown().contains("Sampled every 5 min"));
    // the management container shows its routes
    st.docker.open("caddy-tls");
    screen.settle(&mut sim, &mut st);
    screen.click(&mut sim, &mut st, "Routes");
    screen.settle(&mut sim, &mut st);
    assert!(screen.shown().contains("media.example.com"), "{}", screen.shown());
    // the smallest window and every language draw it too
    for lang in 0..i18n::LANGS.len() {
        i18n::set(lang);
        let mut small = Screen::new(SMALL);
        small.settle(&mut sim, &mut st);
    }
    i18n::set(0);
}

#[test]
fn containers_come_from_the_agent_when_there_is_one() {
    let (addr, _, log) = crate::server::testkit::up_odd("docker-page", |cmd| {
        cmd.starts_with("docker ps -a --no-trunc").then(|| Ok(r#"{"ID":"0123456789ab","Names":"demo-web","Image":"example/web","State":"running","Status":"Up 3 hours","Ports":"0.0.0.0:8080->80/tcp","Networks":"bridge","Labels":""}"#.into()))
    });
    let mut sim = Sim::empty();
    let mut st = State::default();
    st.agent_url = format!("http://{addr}");
    st.agent.connect(&st.agent_url, "pw");
    st.go(Module::Docker, 0);
    let mut screen = Screen::new(vec2(1280.0, 800.0));
    let wait = |screen: &mut Screen, sim: &mut Sim, st: &mut State, text: &str| {
        for _ in 0..500 {
            screen.settle(sim, st);
            if screen.shown().contains(text) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("{text}: {}", screen.shown());
    };
    wait(&mut screen, &mut sim, &mut st, "demo-web");
    let restarts = || log.lock().unwrap().iter().filter(|l| l.starts_with("docker restart")).count();
    // the table has icons only; the details write the buttons out
    st.docker.open("demo-web");
    screen.settle(&mut sim, &mut st);
    screen.click(&mut sim, &mut st, "Restart");
    screen.settle(&mut sim, &mut st);
    assert_eq!(restarts(), 0, "one press does nothing");
    // the dialog is closed: the row keeps the waiting button, written out
    screen.click(&mut sim, &mut st, "Close");
    screen.settle(&mut sim, &mut st);
    screen.click(&mut sim, &mut st, "Confirm restart");
    for _ in 0..500 {
        if restarts() == 1 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("not restarted");
}

/// A router that tells everything the agent can measure: three devices, two of them on Wi-Fi,
/// and six hours of history with one outage.
fn measured() -> (Sim, State) {
    let (mut sim, st) = openwrt();
    let station = |n: u8, signal, up: f32, down: f32| Station { mac: format!("02:00:00:00:00:{n:02x}"), signal, rx_link: Some(400.0), tx_link: Some(600.0), rx_bytes: Some(7_000_000), tx_bytes: Some(3_000_000_000), rx_mbps: Some(up), tx_mbps: Some(down) };
    let network = |ssid: &str, stations| WifiNetwork { device: "phy0-ap0".into(), ssid: ssid.into(), mode: "ap".into(), noise: None, stations };
    let radio = |band, networks| Radio { name: "radio0".into(), up: Some(true), band: Some(band), channel: Some("36".into()), width_mhz: Some(80), networks };
    let radios = vec![radio("5 GHz", vec![network("Example-Home", Ok(vec![station(10, None, 2.5, 31.0), station(121, None, 0.0, 0.2)]))])];
    let steps = (0..72).rev().map(|i| {
        let up = !(20..23).contains(&i);
        Step { age_s: i * 300, rx: Some(if up { 50_000_000 } else { 0 }), tx: Some(if up { 10_000_000 } else { 0 }), up: Some(up) }
    });
    let real = sim.real.as_mut().unwrap();
    real.snap.hw = Some(Hardware { ports: Err(Missing::Failed), radios: Ok(radios), wan_port: None, at: crate::clock::Instant::now() });
    real.snap.history = Some(History { step_s: 300, steps: steps.collect() });
    real.snap.metrics = Metrics {
        cpu: Some(7.4),
        connections: Some((1234, 65536)),
        disk: Some((4_000_000_000, 1_000_000_000)),
        pings: vec![Ping { host: "one.host.example".into(), ms: Some(9.5) }, Ping { host: "two.host.example".into(), ms: None }],
    };
    let status = router::from_openwrt(&real.snap);
    let mut st = State { rt: state(None, vec![Ok(status.clone()), Ok(status)]).rt, ..st };
    st.rail_open = false;
    (sim, st)
}

fn page(sim: &mut Sim, st: &mut State, m: Module, tab: usize) -> Screen {
    st.go(m, tab);
    let mut screen = Screen::new(vec2(1280.0, 2000.0));
    screen.settle(sim, st);
    screen
}

fn assert_shows(screen: &Screen, wanted: &[&str]) {
    let shown = screen.shown();
    for w in wanted {
        assert!(shown.lines().any(|l| l.trim() == *w), "no '{w}' in: {shown}");
    }
}

#[test]
fn measurements_are_shown_where_they_are_known() {
    let (mut sim, mut st) = measured();
    let overview = page(&mut sim, &mut st, Module::Overview, 0);
    assert_shows(&overview, &["7%", "1234 / 65536", "75% / 4.0 GB", "Latency", "9.5 ms", "no answer", "one.host.example"]);
    // 69 steps up with 60 MB each, in six hours
    assert_shows(&overview, &["Total over 6 h", "4.1 GB over 6 h", "Line health over 6 h", "95.83%", "Link drops: 1"]);
    assert_shows(&overview, &["Top live traffic", "Since it joined", "This router's Wi-Fi does not report signal strength.", "Firewall zones", "1234"]);
    assert!(!overview.shown().contains("Good "), "{}", overview.shown());
    assert_shows(&page(&mut sim, &mut st, Module::Hardware, 0), &["1234 / 65536", "75% / 4.0 GB"]);
    let timeline = page(&mut sim, &mut st, Module::Timeline, 0);
    assert_shows(&timeline, &["Link was down for at most 15 min, until 1 h 40 min ago", "Now", "Link up"]);
    assert_shows(&page(&mut sim, &mut st, Module::Speed, 0), &[]);

    // nothing measured: no rows, no zeros, and no way into the time machine
    let (mut sim, mut st) = openwrt();
    let shown = page(&mut sim, &mut st, Module::Overview, 0).shown();
    for absent in ["CPU", "Connections", "Storage", "Latency", "24-hour", "Line health", "line health", "Link drops", "Since it joined"] {
        assert!(!shown.contains(absent), "{absent}: {shown}");
    }
    assert!(!router::available(&sim, &st, Module::Timeline));
    sim.real.as_mut().unwrap().snap.history = Some(History { step_s: 300, steps: vec![Step::default()] });
    assert!(!router::available(&sim, &st, Module::Timeline), "a history without one reading is none");
}

/// A coverage scale without a dot says why, each reason once.
#[test]
fn an_empty_coverage_scale_says_why() {
    let nobody = "No device is connected to 5 GHz right now.";
    let silent = "This router's Wi-Fi does not report signal strength.";
    let package = "Connected devices and their signal need the package rpcd-mod-iwinfo on the router.";
    let failed = "The router did not answer this question.";
    let station = |signal| Station { mac: "02:00:00:00:00:0a".into(), signal, rx_link: None, tx_link: None, rx_bytes: None, tx_bytes: None, rx_mbps: None, tx_mbps: None };
    let cases = [
        (vec![Ok(vec![])], Some(nobody)),
        (vec![Ok(vec![station(None)])], Some(silent)),
        (vec![Err(Missing::NotInstalled)], Some(package)),
        (vec![Err(Missing::Failed)], Some(failed)),
        // one access point that did not answer: nobody can tell that there is no one
        (vec![Ok(vec![]), Err(Missing::Failed)], Some(failed)),
        (vec![Ok(vec![station(Some(-50))])], None),
    ];
    for (answers, wanted) in cases {
        let (mut sim, mut st) = measured();
        let radios = sim.real.as_mut().unwrap().snap.hw.as_mut().unwrap().radios.as_mut().unwrap();
        let like = radios[0].networks[0].clone();
        radios[0].networks = answers.into_iter().map(|stations| WifiNetwork { stations, ..like.clone() }).collect();
        let shown = page(&mut sim, &mut st, Module::Overview, 0).shown();
        for reason in [nobody, silent, package, failed] {
            let times = shown.lines().filter(|l| l.trim() == reason).count();
            assert_eq!(times, usize::from(wanted == Some(reason)), "'{reason}' in: {shown}");
        }
    }
}

/// The access point counts what it receives, which is what the device sends.
#[test]
fn what_the_access_point_receives_is_the_upload() {
    let (mut sim, mut st) = measured();
    let client = &router::from_openwrt(&sim.real.as_ref().unwrap().snap).clients.unwrap()[0];
    assert_eq!((client.tx_bytes, client.rx_bytes), (Some(7_000_000), Some(3_000_000_000)));
    let text = page(&mut sim, &mut st, Module::Overview, 0).texts();
    // the arrows are painted: the upload stands left of the download
    let left = |t: &str| text.iter().filter(|x| x.text.trim() == t).map(|x| x.rect.left()).fold(f32::MAX, f32::min);
    let top = |t: &str| text.iter().filter(|x| x.text.trim() == t).map(|x| x.rect.top()).fold(f32::MAX, f32::min);
    assert!(left("2.5 Mbps") < left("31.0 Mbps"));
    assert!(top("7.0 MB") < top("3.0 GB"));
    let clients = page(&mut sim, &mut st, Module::Clients, 0);
    assert_shows(&clients, &["Download now", "Upload now", "31.0 Mbps", "2.5 Mbps", "5 GHz", "Wired or unknown"]);
    // no signal told: a dash, not a number
    assert!(!clients.shown().contains("dBm"), "{}", clients.shown());
    let mut screen = clients;
    screen.click(&mut sim, &mut st, "Wired or unknown");
    screen.settle(&mut sim, &mut st);
    assert!(screen.shown().contains("192.168.100.12") && !screen.shown().contains("192.168.100.10"), "{}", screen.shown());
}

/// Corners of the download dots in the meshes of the links, four to a dot.
fn dots(screen: &Screen) -> usize {
    let down = theme::LIGHT.down.gamma_multiply(0.62);
    fn count(s: &Shape, down: egui::Color32) -> usize {
        match s {
            Shape::Mesh(m) => m.vertices.iter().filter(|v| v.color == down).count(),
            Shape::Vec(v) => v.iter().map(|s| count(s, down)).sum(),
            _ => 0,
        }
    }
    screen.shapes.iter().map(|c| count(&c.shape, down)).sum()
}

#[test]
fn dots_move_only_on_lines_with_a_known_speed() {
    let (mut sim, mut st) = openwrt();
    // one reading: not even the internet line has a speed
    st.rt = state(None, vec![Ok(router::from_openwrt(&sim.real.as_ref().unwrap().snap))]).rt;
    assert_eq!(dots(&page(&mut sim, &mut st, Module::Topology, 0)), 0);
    let (mut sim, mut st) = measured();
    st.rt = state(None, vec![Ok(router::from_openwrt(&sim.real.as_ref().unwrap().snap))]).rt;
    let screen = page(&mut sim, &mut st, Module::Topology, 0);
    assert!(dots(&screen) > 0);
    assert_shows(&screen, &["31.0 Mbps", "2.5 Mbps"]);
    // the router stopped answering: the last speeds are not the speeds now
    st.rt.as_mut().unwrap().1.update(Err("cannot reach the router".into()), Instant::now());
    let screen = page(&mut sim, &mut st, Module::Topology, 0);
    assert_eq!(dots(&screen), 0);
    assert!(!screen.shown().contains("31.0 Mbps"), "{}", screen.shown());
}

/// The drawn router has one antenna for every network it sends out, none for one it joins.
#[test]
fn the_router_has_an_antenna_per_access_point() {
    fn count(s: &Shape) -> usize {
        match s {
            Shape::Rect(r) if r.fill == super::overview::ANTENNA => 1,
            Shape::Vec(v) => v.iter().map(count).sum(),
            _ => 0,
        }
    }
    for modes in [vec![], vec!["sta"], vec!["ap"], vec!["ap", "ap", "sta"]] {
        let (mut sim, mut st) = measured();
        let radios = sim.real.as_mut().unwrap().snap.hw.as_mut().unwrap().radios.as_mut().unwrap();
        let like = radios[0].networks[0].clone();
        radios[0].networks = modes.iter().map(|mode| WifiNetwork { mode: mode.to_string(), ..like.clone() }).collect();
        let screen = page(&mut sim, &mut st, Module::Overview, 0);
        let drawn: usize = screen.shapes.iter().map(|c| count(&c.shape)).sum();
        assert_eq!(drawn, modes.iter().filter(|m| **m == "ap").count(), "{modes:?}");
    }
}

#[test]
fn topology_labels_stay_in_their_boxes() {
    fn boxes(s: &Shape, out: &mut Vec<Rect>) {
        match s {
            Shape::Rect(r) if r.fill == theme::LIGHT.surface && r.rect.height() > 20.0 && r.rect.height() < 63.0 && r.rect.width() > 60.0 => out.push(r.rect),
            Shape::Vec(v) => v.iter().for_each(|s| boxes(s, out)),
            _ => {}
        }
    }
    for lang in 0..i18n::LANGS.len() {
        i18n::set(lang);
        let (mut sim, mut st) = measured();
        let real = sim.real.as_mut().unwrap();
        for s in real.snap.hw.iter_mut().flat_map(|h| h.radios.iter_mut().flatten()).flat_map(|r| &mut r.networks).flat_map(|n| n.stations.iter_mut().flatten()) {
            (s.rx_mbps, s.tx_mbps) = (Some(888.0), Some(999.0));
        }
        for l in real.snap.leases.iter_mut().flatten() {
            l.ip = "192.168.188.188".into();
        }
        let mut status = router::from_openwrt(&real.snap);
        let mut live = Live::default();
        let start = Instant::now();
        live.update(Ok(status.clone()), start);
        status.wan_rx_bytes = status.wan_rx_bytes.map(|b| b + 111_000_000);
        status.wan_tx_bytes = status.wan_tx_bytes.map(|b| b + 99_000_000);
        live.update(Ok(status), start + std::time::Duration::from_secs(1));
        st.rt = Some((None, live));
        let screen = page(&mut sim, &mut st, Module::Topology, 0);
        assert!(screen.shown().contains("792 Mbps") && screen.shown().contains("888 Mbps"), "{}", screen.shown());
        let all_texts = screen.texts();
        for (i, a) in all_texts.iter().enumerate() {
            for b in &all_texts[i + 1..] {
                let common = a.rect.intersect(b.rect);
                assert!(common.width() < 2.0 || common.height() < 4.0, "{}: '{}' lies over '{}'", i18n::LANGS[lang].code, a.text, b.text);
            }
        }
        let mut all = Vec::new();
        screen.shapes.iter().for_each(|c| boxes(&c.shape, &mut all));
        let texts = screen.texts();
        let wired = i18n::tr("Wired or unknown");
        assert!(texts.iter().any(|t| t.text == wired), "{wired}: {}", screen.shown());
        for t in &texts {
            if let Some(b) = all.iter().find(|b| b.contains(t.rect.center())) {
                assert!(b.contains_rect(t.rect), "{}: '{}' leaves its box, {:?} in {b:?}", i18n::LANGS[lang].code, t.text, t.rect);
            }
        }
    }
}

/// Some drivers count neither bytes nor anything to make a speed of, and tell no signal.
#[test]
fn columns_nobody_can_fill_are_left_out() {
    let (mut sim, mut st) = measured();
    let real = sim.real.as_mut().unwrap();
    for s in real.snap.hw.iter_mut().flat_map(|h| h.radios.iter_mut().flatten()).flat_map(|r| &mut r.networks).flat_map(|n| n.stations.iter_mut().flatten()) {
        (s.rx_bytes, s.tx_bytes, s.rx_mbps, s.tx_mbps) = (None, None, None, None);
    }
    st.rt = state(None, vec![Ok(router::from_openwrt(&real.snap))]).rt;
    for (m, tab) in [(Module::Clients, 0), (Module::Hardware, 1), (Module::Overview, 0)] {
        let shown = page(&mut sim, &mut st, m, tab).shown();
        for absent in ["Download now", "since joining", "Since it joined", "Speed and traffic are known"] {
            assert!(!shown.contains(absent), "{m:?} {absent}: {shown}");
        }
        // the overview has a "Live rate" of the internet line
        assert!(m == Module::Overview || !shown.contains("Live rate"), "{m:?}: {shown}");
        assert!(shown.contains("Signal") || m == Module::Overview, "{m:?}: {shown}");
    }
}

#[test]
fn topology_groups_open_close_and_lead_to_the_device() {
    let (mut sim, mut st) = (Sim::new(), State { sample: true, ..State::default() });
    let name = sim.devices.iter().find(|d| d.ap == 1).unwrap().name;
    let mut screen = page(&mut sim, &mut st, Module::Topology, 0);
    // a whole home starts with closed groups
    assert!(!screen.shown().contains(name), "{}", screen.shown());
    for (press, shown) in [("Expand all", true), ("Collapse all", false), ("Expand all", true)] {
        screen.click(&mut sim, &mut st, press);
        screen.settle(&mut sim, &mut st);
        assert_eq!(screen.shown().contains(name), shown, "{press}: {}", screen.shown());
    }
    screen.click(&mut sim, &mut st, name);
    screen.settle(&mut sim, &mut st);
    assert!(st.topology.spot.is_some());
    screen.click(&mut sim, &mut st, "Details");
    screen.settle(&mut sim, &mut st);
    st.find_route_client(&sim.devices);
    assert!(st.module == Module::Clients && st.cl_sel.is_some_and(|i| sim.devices[i].name == name));
}

/// Probes, the proxy's share and Tailscale come from the sample home or the agent; without
/// either, the overview offers none of them.
#[test]
fn the_overview_cards_need_somebody_to_ask() {
    let (mut sim, mut st) = measured();
    let shown = page(&mut sim, &mut st, Module::Overview, 0).shown();
    assert!(!shown.contains("Proxy share") && !shown.contains("Tailscale"), "{shown}");

    let (mut sim, mut st) = (Sim::new(), State { sample: true, ..State::default() });
    let sample = page(&mut sim, &mut st, Module::Overview, 0);
    assert_shows(&sample, &["Proxy share (24 h)", "40.0%"]);
    // five probes share a row, so a long host name is shortened
    assert!(sample.shown().contains("dns.exa"), "{}", sample.shown());
    st.ov_wan = 1;
    assert_shows(&page(&mut sim, &mut st, Module::Overview, 0), &["Tailnet address", "100.64.12.7", "2 / 1"]);
}

/// Every entry of the settings' side list stays open over the frames, on a router too.
#[test]
fn a_settings_section_stays_open() {
    let at = Module::Settings.idx();
    for sample in [true, false] {
        for (tab, name) in crate::pages::settings_net::SECTIONS {
            let (sim, mut st) = (Sim::new(), State { sample, ..State::default() });
            st.go(Module::Settings, tab);
            router::leave_empty_page(&sim, &mut st);
            assert_eq!(st.tab[at], tab, "{name}");
        }
    }
}
