use super::*;
use crate::theme;
use egui::{pos2, vec2, Rect, Shape};

/// The texts on a tab drawn without a window.
fn drawn(st: &mut State, tab: usize, data: Option<Data>, width: f32) -> String {
    let ctx = egui::Context::default();
    theme::apply(&ctx, false);
    let sim = Sim::new();
    let data = data.unwrap_or_else(|| read(&sim, st, tab));
    let mut shapes = Vec::new();
    for _ in 0..3 {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 2400.0))), ..Default::default() };
        shapes = crate::draw_frame(&ctx, input, |ui| page(ui, &sim, st, tab, &data, &mut None)).shapes;
    }
    fn walk(shape: &Shape, out: &mut String) {
        match shape {
            Shape::Text(t) => {
                out.push_str(t.galley.text());
                out.push('\n');
            }
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = String::new();
    shapes.iter().for_each(|c| walk(&c.shape, &mut out));
    out
}

#[test]
fn the_sample_home_fills_all_tabs() {
    for width in [1400.0, 780.0] {
        let mut st = State { sample: true, ..State::default() };
        for (tab, wanted) in [["Proxy throughput", "Node latency", "cdn.example-video.net"], ["Test all", "Current path:", "Traffic of this group"], ["Destination", "Disconnect", "Close all"]].into_iter().enumerate() {
            let text = drawn(&mut st, tab, None, width);
            // in a narrow window the last column is reached by scrolling sideways
            for w in wanted.iter().filter(|w| width > 1000.0 || **w != "Disconnect") {
                assert!(text.contains(w), "tab {tab} at {width}: {w}\n{text}");
            }
        }
    }
}

#[test]
fn without_a_core_the_tabs_say_what_is_missing() {
    let data = |version: Value| Data {
        no_core: true,
        nikki: Some(json!({"version": version, "rules": null, "names": [], "synced": null})),
        traffic: Some(json!({"window": "24h", "since_s": 3600, "past": {"up": 1000, "down": 2_000_000_000u64},
            "clients": [{"key": "192.0.2.7", "name": "tablet", "up": 1000, "down": 2_000_000_000u64, "conns": 3}]})),
        ..Data::default()
    };
    let mut st = State::default();
    let text = drawn(&mut st, 0, Some(data(Value::Null)), 1400.0);
    assert!(text.contains("No proxy core on this router") && text.contains("tablet") && !text.contains("Start Nikki"), "{text}");
    let text = drawn(&mut st, 1, Some(data(Value::Null)), 1400.0);
    assert!(text.contains("Local DNS names") && !text.contains("Own rules"), "{text}");
    let text = drawn(&mut st, 2, Some(data(json!("abc"))), 1400.0);
    assert!(text.contains("The proxy core does not answer") && text.contains("Start Nikki") && text.contains("Open the traffic inspector"), "{text}");
    // trouble with the agent says nothing about the core
    let failed = Data { problem: Some("the agent refused the password".into()), ..Data::default() };
    let text = drawn(&mut st, 0, Some(failed), 1400.0);
    assert!(!text.contains("No proxy core") && text.contains("not being reported"), "{text}");
}
