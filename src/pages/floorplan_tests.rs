use super::*;
use crate::server::testkit::up;

fn draw(st: &mut State, sim: &mut Sim) -> Vec<String> {
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx, false);
    let mut texts = Vec::new();
    for _ in 0..2 {
        let size = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 2400.0));
        let out = crate::draw_frame(&ctx, egui::RawInput { screen_rect: Some(size), ..Default::default() }, |ui| {
            egui::CentralPanel::default().show(ui, |ui| show(ui, sim, st));
        });
        texts = out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some(t.galley.text().to_string()),
            _ => None,
        }).collect();
    }
    texts
}

#[test]
fn the_sample_flat_is_drawn_and_nothing_is_sent() {
    let mut sim = Sim::new();
    let mut st = State { sample: true, ..State::default() };
    let texts = draw(&mut st, &mut sim);
    assert!(texts.iter().any(|t| t == "Bathroom") && texts.iter().any(|t| t == "Room signal"));
    st.floorplan.measuring = true;
    draw(&mut st, &mut sim);
    assert!(st.floorplan.queue.is_empty() && !st.floorplan.sending);
}

#[test]
fn the_parts_of_a_file_fit_a_request_and_give_the_file_back() {
    let text = "\"é\\".repeat(5000);
    let all = parts(&text, "id");
    assert!(all.len() > 1 && all.iter().all(|p| p.to_string().len() < 8192));
    assert_eq!(all.iter().map(|p| p["text"].as_str().unwrap()).collect::<String>(), text);
}

#[test]
fn a_file_goes_to_the_agent_and_comes_back_as_the_plan() {
    let (addr, _, _) = up("floor-page", "pw");
    let mut sim = Sim::empty();
    let mut st = State::default();
    st.agent.connect(&format!("http://{addr}"), "pw");
    for _ in 0..500 {
        if draw(&mut st, &mut sim).iter().any(|t| t == "No floor plan yet") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    import(&mut st.floorplan, false, Ok(b"{}".to_vec()));
    assert!(st.floorplan.queue.is_empty() && st.floorplan.note.is_some());
    import(&mut st.floorplan, false, Ok(SAMPLE.as_bytes().to_vec()));
    for _ in 0..500 {
        if draw(&mut st, &mut sim).iter().any(|t| t == "Bathroom") {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the plan did not come back: {:?}", st.floorplan.note);
}

#[test]
fn the_access_points_follow_the_file_and_the_moves() {
    let l = parse(&serde_json::from_str(SAMPLE).unwrap()).unwrap();
    let mut pins = BTreeMap::new();
    assert_eq!(access_points(&l, &pins)[0], ("router".to_string(), (1500.0, 1200.0)));
    pins.insert("router".to_string(), (99_999.0, 100.0));
    let aps = access_points(&l, &pins);
    assert_eq!((aps.len(), aps[0].1), (2, (10_000.0, 100.0)));
}
