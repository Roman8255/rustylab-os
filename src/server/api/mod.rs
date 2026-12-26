//! Further groups of requests, one file each. A group answers `None` for paths that are not
//! its own. What the router cannot tell is said with `"available": false` and a `"reason"`,
//! never with an invented value.
//!
//! These run when someone asks, not in the once-a-second sampling, so they must keep a short
//! cache of their own and use `Runner::run_limited`.

mod network;
mod system;

use super::http::Reply;
use super::Shared;
use serde_json::Value;
use std::sync::Arc;

pub(super) type Answer = Result<Reply, (u16, String)>;

pub(super) fn get(sh: &Arc<Shared>, path: &str, query: &str) -> Option<Answer> {
    network::get(sh, path, query).or_else(|| system::get(sh, path, query))
}

pub(super) fn post(sh: &Arc<Shared>, path: &str, body: &Value) -> Option<Result<(), String>> {
    network::post(sh, path, body).or_else(|| system::post(sh, path, body))
}
