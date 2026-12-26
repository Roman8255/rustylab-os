//! Interfaces, ports, Wi-Fi and the firewall rules made here.

use super::Answer;
use crate::server::Shared;
use serde_json::Value;
use std::sync::Arc;

pub(super) fn get(_sh: &Arc<Shared>, _path: &str, _query: &str) -> Option<Answer> {
    None
}

pub(super) fn post(_sh: &Arc<Shared>, _path: &str, _body: &Value) -> Option<Result<(), String>> {
    None
}
