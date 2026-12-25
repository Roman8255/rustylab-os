pub mod clients;
pub mod console;
pub mod docker;
pub mod drive;
pub mod hardware;
pub mod overview;
pub mod policy;
pub mod proxy;
pub mod router;
pub mod settings;
pub mod speed;
pub mod timeline;
pub mod topology;

use crate::sim::Sim;
use crate::{Module, State};

pub fn show(ui: &mut egui::Ui, sim: &mut Sim, st: &mut State) {
    let tab = st.tab[st.module.idx()];
    if st.module == Module::Settings {
        return settings::show(ui, sim, st);
    }
    // real data only, unless the sample home was asked for
    if !st.sample {
        return router::real(ui, sim, st);
    }
    let other = matches!(st.rt, Some((Some(_), _)));
    if other && st.module != Module::Overview {
        ui.label(crate::widgets::rt("Sample data, not from your router", 12.5, crate::theme::pal(ui).warn));
    }
    match st.module {
        Module::Overview if other => router::show(ui, sim, st),
        Module::Overview => overview::show(ui, sim, st),
        Module::Topology => topology::show(ui, sim, st, tab),
        Module::Clients => clients::show(ui, sim, st, tab),
        Module::Hardware => hardware::show(ui, sim, st, tab),
        Module::Timeline => timeline::show(ui, sim, st),
        Module::Proxy => proxy::show(ui, sim, st, tab),
        Module::Policy => policy::show(ui, sim, st, tab),
        Module::Speed => speed::show(ui, sim, st),
        Module::Docker => docker::show(ui, sim, st),
        Module::Drive => drive::show(ui, sim, st),
        Module::Console => console::show(ui, sim, st),
        Module::Settings => settings::show(ui, sim, st),
    }
}

/// Scrolling page body with the standard gutter.
pub fn body(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: 28, right: 34, top: 22, bottom: 22 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    });
}
