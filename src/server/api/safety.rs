//! Requests about pending changes (`server::safety`):
//! * `GET /api/safety`: `{"pending": false}` or the change with `id`, `files`, `remaining`, `ready`,
//!   `restoring`, `manual`, `drift`;
//! * `POST /api/safety/keep`, `/revert`, `/dismiss` with `{"id": ...}` (`dismiss` only when `manual`);
//! * `POST /api/confirm` with `{"op": ..., "target": ...}` is answered in `server::mod`.

use super::Answer;
use crate::server::http::Reply;
use crate::server::{safety, Shared};
use serde_json::{json, Value};
use std::net::IpAddr;
use std::time::Instant;

/// Uses up the `token` of a request the user said yes to (`POST /api/confirm`).
pub(super) fn confirmed(sh: &Shared, body: &Value, op: &str, target: &str, from: IpAddr) -> Result<(), String> {
    let token = body["token"].as_str().unwrap_or("");
    let ok = sh.api.tokens.consume(token, op, target, from, Instant::now());
    ok.then_some(()).ok_or_else(|| "the confirmation has expired, try again".into())
}

pub(super) fn get(sh: &Shared, path: &str) -> Option<Answer> {
    (path == "/api/safety").then(|| Ok(Reply::json(safety::status(&sh.host).map_or_else(|| json!({"pending": false}), |p| p.json()))))
}

pub(super) fn post(sh: &Shared, path: &str, body: &Value) -> Option<Result<(), String>> {
    let act = match path {
        "/api/safety/keep" => safety::keep,
        "/api/safety/revert" => safety::revert,
        "/api/safety/dismiss" => safety::dismiss,
        _ => return None,
    };
    Some(act(&sh.host, body["id"].as_str().unwrap_or("")).map_err(String::from))
}
