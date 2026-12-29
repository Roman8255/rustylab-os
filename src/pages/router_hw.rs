//! Ports and Wi-Fi of a connected OpenWrt router without the router agent. The page is the one
//! of `hardware.rs`, filled with what the window app itself could read.
use crate::openwrt::Missing;
use crate::sim::Sim;
use crate::State;
use egui::Ui;

pub fn show(ui: &mut Ui, sim: &Sim, st: &mut State, tab: usize) {
    super::hardware::without_agent(ui, sim, st, tab);
}

pub const NEEDS_IWINFO: &str = "Connected devices and their signal need the package rpcd-mod-iwinfo on the router.";

/// What to tell when a part could not be read.
pub fn why(m: Missing, not_installed: &'static str) -> &'static str {
    match m {
        Missing::NotInstalled => not_installed,
        Missing::Denied => "The router does not allow reading this yet. Run scripts/allow-speed-test.sh once, it installs the permission file, then connect again.",
        Missing::Failed => "The router did not answer this question.",
    }
}
