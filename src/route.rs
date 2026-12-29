//! `/speed?mode=lan`, `/clients?client=02:00:00:00:00:01`. The first tab of a page is not written,
//! the first page is `/`. Used by the browser console and, to hand out the page, by the agent.
//! No window code.

/// (address, tabs) of every page, in the order of the window app's `Module::ALL`. A page may
/// have fewer tabs in the window app than here; the further ones are still to be drawn.
pub const PAGES: [(&str, &[&str]); 13] = [
    ("overview", &["dashboard"]),
    ("topology", &["flow", "floorplan"]),
    ("clients", &["list", "bluetooth"]),
    ("traffic", &["packets", "connections", "statistics"]),
    ("hardware", &["ports", "radio"]),
    ("timeline", &["main"]),
    ("proxy", &["overview", "policy", "flows"]),
    ("policy", &["zones", "unified", "device"]),
    ("speed", &["wan", "lan", "proxy"]),
    ("docker", &["main"]),
    ("drive", &["usage", "files", "wake", "smart", "samba"]),
    ("console", &["main"]),
    ("settings", &["main", "firewall", "wan", "lan", "dns", "portforward", "ddns", "vpn", "sqm", "crontab", "ai", "system", "adblock", "setup"]),
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Route {
    /// Place in `PAGES`.
    pub page: usize,
    /// Place in the page's tabs.
    pub tab: usize,
    /// The device whose detail is open on the clients page.
    pub client: Option<String>,
    /// The device the policy or timeline page is about.
    pub mac: Option<String>,
}

fn place(name: &str) -> Option<usize> {
    PAGES.iter().position(|(page, _)| *page == name)
}

/// Is this the address of a page? The agent hands out the console there.
pub fn is_page(path: &str) -> bool {
    path.strip_prefix('/').is_some_and(|name| name.is_empty() || place(name).is_some())
}

/// A MAC address, the only thing an address may name a device by.
fn device(text: &str) -> Option<String> {
    let text = text.replace("%3A", ":").replace("%3a", ":");
    let parts: Vec<&str> = text.split(':').collect();
    let fine = parts.len() == 6 && parts.iter().all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()));
    fine.then(|| text.to_ascii_uppercase())
}

/// `None`: the address names no page. `query` may start with `?`.
pub fn parse(path: &str, query: &str) -> Option<Route> {
    let value = |key: &str| query.trim_start_matches('?').split('&').filter_map(|pair| pair.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v);
    let name = path.trim_matches('/').split('/').next().unwrap_or("").to_ascii_lowercase();
    let client = value("client").and_then(device);
    if client.is_some() {
        return Some(Route { page: place("clients")?, client, ..Route::default() });
    }
    let page = if name.is_empty() { 0 } else { place(&name)? };
    let wanted = value("tab").or_else(|| value("mode"));
    let tab = wanted.and_then(|w| PAGES[page].1.iter().position(|t| *t == w)).unwrap_or(0);
    let mac = matches!(PAGES[page].0, "policy" | "timeline").then(|| value("mac").and_then(device)).flatten();
    Some(Route { page, tab, client: None, mac })
}

/// The address of a page.
pub fn build(route: &Route) -> String {
    let (name, tabs) = PAGES[route.page.min(PAGES.len() - 1)];
    let mut query = Vec::new();
    if let Some(tab) = tabs.get(route.tab).filter(|_| route.tab > 0) {
        query.push(format!("{}={tab}", if name == "speed" { "mode" } else { "tab" }));
    }
    if let (Some(client), "clients") = (&route.client, name) {
        query.push(format!("client={client}"));
    }
    if let (Some(mac), "policy" | "timeline") = (&route.mac, name) {
        query.push(format!("mac={mac}"));
    }
    match (route.page == 0 && query.is_empty(), query.is_empty()) {
        (true, _) => "/".into(),
        (_, true) => format!("/{name}"),
        _ => format!("/{name}?{}", query.join("&")),
    }
}

/// What the confirmation of a `drive-delete` is about: the folder and exactly these names,
/// short enough for a token. The page and the agent both make it from their request.
pub fn delete_target(root: &str, dir: &str, names: &[&str]) -> String {
    let mut sorted = names.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    // FNV-1a over everything, with zero bytes (no name has one) between
    let mut hash = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128;
    for b in [root, dir].iter().chain(&sorted).flat_map(|s| s.bytes().chain([0])) {
        hash = (hash ^ u128::from(b)).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b);
    }
    format!("{} items {hash:032x}", sorted.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(url: &str) -> Option<Route> {
        let (path, query) = url.split_once('?').unwrap_or((url, ""));
        parse(path, query)
    }

    #[test]
    fn every_tab_of_every_page_comes_back_from_its_address() {
        for (page, (name, tabs)) in PAGES.iter().enumerate() {
            for tab in 0..tabs.len() {
                let route = Route { page, tab, ..Route::default() };
                let url = build(&route);
                assert_eq!(at(&url), Some(route), "{url}");
                assert!(url == "/" || url.starts_with(&format!("/{name}")));
            }
        }
    }

    #[test]
    fn the_addresses_match_expected_routes() {
        let of = |url: &str| build(&at(url).unwrap());
        assert_eq!(of("/"), "/");
        assert_eq!(of("/overview"), "/");
        assert_eq!(of("/drive?tab=files"), "/drive?tab=files");
        assert_eq!(of("/speed?mode=proxy"), "/speed?mode=proxy");
        assert_eq!(of("/settings?tab=portforward"), "/settings?tab=portforward");
        assert_eq!(of("/clients/"), "/clients");
        assert_eq!(of("/?client=02:aa:bb:cc:dd:ee"), "/clients?client=02:AA:BB:CC:DD:EE");
        assert_eq!(of("/policy?tab=device&mac=02%3Aaa%3Abb%3Acc%3Add%3Aee"), "/policy?tab=device&mac=02:AA:BB:CC:DD:EE");
        // what is not known falls back to the first tab, a device that is no MAC is dropped
        assert_eq!(of("/proxy?tab=nothing"), "/proxy");
        assert_eq!(of("/clients?client=<script>"), "/clients");
        assert_eq!(of("/hardware?mac=02:00:00:00:00:01"), "/hardware");
        for url in ["/light", "/api/status", "/core.js", "/nothing"] {
            assert_eq!(at(url), None, "{url}");
        }
    }

    #[test]
    fn only_pages_are_pages() {
        assert!(is_page("/") && is_page("/console") && is_page("/traffic"));
        for path in ["/console/", "/console/app.js", "/traffic.js", "//drive", "drive", "/api"] {
            assert!(!is_page(path), "{path}");
        }
    }
}
