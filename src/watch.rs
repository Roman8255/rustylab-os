//! Compares the readings of the connected router and tells what happened in between.
use crate::clock::Instant;
use crate::connect::Client;
use crate::i18n::trf;
use crate::openwrt::ContainerInfo;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// Places in `State::notify`.
pub const DEVICE: usize = 0;
pub const WAN: usize = 1;
pub const CONTAINER: usize = 2;

/// More new devices than this at once are only counted.
const NAMED: usize = 3;
/// How long a stop the user asked for may take to show.
const ASKED: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq)]
pub enum News {
    Device(String),
    WanLost,
    WanBack,
    Stopped(String),
}

/// What earlier readings of one router said. The first reading only fills it.
#[derive(Default)]
pub struct Watch {
    /// Every device seen since the connection. An empty list may be a failed read, and a phone
    /// that comes home again is not new.
    seen: HashSet<String>,
    wan: Option<bool>,
    running: HashMap<String, bool>,
    asked: HashMap<String, Instant>,
}

impl Watch {
    /// The user stops or restarts this container from the app, so that is no surprise.
    pub fn asked(&mut self, container: &str, at: Instant) {
        self.asked.insert(container.into(), at);
    }

    /// `None` means that the router did not say this time.
    pub fn compare(&mut self, clients: Option<&[Client]>, wan_ip: Option<&str>, containers: Option<&[ContainerInfo]>, at: Instant) -> Vec<News> {
        let mut news = Vec::new();
        let first = self.seen.is_empty();
        for c in clients.unwrap_or_default() {
            let id = if c.mac.is_empty() { c.ip.clone() } else { c.mac.to_uppercase() };
            if self.seen.insert(id) && !first {
                let name = [&c.name, &c.ip, &c.mac].into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_default();
                news.push(News::Device(name));
            }
        }
        let up = wan_ip.is_some_and(|ip| !ip.is_empty() && ip != "0.0.0.0");
        match self.wan.replace(up) {
            Some(true) if !up => news.push(News::WanLost),
            Some(false) if up => news.push(News::WanBack),
            _ => {}
        }
        for c in containers.unwrap_or_default() {
            let was = self.running.insert(c.name.clone(), c.running);
            if was == Some(true) && !c.running && self.asked.remove(&c.name).is_none_or(|t| at.saturating_duration_since(t) > ASKED) {
                news.push(News::Stopped(c.name.clone()));
            }
        }
        news
    }
}

/// One line for everything the user wants to hear about; there is room for one message only.
pub fn message(news: &[News], on: &[bool; 3]) -> Option<String> {
    let mut parts = Vec::new();
    let new: Vec<&str> = news.iter().filter_map(|n| match n { News::Device(name) if on[DEVICE] => Some(name.as_str()), _ => None }).collect();
    if new.len() > NAMED {
        parts.push(trf("{} new devices", &[&new.len().to_string()]));
    } else {
        parts.extend(new.iter().map(|name| trf("New device: {}", &[name])));
    }
    for n in news {
        match n {
            News::WanLost if on[WAN] => parts.push(trf("Internet connection lost", &[])),
            News::WanBack if on[WAN] => parts.push(trf("Internet connection is back", &[])),
            News::Stopped(name) if on[CONTAINER] => parts.push(trf("Container {} stopped", &[name])),
            _ => {}
        }
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(n: u8) -> Client {
        Client { name: format!("device-{n}"), mac: format!("02:00:00:00:00:{n:02x}"), ..Default::default() }
    }

    fn container(running: bool) -> [ContainerInfo; 1] {
        [ContainerInfo { name: "web".into(), image: String::new(), running, port: String::new(), status: String::new() }]
    }

    #[test]
    fn only_devices_never_seen_before_are_new() {
        let (mut w, t) = (Watch::default(), Instant::now());
        let mut read = |list: Option<&[Client]>| w.compare(list, None, None, t);
        assert_eq!(read(Some(&[client(1), client(2)])), [], "the first list is the start");
        assert_eq!(read(Some(&[])), []);
        assert_eq!(read(None), []);
        assert_eq!(read(Some(&[client(1), client(2), client(3)])), [News::Device("device-3".into())]);
        assert_eq!(read(Some(&[client(3)])), []);
    }

    #[test]
    fn the_internet_going_and_coming_back_is_noticed() {
        let (mut w, t) = (Watch::default(), Instant::now());
        let mut read = |ip| w.compare(None, ip, None, t);
        assert_eq!(read(None), []);
        assert_eq!(read(Some("192.0.2.1")), [News::WanBack]);
        assert_eq!(read(Some("192.0.2.2")), []);
        assert_eq!(read(Some("0.0.0.0")), [News::WanLost]);
        assert_eq!(read(None), []);
    }

    #[test]
    fn a_container_the_user_stopped_is_no_surprise() {
        let (mut w, t) = (Watch::default(), Instant::now());
        assert_eq!(w.compare(None, None, Some(&container(true)), t), []);
        assert_eq!(w.compare(None, None, None, t), []);
        assert_eq!(w.compare(None, None, Some(&container(false)), t), [News::Stopped("web".into())]);
        assert_eq!(w.compare(None, None, Some(&container(true)), t), []);
        w.asked("web", t);
        assert_eq!(w.compare(None, None, Some(&container(false)), t), []);
        w.compare(None, None, Some(&container(true)), t);
        w.asked("web", t);
        assert_eq!(w.compare(None, None, Some(&container(false)), t + ASKED * 2), [News::Stopped("web".into())]);
    }

    #[test]
    fn the_checkboxes_choose_what_is_told() {
        let news = [News::Device("a".into()), News::WanLost, News::Stopped("web".into())];
        assert_eq!(message(&news, &[false; 3]), None);
        assert_eq!(message(&[], &[true; 3]), None);
        for (i, want) in ["a", "Internet", "web"].iter().enumerate() {
            let mut on = [false; 3];
            on[i] = true;
            let text = message(&news, &on).unwrap();
            assert!(text.contains(want) && !text.contains('·'), "{text}");
        }
        let many: Vec<News> = (0..5).map(|i| News::Device(format!("device-{i}"))).collect();
        assert!(message(&many, &[true; 3]).unwrap().starts_with('5'));
    }
}
