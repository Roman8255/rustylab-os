use super::*;
use crate::sim::Sim;
use crate::traffic::filter::Filter;
use crate::traffic::follow::tests::{Talk, PSH};
use crate::traffic::streams::tests::{client_hello, AWAY, HOME};
use crate::traffic::streams::ACK;
use crate::traffic::Proto;
use crate::Module;
use egui::{Event, Key, Modifiers, Pos2};
use std::net::IpAddr;

const SIZES: [egui::Vec2; 3] = [vec2(1280.0, 760.0), vec2(920.0, 580.0), vec2(600.0, 500.0)];

fn draw(ctx: &egui::Context, sim: &mut Sim, st: &mut State, size: egui::Vec2, time: f64, events: Vec<Event>) {
    let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), time: Some(time), events, ..Default::default() };
    let _ = crate::draw_frame(ctx, input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| crate::pages::show(ui, sim, st));
    });
}

/// The page with a stream opened from what `talk` captured.
fn opened(talk: Talk, port: u16) -> State {
    let mut st = State::default();
    st.traffic.source = super::super::Source::File;
    st.traffic.store = talk.store;
    st.go(Module::Traffic, 0);
    st.traffic.follow_stream((IpAddr::from(HOME), 51000), (IpAddr::from(AWAY), port), None, 0);
    st
}

fn shown(f: &mut Follow, hex: bool, side: usize) -> String {
    f.lay_out(Look { hex, side, columns: 80, language: 0 });
    f.text()
}

fn http() -> Talk {
    let mut t = Talk::new(80);
    t.open();
    t.send(true, PSH, b"GET /a HTTP/1.1\r\nHost: news.example.com\r\n\r\n");
    t.send(false, PSH, b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nhi\x1b[2J");
    t
}

fn tls() -> Talk {
    let mut t = Talk::new(443);
    t.open();
    t.send(true, PSH, &client_hello(Some("secret.example.net")));
    let mut hello = vec![22, 3, 3, 0, 46, 2, 0, 0, 42, 3, 3];
    hello.extend([9; 32]);
    hello.extend([0, 0x13, 1, 0, 0, 2, 0, 0]);
    t.send(false, PSH, &hello);
    t.send(false, PSH, b"\x17\x03\x03\x00\x0ctop secret!!");
    t
}

#[test]
fn text_is_escaped_and_wrapped() {
    let lines = |b: &[u8], n| text_lines(b, n);
    assert_eq!(lines(b"a\r\n\tb\x1b[1m\0\"\\'\n", 80), [(false, "a".to_string()), (false, "\\tb\\u{1b}[1m\\0\"\\'".into())]);
    assert_eq!(lines("š \u{202e}x\u{200b}".as_bytes(), 80), [(false, "š \\u{202e}x\\u{200b}".to_string())]);
    assert_eq!(lines(b"\xff\xfeok", 80), [(false, "\\xff\\xfeok".to_string())]);
    // an escape is not broken in two
    assert_eq!(lines(b"1234567\xff89", 8), [(false, "1234567".to_string()), (true, "\\xff89".into())]);
    assert!(lines(b"", 80).is_empty());
    assert_eq!(lines(b"\n\nx", 80).len(), 3);
}

#[test]
fn both_directions_and_one_are_shown_and_copied() {
    let mut st = opened(http(), 80);
    let f = st.traffic.follow.as_mut().unwrap();
    let all = shown(f, false, 0);
    assert!(all.find("GET /a HTTP/1.1\nHost: news.example.com\n").unwrap() < all.find("HTTP/1.1 200 OK\n").unwrap(), "{all}");
    assert!(all.ends_with("hi\\u{1b}[2J") && !all.contains('\x1b'));
    let (sent, received) = (shown(f, false, 1), shown(f, false, 2));
    assert!(sent.contains("GET /a") && !sent.contains("200 OK"));
    assert!(!received.contains("GET /a") && received.contains("200 OK"));
    assert!(shown(f, true, 1).contains("00000010  "));
    assert_eq!((f.http.len(), f.http[0].status), (1, Some(200)));
    // a line broken to fit the width is copied whole
    f.lay_out(Look { hex: false, side: 1, columns: 10, language: 0 });
    assert!(f.rows.iter().any(|r| r.kind == Kind::More) && f.text().contains("Host: news.example.com"));
}

#[test]
fn encrypted_bytes_are_never_offered() {
    let mut st = opened(tls(), 443);
    let f = st.traffic.follow.as_mut().unwrap();
    assert_eq!((f.tls_name.as_deref(), f.talk.tls_version.as_deref()), (Some("secret.example.net"), Some("TLS 1.2 (0x0303)")));
    for hex in [false, true] {
        let text = shown(f, hex, 0);
        assert!(text.contains("TLS Client Hello") && text.contains("TLS Application Data · 12 B"), "{text}");
        assert!(!text.contains("top secret") && !text.contains("74 6f 70") && !text.contains("secret.example"), "{text}");
    }
}

#[test]
fn gaps_and_marked_packets_are_in_their_place() {
    let mut t = http();
    let again = t.seq[0].wrapping_sub(4);
    t.raw_at(true, again, PSH, b"\r\n\r\n");
    t.seq[0] = t.seq[0].wrapping_add(10);
    t.send(true, PSH, b"after");
    t.send(false, ACK, &[]);
    let mut st = opened(t, 80);
    let f = st.traffic.follow.as_mut().unwrap();
    shown(f, false, 0);
    // by kind and not by words: another test changes the language for a moment
    let place = |what: &str, test: &dyn Fn(&Row) -> bool| f.rows.iter().position(test).unwrap_or_else(|| panic!("{what} in {:?}", f.rows));
    let answer = place("answer", &|r| r.text.contains("200 OK"));
    let again = place("retransmission", &|r| r.kind == Kind::Note && r.packet == Some(6));
    let gap = place("gap", &|r| r.kind == Kind::Note && r.packet.is_none() && r.text.contains("10"));
    let after = place("after", &|r| r.text == "after");
    assert!(answer < again && again < gap && gap < after, "{:?}", f.rows);
}

#[test]
fn it_is_put_together_again_only_for_its_own_packets() {
    let mut talk = http();
    let mut st = opened(Talk::new(1), 80);
    assert!(st.traffic.follow.is_none(), "nothing to follow");
    let (a, b) = ((IpAddr::from(HOME), 51000), (IpAddr::from(AWAY), 80));
    st.traffic.store = std::mem::take(&mut talk.store);
    st.traffic.follow_stream(a, b, None, 0);
    let mut f = st.traffic.follow.take().unwrap();
    let store = &mut st.traffic.store;
    f.update(store, 1.0);
    for raw in crate::traffic::sample::packets(1_000_000_000, 1_002_000_000) {
        store.push(raw);
    }
    f.update(store, 2.0);
    assert_eq!((f.builds, f.stale), (1, false));
    // the numbers of `talk` go on, its packets go into the store of the page
    talk.send(true, PSH, b"GET /b HTTP/1.1\r\n\r\n");
    store.push(talk.store.packets()[0].raw.clone());
    f.update(store, 3.0);
    f.update(store, 4.0);
    assert_eq!((f.builds, f.http.len()), (2, 2));
    // soon after that it waits
    talk.send(true, PSH, b"GET /c HTTP/1.1\r\n\r\n");
    store.push(talk.store.packets()[1].raw.clone());
    f.update(store, 3.1);
    assert_eq!((f.builds, f.stale), (2, true));
    f.update(store, 3.3);
    assert_eq!((f.builds, f.stale, f.http.len()), (3, false, 3));
    // the store lets go of the packets, the view does not
    store.clear();
    f.update(store, 9.0);
    assert_eq!((f.builds, f.http.len()), (3, 3));
}

#[test]
fn a_full_store_stays_quick() {
    let mut t = Talk::new(80);
    t.open();
    for _ in 0..5200 {
        t.send(false, PSH, &[b'x'; 1000]);
    }
    let mut st = opened(t, 80);
    let f = st.traffic.follow.as_mut().unwrap();
    let begun = std::time::Instant::now();
    for i in 0..1000 {
        f.update(&st.traffic.store, f64::from(i));
        f.lay_out(Look { hex: false, side: 0, columns: 80, language: 0 });
    }
    assert_eq!(f.builds, 1);
    assert!(begun.elapsed().as_secs() < 5, "{:?}", begun.elapsed());
    assert!(f.talk.start_missing && f.talk.cut);
}

#[test]
fn the_filter_leaves_only_this_connection() {
    let mut st = State::default();
    for raw in crate::traffic::sample::packets(1_000_000_000, 1_030_000_000) {
        st.traffic.push(raw);
    }
    let packet = st.traffic.store.packets().iter().find(|p| p.d.proto == Proto::Http).cloned().unwrap();
    st.traffic.selected = Some(Selected::new(&packet));
    st.traffic.follow_selected();
    let f = st.traffic.follow.take().unwrap();
    let (a, b) = f.ends;
    let filter = Filter::parse(&f.filter()).unwrap();
    for p in st.traffic.store.packets() {
        assert_eq!(filter.matches(p), is_between(p, a, b), "{p:?}");
    }
    st.traffic.show_only(&f);
    assert_eq!((st.traffic.filter_text.clone(), st.traffic.selected.as_ref().map(|s| s.packet.seq)), (f.filter(), Some(packet.seq)));
    let six = Follow { ends: (("2001:db8::1".parse().unwrap(), 5000), ("2001:db8::2".parse().unwrap(), 80)), ..f };
    assert!(Filter::parse(&six.filter()).is_ok());
}

#[test]
fn what_the_home_device_sends_is_sent_even_when_it_is_the_server() {
    let mut st = opened(http(), 80);
    let f = st.traffic.follow.as_mut().unwrap();
    assert!(f.client_is_device());
    f.device = Some(f.talk.server);
    assert!(shown(f, false, 1).contains("200 OK"));
}

#[test]
fn a_packet_the_store_dropped_can_still_be_followed() {
    let mut t = http();
    let first = t.store.packets()[3].clone();
    t.store.clear();
    let mut st = State::default();
    st.traffic.store = t.store;
    st.traffic.selected = Some(Selected::new(&first));
    st.traffic.follow_selected();
    let f = st.traffic.follow.as_ref().unwrap();
    assert_eq!((f.packets.len(), f.talk.start_missing), (1, true));
}

#[test]
fn the_view_draws_at_every_size() {
    let ctx = egui::Context::default();
    let mut sim = Sim::new();
    let mut cut = Talk::new(80);
    cut.open();
    for _ in 0..300 {
        cut.send(false, PSH, &[b'\n'; 1400]);
    }
    cut.seq[0] = cut.seq[0].wrapping_add(50);
    cut.send(true, PSH, b"late");
    let mut late = Talk::new(80);
    late.send(false, PSH, b"tail");
    let mut empty = Talk::new(80);
    empty.open();
    for (talk, port) in [(http(), 80), (tls(), 443), (cut, 80), (late, 80), (empty, 80)] {
        let mut st = opened(talk, port);
        for size in SIZES {
            for dark in [false, true] {
                crate::theme::apply(&ctx, dark);
                for (hex, side) in [(false, 0), (true, 0), (true, 1), (false, 2)] {
                    let f = st.traffic.follow.as_mut().expect("the view stays open");
                    (f.hex, f.side) = (hex, side);
                    draw(&ctx, &mut sim, &mut st, size, 1.0, Vec::new());
                }
            }
        }
    }
}

#[test]
fn going_back_keeps_the_selection_and_other_tabs_stay_reachable() {
    let ctx = egui::Context::default();
    let mut sim = Sim::new();
    let mut st = opened(http(), 80);
    let packet = st.traffic.store.packets()[4].clone();
    st.traffic.selected = Some(Selected::new(&packet));
    st.traffic.follow_selected();
    draw(&ctx, &mut sim, &mut st, SIZES[1], 1.0, Vec::new());
    // the button is the first thing in the view
    let at = Pos2::new(60.0, 40.0);
    let press = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    draw(&ctx, &mut sim, &mut st, SIZES[1], 1.1, vec![Event::PointerMoved(at)]);
    draw(&ctx, &mut sim, &mut st, SIZES[1], 1.2, vec![press(true)]);
    draw(&ctx, &mut sim, &mut st, SIZES[1], 1.3, vec![press(false)]);
    assert!(st.traffic.follow.is_none());
    assert_eq!(st.traffic.selected.as_ref().map(|s| s.packet.seq), Some(packet.seq));
    st.traffic.follow_selected();
    st.go(Module::Traffic, 2);
    draw(&ctx, &mut sim, &mut st, SIZES[1], 1.4, Vec::new());
    assert!(st.traffic.follow.is_some(), "it waits in its own tab");
    st.traffic.reset();
    assert!(st.traffic.follow.is_none());
}

#[test]
fn arrow_keys_move_the_selection() {
    let ctx = egui::Context::default();
    let mut sim = Sim::new();
    let mut st = opened(http(), 80);
    st.traffic.follow = None;
    let mut time = 1.0;
    let mut press = |st: &mut State, key| {
        time += 0.1;
        draw(&ctx, &mut sim, st, SIZES[1], time, vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        st.traffic.selected.as_ref().map(|s| s.packet.seq)
    };
    // nothing selected and the list at its end: the newest one
    st.traffic.at_end = true;
    assert_eq!(press(&mut st, Key::ArrowDown), Some(5));
    assert_eq!(press(&mut st, Key::ArrowDown), Some(5), "stops at the end");
    assert_eq!(press(&mut st, Key::ArrowUp), Some(4));
    // the selected packet is filtered out
    st.traffic.filter_text = "http".into();
    st.traffic.selected = st.traffic.packet(2).map(Selected::new);
    assert_eq!(press(&mut st, Key::ArrowDown), Some(4));
    st.traffic.selected = st.traffic.packet(2).map(Selected::new);
    assert_eq!(press(&mut st, Key::ArrowUp), Some(4), "nothing above, so the first one");
    // typing in a field does not move it
    let input = || egui::RawInput { events: vec![Event::Key { key: Key::ArrowDown, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }], ..Default::default() };
    let _ = crate::draw_frame(&ctx, input(), |ui| {
        ui.text_edit_singleline(&mut String::new()).request_focus();
        st.traffic.arrow_keys(ui);
    });
    assert_eq!(st.traffic.selected.as_ref().map(|s| s.packet.seq), Some(4));
    ctx.memory_mut(|m| m.stop_text_input());
    let _ = crate::draw_frame(&ctx, input(), |ui| st.traffic.arrow_keys(ui));
    assert_eq!(st.traffic.selected.as_ref().map(|s| s.packet.seq), Some(5));
}

#[test]
fn the_selected_row_is_scrolled_into_view() {
    let mut t = TrafficState { shown: (1..=100).collect(), ..TrafficState::default() };
    let mut packet = http().store.packets()[0].clone();
    packet.seq = 50;
    t.selected = Some(Selected::new(&packet));
    let top = 49.0 * ROW_H;
    assert_eq!(t.revealed(0.0, 220.0), Some(top + ROW_H - 220.0));
    assert_eq!(t.revealed(5000.0, 220.0), Some(top));
    assert_eq!(t.revealed(top - 30.0, 220.0), Some(top - 30.0), "already in view");
    t.shown.clear();
    assert_eq!(t.revealed(0.0, 220.0), None);
}

#[test]
fn a_dropped_file_that_cannot_be_read_says_why_and_keeps_the_packets() {
    let mut st = opened(http(), 80);
    let t = &mut st.traffic;
    t.source = super::super::Source::Sample;
    let bad = std::env::temp_dir().join(format!("rustylab-bad-{}.pcap", std::process::id()));
    std::fs::write(&bad, b"this is not a capture file at all, only text").unwrap();
    for path in [bad.clone(), std::env::temp_dir(), "/nonexistent/x.pcap".into()] {
        t.note = None;
        t.drop_file(&path);
        assert!(t.note.as_ref().is_some_and(|n| n.bad && n.text.len() > "Could not open: ".len()), "{path:?}");
        assert!(t.source == super::super::Source::Sample && t.store.packets().len() == 5 && t.follow.is_some());
    }
    std::fs::write(&bad, crate::traffic::pcap::to_bytes(http().store.packets().iter().take(2).map(|p| &p.raw))).unwrap();
    t.drop_file(&bad);
    std::fs::remove_file(&bad).unwrap();
    assert!(t.source == super::super::Source::File && t.store.packets().len() == 2 && t.follow.is_none());
    assert!(t.note.as_ref().is_some_and(|n| !n.bad));
}
