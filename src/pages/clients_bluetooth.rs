//! about them: the page is there for the sample home only (`router::tabs`).
use super::*;

const DEVICES: [(&str, &str, i64, u8, icons::Kind); 6] = [
    ("Desk keyboard", "F4:3A:9B:00:12:01", -48, 92, icons::Kind::Laptop),
    ("Trackpad", "F4:3A:9B:00:12:02", -50, 71, icons::Kind::Tablet),
    ("Door sensor", "C8:1D:77:00:A2:10", -66, 100, icons::Kind::Appliance),
    ("Thermometer hall", "C8:1D:77:00:A2:11", -72, 88, icons::Kind::Appliance),
    ("Headphones", "A0:5C:11:00:00:7E", -58, 40, icons::Kind::Speaker),
    ("Tracker tag", "A0:5C:11:00:00:7F", -81, 63, icons::Kind::Watch),
];

/// Weaker than this is hard to hear.
const WEAK: i64 = -65;

pub(super) fn show(ui: &mut Ui) {
    let p = pal(ui);
    let id = egui::Id::unique("bluetooth_filter");
    let (mut filter, mut query) = ui.data(|d| d.get_temp::<(usize, String)>(id)).unwrap_or_default();
    body(ui, |ui| {
        ui.horizontal(|ui| {
            let labels = [format!("{} {}", tr("All"), DEVICES.len()), format!("{} {}", tr("Weak"), DEVICES.iter().filter(|d| d.2 < WEAK).count())];
            seg_raw(ui, &mut filter, &[&labels[0], &labels[1]]);
            search_field(ui, &mut query, "Search devices", 220.0);
        });
        ui.add_space(12.0);
        let q = query.trim().to_lowercase();
        let shown: Vec<_> = DEVICES.iter().filter(|d| (filter == 0 || d.2 < WEAK) && (q.is_empty() || d.0.to_lowercase().contains(&q) || d.1.to_lowercase().contains(&q))).collect();
        if shown.is_empty() {
            card(ui, |ui| { empty_state(ui, Icon::Search, "No matches", None); });
            return;
        }
        let width = ui.available_width() - 24.0;
        let heads = [("Bluetooth device", width * 0.5), ("Signal", width * 0.25), ("Battery", width * 0.25)];
        let widths = heads.map(|h| h.1);
        header(ui, &heads);
        for &&(name, mac, dbm, battery, kind) in &shown {
            row(ui, mac, &widths, Sense::hover(), |ui, i| match i {
                0 => {
                    let (r, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                    icons::device_glyph(ui.painter(), r, kind, ui.visuals().dark_mode);
                    ui.add_space(6.0);
                    lines(ui, 2, false, |ui| {
                        ui.label(rt(name, 13.0, p.ink).strong());
                        one_line(ui, mac, 11.0, p.ink3);
                    });
                }
                1 => signal(ui, dbm),
                _ => lines(ui, 2, true, |ui| {
                    ui.label(raw(format!("{battery}%"), 12.5, if battery > 50 { p.ink } else { p.warn }));
                    ui.allocate_ui(vec2(80.0, 4.0), |ui| progress(ui, f32::from(battery) / 100.0, if battery > 50 { p.ok } else { p.warn }, 4.0));
                }),
            });
        }
    });
    ui.data_mut(|d| d.insert_temp(id, (filter, query)));
}
