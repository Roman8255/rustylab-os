use crate::sim::*;
use crate::State;
use egui::Ui;

pub use super::topology_flow::real;

pub fn show(ui: &mut Ui, sim: &mut Sim, st: &mut State) {
    super::topology_flow::show_sample(ui, sim, st)
}
