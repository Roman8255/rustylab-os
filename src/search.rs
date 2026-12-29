//! Command palette: Cmd+K (macOS) / Ctrl+K (Windows, Linux) or "/" opens it.
//! It finds pages, every setting, quick actions, devices and containers.
use crate::icons::{self, Icon};
use crate::sim::Sim;
use crate::theme;
use crate::widgets::rt;
use crate::{Module, State};
use egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Key, Margin, Modifiers, Order, Rect, Sense, Stroke};

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Page(Module, usize),
    /// Open Settings and scroll to this card.
    Setting(usize),
    /// A device or container of the sample home.
    Client(usize),
    Container(usize),
    /// Open the page with a filter: how a real device or container is found.
    Find(Module, String),
    Console(usize),
    ToggleTheme,
    ToggleLive,
}

pub struct Item {
    pub group: &'static str,
    pub title: String,
    pub sub: String,
    pub keys: String,
    pub icon: Icon,
    pub action: Action,
}

/// (title, section, extra words, settings card)
pub const SETTINGS: &[(&str, &str, &str, usize)] = &[
    ("Theme", "Appearance", "light dark system colour color mode night", 0),
    ("Language", "Appearance", "translation english slovak czech german locale", 0),
    ("Gateway name", "General", "title hostname label", 1),
    ("Live refresh", "General", "pause resume realtime update", 1),
    ("Show sample data", "General", "demo made-up example offline", 1),
    ("Router address", "OpenWrt router", "url host ip ubus connect", 2),
    ("Router user", "OpenWrt router", "login username root", 2),
    ("Router password", "OpenWrt router", "login secret", 2),
    ("WAN device", "OpenWrt router", "interface eth0 uplink port", 2),
    ("Connect to router", "OpenWrt router", "openwrt link live data", 2),
    ("Disconnect router", "OpenWrt router", "sample data offline", 2),
    ("New device joins the network", "Notifications", "alert alerts notify", 3),
    ("Internet drops or comes back", "Notifications", "alert alerts notify uplink wan reconnects", 3),
    ("Container stops unexpectedly", "Notifications", "alert alerts notify docker", 3),
    ("AI access tokens", "Access", "api key assistant mcp", 4),
    ("Create token", "Access", "api key new generate", 4),
    ("Revoke token", "Access", "api key delete remove", 4),
    ("Version", "About", "build release info", 5),
    ("Data source", "About", "sample simulated", 5),
];

/// (section of the settings, extra words). Every section is found by its name without a line
/// here; the words are what else people type for it.
const SECTION_WORDS: &[(usize, &str)] = &[
    (1, "firewall zones rules"),
    (2, "internet pppoe isp uplink"),
    (3, "addresses leases reservation static ip"),
    (4, "local names rewrites queries log upstream resolver"),
    (5, "open port nat upnp redirect"),
    (6, "upnp telegram webhook alerts"),
    (7, "wireguard remote access"),
    (8, "bufferbloat qos limit speed cake"),
    (9, "cron schedule jobs"),
    (10, "assistant mcp"),
    (11, "packages update services logs restart backup"),
    (crate::pages::settings_net::ADBLOCK, "adblock ads advert tracker block dns statistics per device reklama reklamy reklam werbung statistika štatistika"),
    (13, "wizard router access point bridge wifi ssid dhcp sprievodca bod assistent einrichtung"),
];

impl Item {
    /// Title and second text as shown. Names of devices and containers are never translated.
    fn shown(&self) -> (String, String) {
        if matches!(self.group, "Devices" | "Containers") {
            return (self.title.clone(), self.sub.clone());
        }
        (crate::i18n::tr(&self.title), crate::i18n::tr(&self.sub))
    }
}

/// Everything that can be opened or done right now.
pub fn items(sim: &Sim, st: &State) -> Vec<Item> {
    let mut v = Vec::new();
    for m in Module::ALL.into_iter().filter(|m| crate::pages::router::available(sim, st, *m)) {
        let tabs = crate::pages::router::tabs(st, m);
        v.push(Item { group: "Pages", title: m.name().into(), sub: String::new(), keys: String::new(), icon: m.icon(), action: Action::Page(m, 0) });
        if tabs.len() > 1 {
            for (i, t) in tabs.iter().enumerate() {
                if *t == m.name() { continue; }
                v.push(Item { group: "Pages", title: (*t).into(), sub: m.name().into(), keys: String::new(), icon: m.icon(), action: Action::Page(m, i) });
            }
        }
    }
    // the access tokens are only made-up ones
    // in a browser there is no router to connect and no sample home
    let there = |s: &&(&str, &str, &str, usize)| (st.sample || s.3 != 4) && !(st.web && (s.3 == 2 || s.0 == "Show sample data" || s.0 == "Data source"));
    for (t, sec, keys, card) in SETTINGS.iter().filter(there) {
        v.push(Item { group: "Settings", title: (*t).into(), sub: (*sec).into(), keys: (*keys).into(), icon: Icon::Gear, action: Action::Setting(*card) });
    }
    for (tab, name) in crate::pages::settings_net::SECTIONS {
        // the general one is found by its single settings
        if tab != 0 {
            let keys = SECTION_WORDS.iter().find(|w| w.0 == tab).map_or("", |w| w.1);
            v.push(Item { group: "Settings", title: name.into(), sub: "Gateway settings".into(), keys: keys.into(), icon: Icon::Gear, action: Action::Page(Module::Settings, tab) });
        }
    }
    v.push(Item { group: "Actions", title: "Switch light / dark theme".into(), sub: String::new(), keys: "toggle appearance".into(), icon: Icon::Theme, action: Action::ToggleTheme });
    v.push(Item { group: "Actions", title: "Pause / resume live refresh".into(), sub: String::new(), keys: "realtime".into(), icon: Icon::Pause, action: Action::ToggleLive });
    for i in crate::pages::console::offered(sim, st) {
        let (n, d, icon, _) = crate::pages::console::ACTIONS[i];
        v.push(Item { group: "Actions", title: n.into(), sub: d.into(), keys: String::new(), icon, action: Action::Console(i) });
    }
    if !st.sample {
        real_items(sim, st, &mut v);
        return v;
    }
    for (i, d) in sim.devices.iter().enumerate() {
        v.push(Item { group: "Devices", title: d.name.into(), sub: format!("{}  {}", d.ip, d.mac), keys: d.model.into(), icon: Icon::Laptop, action: Action::Client(i) });
    }
    for (i, c) in sim.containers.iter().enumerate() {
        v.push(Item { group: "Containers", title: c.name.into(), sub: c.image.into(), keys: "docker".into(), icon: Icon::Box, action: Action::Container(i) });
    }
    v
}

/// What the connected router reported.
fn real_items(sim: &Sim, st: &State, v: &mut Vec<Item>) {
    let Some((kind, live)) = &st.rt else { return };
    for c in live.status.iter().flat_map(|s| s.clients.iter().flatten()) {
        let Some(title) = [&c.name, &c.ip, &c.mac].into_iter().find(|t| !t.is_empty()) else { continue };
        // an address without a name can be the start of another one, its MAC cannot
        let filter = if c.name.is_empty() && !c.mac.is_empty() { &c.mac } else { title };
        v.push(Item { group: "Devices", title: title.clone(), sub: format!("{}  {}", c.ip, c.mac), keys: c.link.clone(), icon: Icon::Laptop, action: Action::Find(Module::Clients, filter.clone()) });
    }
    if kind.is_none() {
        for c in sim.real.iter().flat_map(|r| r.snap.containers.iter().flatten()) {
            v.push(Item { group: "Containers", title: c.name.clone(), sub: c.image.clone(), keys: "docker".into(), icon: Icon::Box, action: Action::Find(Module::Docker, c.name.clone()) });
        }
    }
}

/// Score of an item for a query: 0 means no match. Every word must appear somewhere.
pub fn score(item: &Item, query: &str) -> u32 {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return 1;
    }
    let (title, sub) = item.shown();
    let title = title.to_lowercase();
    let title_en = item.title.to_lowercase();
    let hay = format!("{} {} {} {} {}", title, title_en, sub.to_lowercase(), item.sub.to_lowercase(), item.keys.to_lowercase());
    let mut s = 0;
    for w in q.split_whitespace() {
        if !hay.contains(w) {
            return 0;
        }
        s += if title.starts_with(w) || title_en.starts_with(w) { 30 } else if title.contains(w) || title_en.contains(w) { 20 } else { 8 };
    }
    s
}

pub fn results(sim: &Sim, st: &State, query: &str) -> Vec<Item> {
    let q = query.trim();
    let mut all: Vec<(u32, usize, Item)> = items(sim, st).into_iter().enumerate().filter_map(|(i, it)| {
        // with nothing typed, only show pages, settings and actions
        if q.is_empty() && matches!(it.group, "Devices" | "Containers") {
            return None;
        }
        let s = score(&it, q);
        if s == 0 { None } else { Some((s, i, it)) }
    }).collect();
    const ORDER: [&str; 5] = ["Pages", "Settings", "Actions", "Devices", "Containers"];
    all.sort_by(|a, b| {
        let ga = ORDER.iter().position(|g| *g == a.2.group).unwrap_or(9);
        let gb = ORDER.iter().position(|g| *g == b.2.group).unwrap_or(9);
        // when searching, a much better match may jump ahead of its group
        let (ka, kb) = if q.is_empty() { (0, 0) } else { (a.0 / 20, b.0 / 20) };
        gb.cmp(&ga).reverse().then(kb.cmp(&ka)).then(a.1.cmp(&b.1))
    });
    if !q.is_empty() {
        let mut count = std::collections::HashMap::new();
        all.retain(|(_, _, it)| { let c = count.entry(it.group).or_insert(0); *c += 1; *c <= 8 });
    }
    all.into_iter().map(|(_, _, it)| it).collect()
}

/// `os` is the one the user sits at, which in a browser is not the one we were built for.
pub fn shortcut_label(os: egui::os::OperatingSystem) -> &'static str {
    if os.is_mac() { "Cmd+K" } else { "Ctrl+K" }
}

/// Handles the open shortcut. Call once per frame before drawing.
pub fn handle_shortcut(ctx: &egui::Context, st: &mut State) {
    // a question on screen comes first
    if st.confirm.is_some() {
        return;
    }
    let pressed = ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::K))
        || (!st.search_open && !ctx.egui_wants_keyboard_input() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Slash)));
    if pressed {
        st.search_open = !st.search_open;
        st.search.clear();
        st.search_sel = 0;
    }
}

fn run(action: Action, sim: &mut Sim, st: &mut State, ctx: &egui::Context) {
    let now = ctx.input(|i| i.time);
    match action {
        Action::Page(m, t) => st.go(m, t),
        Action::Setting(card) => {
            st.go(Module::Settings, 0);
            st.settings_focus = Some(card);
            if card == 2 {
                st.rt_kind = 1; // these entries are the OpenWrt fields
            }
        }
        Action::Client(i) => {
            st.cl_sel = Some(i);
            st.go(Module::Clients, 0);
        }
        Action::Container(i) => {
            if let Some(c) = sim.containers.get(i) {
                st.docker.open(c.name);
            }
            st.docker_filter.clear();
            st.go(Module::Docker, 0);
        }
        Action::Find(m, name) => {
            if m == Module::Docker { st.docker_filter = name; } else { (st.cl_query, st.cl_filter) = (name, 0); }
            st.go(m, 0);
        }
        Action::Console(i) => crate::pages::console::start(sim, st, i, now),
        Action::ToggleTheme => {
            st.dark = !st.dark;
            st.theme_pref = if st.dark { 2 } else { 1 };
            theme::apply(ctx, st.dark);
        }
        Action::ToggleLive => st.live = !st.live,
    }
}

pub fn show(ctx: &egui::Context, sim: &mut Sim, st: &mut State) {
    if !st.search_open {
        return;
    }
    let dark = ctx.global_style().visuals.dark_mode;
    let p = theme::pal_for(dark);
    let screen = ctx.content_rect();
    let list = results(sim, st, &st.search);
    if st.search_sel >= list.len() {
        st.search_sel = list.len().saturating_sub(1);
    }
    // keyboard: consumed before the text box sees them
    let (down, up, enter, esc) = ctx.input_mut(|i| (
        i.consume_key(Modifiers::NONE, Key::ArrowDown),
        i.consume_key(Modifiers::NONE, Key::ArrowUp),
        i.consume_key(Modifiers::NONE, Key::Enter),
        i.consume_key(Modifiers::NONE, Key::Escape),
    ));
    let mut moved = false;
    if down && !list.is_empty() { st.search_sel = (st.search_sel + 1) % list.len(); moved = true; }
    if up && !list.is_empty() { st.search_sel = (st.search_sel + list.len() - 1) % list.len(); moved = true; }
    let mut close = esc;
    let mut chosen: Option<Action> = if enter { list.get(st.search_sel).map(|i| i.action.clone()) } else { None };

    // dimmed backdrop; a click outside closes
    egui::Area::new(egui::Id::unique("search_backdrop")).order(Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
        let r = ui.allocate_rect(screen, Sense::click());
        ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(if dark { 150 } else { 80 }));
        if r.clicked() { close = true; }
    });

    let before = st.search.clone();
    egui::Area::new(egui::Id::unique("search_panel")).order(Order::Tooltip).anchor(Align2::CENTER_TOP, vec2(0.0, (screen.height() * 0.12).max(40.0))).show(ctx, |ui| {
        egui::Frame::new()
            .fill(p.surface)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(CornerRadius::same(18))
            .shadow(egui::Shadow { offset: [0, 18], blur: 48, spread: 0, color: Color32::from_black_alpha(if dark { 160 } else { 56 }) })
            .inner_margin(Margin::ZERO)
            .show(ui, |ui| {
                let w = (screen.width() - 48.0).clamp(320.0, 680.0);
                ui.set_width(w);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                // input row
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    let (r, _) = ui.allocate_exact_size(vec2(20.0, 56.0), Sense::hover());
                    icons::draw(ui.painter(), Icon::Search, Rect::from_center_size(r.center(), vec2(18.0, 18.0)), p.ink3);
                    ui.add_space(10.0);
                    let hint = crate::i18n::tr("Search pages, settings, devices, actions…");
                    let te = egui::TextEdit::singleline(&mut st.search).frame(egui::Frame::NONE).hint_text(rt(hint, 17.0, p.ink3)).font(FontId::proportional(17.0)).desired_width(w - 120.0).margin(Margin::symmetric(0, 16));
                    let r = ui.add(te);
                    r.request_focus();
                    ui.add_space(6.0);
                    let (chip, _) = ui.allocate_exact_size(vec2(40.0, 56.0), Sense::hover());
                    let c = Rect::from_center_size(chip.center(), vec2(36.0, 22.0));
                    ui.painter().rect_filled(c, 6.0, p.subtle);
                    ui.painter().text(c.center(), Align2::CENTER_CENTER, "esc", FontId::proportional(11.5), p.ink3);
                });
                let (line, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
                ui.painter().rect_filled(line, 0.0, p.hairline);
                // results
                if list.is_empty() {
                    ui.add_space(26.0);
                    ui.vertical_centered(|ui| { ui.label(rt(crate::i18n::tr("No matches"), 14.0, p.ink3)); });
                    ui.add_space(26.0);
                } else {
                    egui::ScrollArea::vertical().max_height(((screen.height() * 0.62) - 120.0).clamp(160.0, 430.0)).auto_shrink([false, true]).show(ui, |ui| {
                        ui.set_width(w);
                        let mut last = "";
                        for (i, it) in list.iter().enumerate() {
                            if it.group != last {
                                last = it.group;
                                ui.add_space(8.0);
                                let (r, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
                                ui.painter().text(pos2(r.left() + 20.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::tr(it.group).to_uppercase(), FontId::proportional(11.0), p.ink3);
                            }
                            let (r, resp) = ui.allocate_exact_size(vec2(w, 44.0), Sense::click());
                            let row = r.shrink2(vec2(8.0, 1.0));
                            let sel = st.search_sel == i;
                            if resp.hovered() && ctx.input(|x| x.pointer.delta() != egui::Vec2::ZERO) { st.search_sel = i; }
                            if sel { ui.painter().rect_filled(row, 10.0, p.selected); } else if resp.hovered() { ui.painter().rect_filled(row, 10.0, p.hover); }
                            let tile = Rect::from_center_size(pos2(row.left() + 26.0, row.center().y), vec2(28.0, 28.0));
                            ui.painter().rect_filled(tile, 8.0, if sel { p.surface } else { p.subtle });
                            icons::draw(ui.painter(), it.icon, tile.shrink(6.0), if sel { p.blue } else { p.ink2 });
                            let (title, sub) = it.shown();
                            let title = crate::widgets::fit(ui, &title, 14.0, row.width() - 70.0);
                            let galley = ui.painter().layout_no_wrap(title, FontId::proportional(14.0), if sel { p.blue } else { p.ink });
                            let tw = galley.size().x;
                            ui.painter().galley(pos2(row.left() + 50.0, row.center().y - galley.size().y / 2.0), galley, p.ink);
                            if !sub.is_empty() {
                                let max = (row.width() - 50.0 - tw - 30.0).max(0.0);
                                if max > 60.0 {
                                    let mut s = sub.clone();
                                    while ui.painter().layout_no_wrap(s.clone(), FontId::proportional(12.5), p.ink3).size().x > max && s.chars().count() > 4 { s.pop(); }
                                    if s != sub { s.push('…'); }
                                    ui.painter().text(pos2(row.right() - 12.0, row.center().y), Align2::RIGHT_CENTER, s, FontId::proportional(12.5), p.ink3);
                                }
                            }
                            if sel && moved { resp.scroll_to_me(None); }
                            if resp.clicked() { chosen = Some(it.action.clone()); }
                        }
                        ui.add_space(8.0);
                    });
                }
                // footer hints
                let (line, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
                ui.painter().rect_filled(line, 0.0, p.hairline);
                let (f, _) = ui.allocate_exact_size(vec2(w, 36.0), Sense::hover());
                let mut x = f.left() + 18.0;
                for (k, label) in [("Up/Down", "navigate"), ("Enter", "open"), ("Esc", "close")] {
                    let kw = ui.painter().layout_no_wrap(k.to_string(), FontId::proportional(11.5), p.ink2).size().x + 12.0;
                    let chip = Rect::from_min_size(pos2(x, f.center().y - 10.0), vec2(kw, 20.0));
                    ui.painter().rect_filled(chip, 5.0, p.subtle);
                    ui.painter().text(chip.center(), Align2::CENTER_CENTER, k, FontId::proportional(11.5), p.ink2);
                    let t = ui.painter().text(pos2(chip.right() + 6.0, f.center().y), Align2::LEFT_CENTER, crate::i18n::tr(label), FontId::proportional(12.0), p.ink3);
                    x = t.right() + 16.0;
                }
            });
    });
    if st.search != before {
        st.search_sel = 0;
    }
    if let Some(a) = chosen {
        run(a, sim, st, ctx);
        close = true;
    }
    if close {
        st.search_open = false;
        st.search.clear();
        st.search_sel = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> State {
        State { sample: true, ..State::default() }
    }

    fn titles(q: &str) -> Vec<String> {
        results(&Sim::new(), &sample(), q).into_iter().map(|i| i.title).collect()
    }

    #[test]
    fn finds_settings_by_name_and_by_related_words() {
        assert!(titles("password").contains(&"Router password".to_string()));
        assert!(titles("dark").contains(&"Theme".to_string()));
        assert!(titles("eth0").contains(&"WAN device".to_string()));
        assert!(titles("notify docker").contains(&"Container stops unexpectedly".to_string()));
    }

    #[test]
    fn every_section_of_the_settings_is_found() {
        for (tab, name) in crate::pages::settings_net::SECTIONS.into_iter().filter(|s| s.0 != 0) {
            let found = results(&Sim::new(), &sample(), name);
            assert!(found.iter().any(|i| i.action == Action::Page(Module::Settings, tab)), "{name}");
        }
        for typed in ["adblock", "ads", "reklamy"] {
            assert!(titles(typed).contains(&"Ad blocker".to_string()), "{typed}");
        }
    }

    #[test]
    fn finds_pages_devices_containers_and_actions() {
        assert!(titles("topology").iter().any(|t| t.starts_with("Topology")));
        assert!(titles("playstation").contains(&"PlayStation 5".to_string()));
        assert!(titles("jellyfin").contains(&"jellyfin".to_string()));
        assert!(titles("restart").contains(&"Restart gateway".to_string()));
    }

    #[test]
    fn empty_query_lists_pages_settings_and_actions_only() {
        let r = results(&Sim::new(), &sample(), "");
        assert!(r.iter().any(|i| i.group == "Settings"));
        assert!(r.iter().all(|i| i.group != "Devices" && i.group != "Containers"));
        assert!(titles("zzzz-nothing").is_empty());
    }

    #[test]
    fn every_setting_points_at_an_existing_card() {
        assert!(SETTINGS.iter().all(|s| s.3 <= 5));
    }
}
