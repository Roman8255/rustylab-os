pub mod clients;
pub mod console;
pub mod control;
mod control_sample;
pub mod docker;
pub mod drive;
mod drive_sample;
mod drive_transfer;
pub mod events;
pub mod floorplan;
pub mod hardware;
pub mod kit;
pub mod messages;
pub mod ops;
pub mod overview;
mod overview_cards;
mod overview_view;
pub mod policy;
pub mod proxy;
pub mod router;
pub mod safety;
mod router_chart;
mod router_devices;
mod router_stats;
pub mod router_hw;
pub mod settings;
pub mod settings_net;
pub mod speed;
pub mod timeline;
pub mod topology;
pub mod topology_flow;
mod topology_tube;
pub mod traffic;

#[cfg(test)]
mod real_tests;

use crate::sim::Sim;
use crate::{Module, State};

pub fn show(ui: &mut egui::Ui, sim: &mut Sim, st: &mut State) {
    let tab = st.tab[st.module.idx()];
    if st.module == Module::Settings {
        return settings::show(ui, sim, st);
    }
    // the floor plan is the same page for the sample home and for a router with the agent
    if st.module == Module::Topology && tab == 1 {
        return floorplan::show(ui, sim, st);
    }
    // real data only, unless the sample home was asked for
    if !st.sample {
        // the agent tells more about containers than the router's own list
        if st.module == Module::Docker && st.agent.is_on() {
            return docker::show(ui, sim, st);
        }
        // the proxy core is only reachable through the agent
        if st.module == Module::Proxy && st.agent.is_on() {
            return proxy::show(ui, sim, st, tab);
        }
        // an agent that does not answer must not hide the router's own list
        let agent_failed = st.rt.is_some() && st.agent.is_on() && st.module == Module::Clients && matches!(st.agent.get("/api/clients", std::time::Duration::from_secs(5)), crate::agent::Reply::Failed(_));
        if st.agent.is_on() && st.module == Module::Clients && !agent_failed {
            return clients::show(ui, sim, st, 0);
        }
        if st.agent.is_on() && st.module == Module::Policy {
            return policy::show(ui, sim, st, tab);
        }
        if st.module == Module::Drive && st.agent.is_on() {
            return drive::show(ui, st);
        }
        // history, sensors, scan and services come from the agent
        if st.module == Module::Hardware && st.agent.is_on() {
            return hardware::show(ui, sim, st, tab);
        }
        return router::real(ui, sim, st);
    }
    match st.module {
        Module::Overview => overview::show(ui, sim, st),
        Module::Topology => topology::show(ui, sim, st),
        Module::Clients => clients::show(ui, sim, st, tab),
        Module::Traffic => traffic::show(ui, sim, st, tab),
        Module::Hardware => hardware::show(ui, sim, st, tab),
        Module::Timeline => timeline::show(ui, sim, st),
        Module::Proxy => proxy::show(ui, sim, st, tab),
        Module::Policy => policy::show(ui, sim, st, tab),
        Module::Speed => speed::show(ui, sim, st, tab),
        Module::Docker => docker::show(ui, sim, st),
        Module::Drive => drive::show(ui, st),
        Module::Console => console::show(ui, sim, st),
        Module::Settings => settings::show(ui, sim, st),
    }
}

/// Scrolling page body with the standard gutter.
pub fn body(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: 32, right: 32, top: 24, bottom: 24 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    });
}
