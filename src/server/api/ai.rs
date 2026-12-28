//! Access for assistants: named read-only tokens and `POST /mcp` (MCP over plain JSON-RPC).
//!
//! * `GET /api/tokens`: `{mcp, password, tokens: [{id, name, created, expires, used}]}`;
//! * `POST /api/tokens` `{action: create|revoke|mcp, name, days, id, on}`; the secret of a new
//!   token is the `note` of the answer and is never shown again;
//! * `POST /mcp` with `Authorization: Bearer <token>`. Only while MCP is switched on, only when
//!   the console has a password, and only tools that read.
//!
//! Only SHA-256 hashes are stored (`/etc/rustylab/tokens.json`, readable by root only).

use super::{lock, Answer};
use crate::server::http::{respond, same, Reply, Request};
use crate::server::{Host, Shared};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::net::{IpAddr, TcpStream};
use std::sync::{Arc, Mutex};

const FILE: &str = "etc/rustylab/tokens.json";
const MOST: usize = 16;

static WRITING: Mutex<()> = Mutex::new(());

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash(secret: &str) -> String {
    hex(&Sha256::digest(secret.as_bytes()))
}

fn random(n: usize) -> Result<String, String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|_| "no random numbers".to_string())?;
    Ok(hex(&b))
}

/// A damaged file means: no token is good and MCP is off.
fn load(host: &Host) -> Value {
    let kept = host.try_read_bounded(&format!("/{FILE}"), 64 << 10).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    kept.filter(|v| v["tokens"].is_array()).unwrap_or_else(|| json!({"mcp": false, "tokens": []}))
}

fn save(host: &Host, v: &Value) -> Result<(), String> {
    super::ops::write_private(host, FILE, &v.to_string()).map_err(|_| "The tokens could not be saved.".into())
}

pub(super) fn get(sh: &Shared, path: &str) -> Option<Answer> {
    (path == "/api/tokens").then(|| {
        let v = load(&sh.host);
        let tokens: Vec<Value> = v["tokens"].as_array().into_iter().flatten()
            .map(|t| json!({"id": t["id"], "name": t["name"], "created": t["created"], "expires": t["expires"]})).collect();
        Ok(Reply::json(json!({"available": true, "mcp": v["mcp"] == true, "password": !sh.password.is_empty(), "now": super::journal::now(), "tokens": tokens})))
    })
}

/// The answer's note is the secret of a new token.
pub(in crate::server) fn change(sh: &Shared, body: &Value) -> Result<Option<String>, String> {
    if sh.password.is_empty() {
        return Err("Set a password for the console first.".into());
    }
    let _one = lock(&WRITING);
    let mut v = load(&sh.host);
    let word = |k: &str| body[k].as_str().unwrap_or("").trim();
    let mut secret = None;
    match word("action") {
        "mcp" => v["mcp"] = json!(body["on"] == true),
        "create" => {
            let name = word("name");
            if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
                return Err("The name needs 1 to 40 characters.".into());
            }
            let days = body["days"].as_u64().filter(|d| *d <= 3650).ok_or("bad number of days")?;
            let now = super::journal::now();
            let new = format!("rl_{}", random(32)?);
            let list = v["tokens"].as_array_mut().ok_or("bad token file")?;
            if list.len() >= MOST {
                return Err("There are too many tokens, revoke one first.".into());
            }
            // 0 days: it does not end by itself
            let expires = if days == 0 { 0 } else { now + days * 86400 };
            list.push(json!({"id": random(8)?, "name": name, "hash": hash(&new), "created": now, "expires": expires}));
            secret = Some(new);
        }
        "revoke" => {
            let id = word("id");
            let list = v["tokens"].as_array_mut().ok_or("bad token file")?;
            let before = list.len();
            list.retain(|t| t["id"] != id);
            if list.len() == before {
                return Err("There is no such token.".into());
            }
        }
        _ => return Err("unknown action".into()),
    }
    save(&sh.host, &v)?;
    Ok(secret)
}

fn allowed(sh: &Shared, header: Option<&str>) -> bool {
    let Some(secret) = header.and_then(|h| h.strip_prefix("Bearer ")) else { return false };
    let v = load(&sh.host);
    if sh.password.is_empty() || v["mcp"] != true {
        return false;
    }
    let (given, now) = (hash(secret.trim()), super::journal::now());
    v["tokens"].as_array().into_iter().flatten().any(|t| {
        let ends = t["expires"].as_u64().unwrap_or(1);
        same(given.as_bytes(), t["hash"].as_str().unwrap_or("").as_bytes()) && (ends == 0 || now < ends)
    })
}

/// (tool, address it reads, what it is for)
const TOOLS: [(&str, &str, &str); 7] = [
    ("router_status", "/api/status", "Model, uptime, load, memory, traffic, devices and containers"),
    ("network", "/api/network", "Interfaces, addresses and routes"),
    ("ports", "/api/ports", "Ethernet ports and their links"),
    ("wireless", "/api/wireless", "Wi-Fi radios, networks and clients, without passwords"),
    ("firewall", "/api/firewall", "Firewall zones, rules and redirects"),
    ("services", "/api/services", "System services and whether they run"),
    ("timeline", "/api/timeline", "Events and operations of the last day"),
];

fn call(sh: &Arc<Shared>, name: &str) -> Option<String> {
    let (_, path, _) = TOOLS.iter().find(|t| t.0 == name)?;
    if *path == "/api/status" {
        return Some(sh.status_json().to_string());
    }
    let answer = super::get(sh, path, "")?.ok()?;
    String::from_utf8(answer.body).ok()
}

fn rpc(sh: &Arc<Shared>, request: &Value) -> Option<Value> {
    // a notification has no id and gets no answer
    let id = request.get("id").filter(|i| i.is_string() || i.is_number())?.clone();
    let result = |r: Value| Some(json!({"jsonrpc": "2.0", "id": id.clone(), "result": r}));
    let error = |code: i64, message: &str| Some(json!({"jsonrpc": "2.0", "id": id.clone(), "error": {"code": code, "message": message}}));
    match request["method"].as_str().unwrap_or("") {
        "initialize" => result(json!({
            "protocolVersion": request["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "rustylab-os", "version": env!("CARGO_PKG_VERSION")},
        })),
        "ping" => result(json!({})),
        "tools/list" => result(json!({"tools": TOOLS.iter().map(|(name, _, about)| json!({
            "name": name, "description": about,
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
            "annotations": {"readOnlyHint": true},
        })).collect::<Vec<_>>()})),
        "tools/call" => match call(sh, request["params"]["name"].as_str().unwrap_or("")) {
            Some(text) => result(json!({"content": [{"type": "text", "text": text}], "isError": false})),
            None => error(-32602, "unknown tool"),
        },
        _ => error(-32601, "unknown method"),
    }
}

/// `POST /mcp`. Answered apart from the console: a token opens nothing else.
pub(in crate::server) fn mcp(stream: &TcpStream, req: &Request, sh: &Arc<Shared>, from: IpAddr) {
    let say = |code: u16, v: Value| respond(stream, code, "application/json", v.to_string().as_bytes(), "");
    if !req.json || !crate::server::http::same_origin(req.origin.as_deref(), req.host.as_deref()) {
        return say(403, json!({"error": "send application/json, not from a web page"}));
    }
    if !allowed(sh, req.auth.as_deref()) {
        crate::server::host::log_line(&format!("MCP request without a good token from {from}"));
        return say(401, json!({"error": "a token is required"}));
    }
    match serde_json::from_slice::<Value>(&req.body).ok().filter(Value::is_object) {
        Some(request) => match rpc(sh, &request) {
            Some(answer) => say(200, answer),
            None => respond(stream, 202, "application/json", b"", ""),
        },
        None => say(400, json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "parse error"}})),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::server::api::testing::{post, Fake};
    use crate::server::testkit::{auth, raw, up};

    fn mcp_call(addr: std::net::SocketAddr, bearer: &str, body: Value) -> String {
        let body = body.to_string();
        raw(addr, &format!("POST /mcp HTTP/1.1\r\nHost: x\r\nAuthorization: {bearer}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()))
    }

    #[test]
    fn a_token_reads_only_and_only_while_mcp_is_on() {
        let (addr, sh) = Fake::default().serve("mcp");
        let (code, v) = post(addr, "/api/tokens", json!({"action": "create", "name": "helper", "days": 7}));
        assert_eq!(code, 200, "{v}");
        let secret = v["note"].as_str().unwrap().to_string();
        let bearer = format!("Bearer {secret}");
        let file = sh.host.try_read_bounded(&format!("/{FILE}"), 1 << 16).unwrap();
        assert!(!file.contains(&secret) && file.contains(&hash(&secret)));
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
        assert!(mcp_call(addr, &bearer, list.clone()).starts_with("HTTP/1.1 401"), "off");
        assert_eq!(post(addr, "/api/tokens", json!({"action": "mcp", "on": true})).0, 200);
        assert!(mcp_call(addr, &bearer, list.clone()).contains("router_status"));
        assert!(mcp_call(addr, "Bearer rl_00", list.clone()).starts_with("HTTP/1.1 401"));
        assert!(mcp_call(addr, &auth("pw"), list.clone()).starts_with("HTTP/1.1 401"), "the password is no token");
        let status = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "router_status"}});
        assert!(mcp_call(addr, &bearer, status).contains("isError"));
        // a token opens nothing of the console
        let answer = raw(addr, &format!("GET /api/status HTTP/1.1\r\nHost: x\r\nAuthorization: {bearer}\r\n\r\n"));
        assert!(answer.starts_with("HTTP/1.1 401") || answer.starts_with("HTTP/1.1 429"), "{answer}");
        let id = load(&sh.host)["tokens"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(post(addr, "/api/tokens", json!({"action": "revoke", "id": id})).0, 200);
        assert!(mcp_call(addr, &bearer, list).starts_with("HTTP/1.1 401"));
    }

    #[test]
    fn no_password_no_tokens() {
        let (_, sh, _) = up("mcp-open", "");
        assert!(change(&sh, &json!({"action": "create", "name": "a", "days": 1})).is_err());
        assert!(change(&sh, &json!({"action": "mcp", "on": true})).is_err());
        assert!(!allowed(&sh, Some("Bearer x")));
    }
}
