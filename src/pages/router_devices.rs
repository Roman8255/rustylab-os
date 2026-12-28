//! Traffic per device on the overview of a connected router.

use crate::connect::Client;
use crate::openwrt::Snapshot;
use egui::Ui;

pub(super) fn traffic(_ui: &mut Ui, _snap: Option<&Snapshot>, _list: &[Client]) {}
