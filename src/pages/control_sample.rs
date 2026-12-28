//! What the agent would answer, made out of the sample home, so the client and policy pages are
//! one and the same with sample data. Changes stay in the app.
use crate::sim::{Band, Sim};
use serde_json::{json, Value};

/// Changes made to the sample home.
#[derive(Default)]
pub struct Sample {
    /// MAC -> alias, fixed address, pause, policy.
    devices: std::collections::HashMap<String, Value>,
    zones: Option<Value>,
    ping: Value,
    seeded: bool,
}

fn zones() -> Value {
    let rule = |id: &str, name: &str, src: &str, dest: &str, action: &str, port: &str| json!({"id": id, "name": name, "src": src, "dest": dest, "action": action, "proto": "tcp udp", "port": port, "enabled": true, "own": true});
    json!({"available": true, "zones": [{"name": "lan"}, {"name": "iot"}, {"name": "guest"}, {"name": "wan"}],
        "forwardings": [["lan", "wan"], ["lan", "iot"], ["iot", "wan"], ["guest", "wan"]],
        "rules": [rule("rustylab_zone_1", "Allow DNS to gateway", "guest", "lan", "ACCEPT", "53"), rule("rustylab_zone_2", "Camera uploads only", "iot", "lan", "ACCEPT", "445")]})
}

impl Sample {
    fn entry(&mut self, mac: &str) -> &mut Value {
        self.devices.entry(mac.to_uppercase()).or_insert_with(|| json!({}))
    }

    /// The sample home starts with a few limits, so that the pages have something to show.
    fn seed(&mut self, sim: &Sim) {
        if std::mem::replace(&mut self.seeded, true) {
            return;
        }
        for (name, down, up, night) in [("Kids Tablet", 50, 20, 3), ("PlayStation 5", 200, 50, 0), ("Guest Laptop", 100, 30, 0)] {
            if let Some(d) = sim.devices.iter().find(|d| d.name == name) {
                self.entry(&d.mac)["policy"] = json!({"down": down, "up": up, "week": [night, night, night, night, night, 0, 0], "enabled": true});
            }
        }
    }

    pub fn get(&mut self, sim: &Sim, path: &str) -> Value {
        self.seed(sim);
        let none = json!({});
        match path {
            "/api/clients" => {
                let all: Vec<Value> = sim.devices.iter().map(|d| {
                    let mac = d.mac.to_uppercase();
                    let e = self.devices.get(&mac).unwrap_or(&none);
                    let (up, down) = sim.device_rate(d, sim.time);
                    let wifi = (d.band != Band::Wired).then(|| json!({"ssid": "Home", "band": d.band.label(), "signal_dbm": d.dbm}));
                    json!({"mac": mac, "name": e["alias"].as_str().unwrap_or(d.name), "hostname": d.name, "model": d.model, "ip": d.ip, "online": true,
                        "static_ip": e["static"], "wifi": wifi, "port": (d.band == Band::Wired).then_some(d.port), "up_mbps": up, "down_mbps": down, "total_gb": d.gb24})
                }).collect();
                json!({"available": true, "clients": all})
            }
            "/api/control/status" => {
                let all: Vec<Value> = sim.devices.iter().filter_map(|d| {
                    let mac = d.mac.to_uppercase();
                    let e = self.devices.get(&mac).unwrap_or(&none);
                    let limit = d.limit.map(|l| json!({"down": l, "up": 0, "enabled": true, "week": [0, 0, 0, 0, 0, 0, 0]}));
                    let policy = if e["policy"].is_object() { e["policy"].clone() } else { limit.unwrap_or(Value::Null) };
                    (d.paused || e["lifted"].is_u64() || !policy.is_null()).then(|| json!({"mac": mac, "paused": d.paused, "lifted": e["lifted"], "remaining": e["remaining"], "policy": policy}))
                }).collect();
                json!({"available": true, "armed": true, "devices": all, "new": [], "watching": true})
            }
            "/api/policy/zones" => self.zones.get_or_insert_with(zones).clone(),
            "/api/clients/ping" => self.ping.clone(),
            _ => Value::Null,
        }
    }

    pub fn post(&mut self, sim: &mut Sim, path: &str, body: &Value) {
        self.seed(sim);
        let mac = body["mac"].as_str().unwrap_or("").to_uppercase();
        let at = sim.devices.iter().position(|d| d.mac.eq_ignore_ascii_case(&mac));
        match path {
            "/api/clients/alias" => self.entry(&mac)["alias"] = Some(body["name"].clone()).filter(|n| n != "").unwrap_or(Value::Null),
            "/api/clients/static" => self.entry(&mac)["static"] = Some(body["ip"].clone()).filter(|n| n != "").unwrap_or(Value::Null),
            "/api/clients/ping" => self.ping = json!({"mac": mac, "sent": 5, "received": 5, "min": 1.8, "avg": 2.4, "max": 4.1}),
            "/api/control/device" => {
                let (Some(i), action) = (at, body["action"].as_str().unwrap_or("")) else { return };
                sim.devices[i].paused = action == "pause";
                if action == "release" {
                    sim.devices[i].limit = None;
                    self.entry(&mac)["policy"] = Value::Null;
                }
                let e = self.entry(&mac);
                e["lifted"] = if action == "allow" { 3600.into() } else { Value::Null };
                e["remaining"] = match body["duration"].as_str() { Some("15m") => 900.into(), Some("1h") => 3600.into(), _ => Value::Null };
            }
            "/api/pause" => {
                if let Some(i) = at {
                    sim.devices[i].paused = body["pause"] == true;
                }
            }
            "/api/control/policy" => {
                if let Some(i) = at {
                    sim.devices[i].limit = body["down"].as_u64().filter(|v| *v > 0 && body["enabled"] == true).map(|v| v as u32);
                }
                self.entry(&mac)["policy"] = json!({"down": body["down"], "up": body["up"], "week": body["week"], "enabled": body["enabled"]});
            }
            "/api/control/clear" => {
                sim.devices.iter_mut().for_each(|d| (d.paused, d.limit) = (false, None));
                self.devices.values_mut().for_each(|e| *e = json!({"alias": e["alias"], "static": e["static"]}));
            }
            "/api/policy/zones" => {
                let all = self.zones.get_or_insert_with(zones);
                let Some(rules) = all["rules"].as_array_mut() else { return };
                let id = body["id"].as_str().unwrap_or("").to_string();
                match body["action"].as_str() {
                    Some("add") => {
                        let n = rules.len() + 10;
                        rules.push(json!({"id": format!("rustylab_zone_{n}"), "name": body["name"], "src": body["src"], "dest": body["dest"], "action": if body["target"] == "allow" { "ACCEPT" } else { "REJECT" }, "proto": if body["port"] == "" { "all" } else { "tcp udp" }, "port": body["port"], "enabled": true, "own": true}));
                    }
                    Some("delete") => rules.retain(|r| r["id"] != id.as_str()),
                    Some("toggle") => rules.iter_mut().filter(|r| r["id"] == id.as_str()).for_each(|r| r["enabled"] = body["enabled"].clone()),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}
