//! `/api/traffic`: packet capture and connections.

use super::http::{number, parse_query, Reply};
use super::Shared;
use crate::traffic::{self, capture, conntrack, dissect, filter::Filter, flows, pcap};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::Ipv6Addr;

/// Most packets in one list, and how many without `limit`.
const MAX_LIST: usize = 2000;
const DEFAULT_LIST: usize = 500;
const MAX_FILTER: usize = 500;
const MAX_FLOWS: usize = 1000;
/// The kernel's connection table.
pub(super) const TABLE: &str = "/proc/net/nf_conntrack";

pub(super) fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

fn flow_json(f: &traffic::Flow) -> Value {
    json!({"local": f.local.to_string(), "local_port": f.local_port, "remote": f.remote.to_string(), "remote_port": f.remote_port,
        "transport": f.transport.label(), "proto": f.proto.label(), "name": f.name, "up": f.up, "down": f.down,
        "packets": f.packets, "state": f.state})
}

impl Shared {
    pub(super) fn traffic_status(&self) -> Value {
        // ask the capture first: it takes its own lock before the store's
        let (running, error, preset) = (self.traffic.running(), self.traffic.error(), self.traffic.preset());
        let kernel_dropped = self.traffic.kernel_dropped();
        let offload = self.status.lock().unwrap_or_else(|e| e.into_inner()).offload;
        let store = self.store();
        json!({"offload": offload, "running": running, "iface": self.traffic.iface, "error": error,
            "preset": {"kind": preset.kind(), "value": preset.value()},
            "home6": store.home_prefixes().iter().map(Ipv6Addr::to_string).collect::<Vec<_>>(),
            "count": store.packets().len(), "next_seq": store.next_seq(), "dropped": store.dropped(), "kernel_dropped": kernel_dropped})
    }

    pub(super) fn store(&self) -> std::sync::MutexGuard<'_, flows::Store> {
        self.traffic.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Device names from the DHCP leases, by address. Call without the store's lock.
    fn lease_names(&self) -> HashMap<String, String> {
        let s = self.status.lock().unwrap_or_else(|e| e.into_inner());
        // a lease without a name carries the address in its place
        s.leases.iter().flatten().filter(|l| l.hostname != l.ip).map(|l| (l.ip.clone(), l.hostname.clone())).collect()
    }

    fn traffic_packets(&self, q: &HashMap<String, String>) -> Result<Reply, (u16, String)> {
        let since: u64 = number(q, "since")?.unwrap_or(0);
        let limit = number::<usize>(q, "limit")?.unwrap_or(DEFAULT_LIST).clamp(1, MAX_LIST);
        let text = q.get("filter").map(String::as_str).unwrap_or("");
        if text.len() > MAX_FILTER {
            return Err((400, "filter is too long".into()));
        }
        let filter = Filter::parse(text).map_err(|e| (400, e))?;
        let names = self.lease_names();
        let store = self.store();
        let mut list = Vec::new();
        let mut next = store.next_seq();
        let mut scanned = since;
        for p in store.packets().iter().skip_while(|p| p.seq < since) {
            if list.len() == limit {
                next = scanned; // there is more: go on right after the last one looked at
                break;
            }
            scanned = p.seq + 1;
            if filter.matches(p) {
                let (src, dst) = (p.d.src(), p.d.dst());
                list.push(json!({"seq": p.seq, "t_us": p.raw.ts_us, "len": p.raw.orig_len, "src_name": names.get(&src),
                    "dst_name": names.get(&dst), "src": src, "dst": dst,
                    "proto": p.d.proto.label(), "info": p.d.info}));
            }
        }
        drop(store);
        Ok(Reply::json(json!({"next": next, "packets": list})))
    }

    fn traffic_packet(&self, q: &HashMap<String, String>) -> Result<Reply, (u16, String)> {
        let seq: u64 = number(q, "seq")?.ok_or((400, "seq is missing".to_string()))?;
        let store = self.store();
        let p = store.get(seq).ok_or((404, "that packet is no longer kept".to_string()))?;
        let (seq, data) = (p.seq, p.raw.data.clone());
        drop(store);
        let range = |r: (usize, usize)| [r.0, r.1];
        let layers: Vec<Value> = dissect::layers(&data)
            .iter()
            .map(|l| {
                let fields: Vec<Value> = l.fields.iter().map(|f| json!({"name": f.name, "value": f.value, "range": range(f.range)})).collect();
                json!({"name": l.name, "range": range(l.range), "fields": fields})
            })
            .collect();
        Ok(Reply::json(json!({"seq": seq, "layers": layers, "hex": hex(&data)})))
    }

    fn traffic_pcap(&self, q: &HashMap<String, String>) -> Result<Reply, (u16, String)> {
        let since: u64 = number(q, "since")?.unwrap_or(0);
        let limit: usize = number(q, "limit")?.unwrap_or(usize::MAX).max(1);
        let store = self.store();
        let wanted = || store.packets().iter().skip_while(|p| p.seq < since);
        let next = match wanted().nth(limit) {
            Some(first_left_out) => first_left_out.seq,
            None => store.next_seq(),
        };
        let body = pcap::to_bytes(wanted().take(limit).map(|p| &p.raw));
        // packets the reader was due that the limits pushed out; a `clear` is not a gap
        let oldest = store.packets().front().map_or(store.next_seq(), |p| p.seq);
        let missed = if since == 0 { 0 } else { oldest.saturating_sub(since).min(store.dropped()) };
        drop(store);
        let extra = format!("X-Next-Seq: {next}\r\nX-Missed: {missed}\r\nContent-Disposition: attachment; filename=\"rustylab.pcap\"\r\n");
        Ok(Reply { ctype: "application/vnd.tcpdump.pcap", body, extra })
    }

    /// From the captured packets, or from the kernel's table when nothing was captured.
    fn traffic_flows(&self) -> Reply {
        let names = self.lease_names();
        let store = self.store();
        let mut list = store.flows();
        let mut protocols = store.protocols();
        let lan6 = store.home_prefixes().to_vec();
        drop(store);
        let (mut source, mut error) = ("capture", None);
        if list.is_empty() {
            source = "conntrack";
            protocols.clear();
            match self.host.try_read_bounded(TABLE, 4 << 20) {
                Ok(table) => list = conntrack::parse_with(&table, &|ip| flows::is_home(ip, &lan6)),
                Err(e) => error = Some(format!("the router's connection table cannot be read ({TABLE}: {e})")),
            }
        }
        let devices: Vec<Value> = flows::by_device(&list)
            .iter()
            .map(|d| {
                let talked: Vec<Value> = d.names.iter().take(20).map(|(n, b)| json!({"name": n, "bytes": b})).collect();
                let ip = d.ip.to_string();
                json!({"hostname": names.get(&ip), "ip": ip, "up": d.up, "down": d.down, "flows": d.flows, "names": talked})
            })
            .collect();
        let protocols: Vec<Value> = protocols.iter().map(|(p, n, b)| json!({"proto": p.label(), "packets": n, "bytes": b})).collect();
        let list: Vec<Value> = list
            .iter()
            .take(MAX_FLOWS)
            .map(|f| {
                let mut v = flow_json(f);
                v["hostname"] = json!(names.get(&f.local.to_string()));
                v
            })
            .collect();
        Reply::json(json!({"source": source, "error": error, "flows": list, "devices": devices, "protocols": protocols}))
    }

    pub(super) fn traffic_get(&self, path: &str, query: &str) -> Result<Reply, (u16, String)> {
        let q = parse_query(query).ok_or((400, "bad query".to_string()))?;
        match path {
            "/api/traffic/status" => Ok(Reply::json(self.traffic_status())),
            "/api/traffic/packets" => self.traffic_packets(&q),
            "/api/traffic/packet" => self.traffic_packet(&q),
            "/api/traffic/pcap" => self.traffic_pcap(&q),
            "/api/traffic/flows" => Ok(self.traffic_flows()),
            _ => Err((404, "not found".into())),
        }
    }

    pub(super) fn traffic_action(&self, request: &Value) -> Result<(), String> {
        match request.get("action").and_then(Value::as_str).unwrap_or("") {
            "start" => self.traffic.start_for(preset_of(request)?, time_of(request)?),
            "stop" => {
                self.traffic.stop();
                Ok(())
            }
            "clear" => {
                self.traffic.clear();
                Ok(())
            }
            _ => Err("unknown action".into()),
        }
    }
}

/// How long a start request wants to capture, if it says.
fn time_of(request: &Value) -> Result<Option<std::time::Duration>, String> {
    let Some(v) = request.get("minutes") else { return Ok(None) };
    let minutes = v.as_u64().filter(|m| (1..=u64::from(capture::MAX_MINUTES)).contains(m));
    let minutes = minutes.ok_or_else(|| format!("the capture time is 1 to {} minutes", capture::MAX_MINUTES))?;
    Ok(Some(std::time::Duration::from_secs(minutes * 60)))
}

/// The preset of a start request. A field that is misspelt or of the wrong type is an
/// error: it must never turn into "capture everything".
fn preset_of(request: &Value) -> Result<capture::Preset, String> {
    let unknown = || "unknown capture preset".to_string();
    if !request.as_object().is_some_and(|o| o.keys().all(|k| ["action", "preset", "value", "minutes"].contains(&k.as_str()))) {
        return Err(unknown());
    }
    let word = |key, default| match request.get(key) {
        None => Ok(default),
        Some(v) => v.as_str().ok_or_else(unknown),
    };
    capture::Preset::parse(word("preset", "all")?, word("value", "")?)
}

#[cfg(test)]
mod time_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_capture_time_is_checked() {
        assert_eq!(time_of(&json!({"action": "start"})), Ok(None));
        assert_eq!(time_of(&json!({"minutes": 240})), Ok(Some(std::time::Duration::from_secs(14_400))));
        for bad in [json!(0), json!(241), json!(-1), json!(1.5), json!("30"), json!(null)] {
            assert!(time_of(&json!({"minutes": bad})).is_err(), "{bad}");
        }
    }
}
