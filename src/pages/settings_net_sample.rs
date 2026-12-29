//! Made-up answers for the network settings of the sample home. Addresses from documentation ranges.

use serde_json::{json, Value};

pub fn answer(path: &str) -> Value {
    let now = super::unix_seconds();
    match path {
        "/api/setup" => json!({"available": true, "mode": "router", "cannotSwitch": null,
            "wan": {"proto": "pppoe", "user": "home@example.net", "hasPassword": true},
            "lan": {"ip": "192.168.1.1", "netmask": "255.255.255.0", "gateway": "", "dns": ""},
            "dhcp": {"on": true, "start": "100", "limit": "150", "leasetime": "12h"}, "upstream": null,
            "wifi": {"available": true, "radios": [{"id": "radio0", "band": "2.4 GHz", "ssid": "Home", "country": "SK", "on": true, "hasKey": true},
                {"id": "radio1", "band": "5 GHz", "ssid": "Home", "country": "SK", "on": true, "hasKey": true}]}}),
        "/api/network" => json!({"available": true, "interfaces": [{"name": "wan", "proto": "pppoe", "up": true, "uptime_s": 352_800,
            "ipv4": ["203.0.113.24/32"], "ipv6": ["2001:db8:40::1/60"], "gateway": "203.0.113.1", "dns": ["192.0.2.53"]}]}),
        "/api/gateway/wan-events" => json!({"events": [{"t": now - 7_200, "kind": "ipv4", "detail": "203.0.113.24"},
            {"t": now - 7_205, "kind": "redial", "detail": ""}, {"t": now - 180_000, "kind": "up", "detail": ""}, {"t": now - 180_090, "kind": "down", "detail": ""}]}),
        "/api/gateway/ledger" => json!({"sources": {"config": true, "leases": true, "neighbors": true},
            "pools": [{"interface": "lan", "start": "192.168.1.100", "end": "192.168.1.249", "lease": "12h"}],
            "entries": [
                {"ip": "192.168.1.101", "mac": "02:00:5E:00:00:07", "name": "guest-phone", "kind": "conflict", "expires": now + 3_600, "online": true},
                {"ip": "192.168.1.10", "mac": "02:00:5E:00:00:01", "name": "storage-box", "kind": "static", "expires": null, "online": true},
                {"ip": "192.168.1.20", "mac": "02:00:5E:00:00:02", "name": "printer", "kind": "static", "expires": null, "online": false},
                {"ip": "192.168.1.120", "mac": "02:00:5E:00:00:03", "name": "laptop", "kind": "dynamic", "expires": now + 30_000, "online": true},
                {"ip": "192.168.1.200", "mac": "02:00:5E:00:00:04", "name": "", "kind": "observed", "expires": null, "online": false}]}),
        "/api/gateway/dns" => json!({"upstreams": ["192.0.2.53", "192.0.2.54"], "cacheHit": 41, "logging": true,
            "rewrites": [{"domain": "nas.example", "ip": "192.168.1.10"}, {"domain": "*.lab.example", "ip": "192.168.1.10"}],
            "queries": [{"time": "12:00:04", "type": "A", "domain": "updates.example.com", "client": "192.168.1.120"},
                {"time": "12:00:01", "type": "AAAA", "domain": "video.example.net", "client": "192.168.1.101"}]}),
        "/api/adblock" => json!({"available": true, "enabled": true, "list": "sample", "lists": [{"id": "sample", "name": "Sample list"}],
            "counting": true, "since": null, "blocked": 1_914, "devices": [{"name": "living-room-tv", "address": "192.168.1.101", "blocked": 1_208},
                {"name": "phone", "address": "192.168.1.120", "blocked": 571}, {"name": "", "address": "192.168.1.200", "blocked": 135}],
            "count": 152_408, "updated": null, "running": false, "error": null, "bypassed": false, "allow": ["shop.example"]}),
        "/api/gateway/forwards" => json!({"rules": [
                {"id": "a1", "name": "web", "enabled": true, "proto": "tcp", "srcDport": "8443", "destIp": "192.168.1.10", "destPort": "8443"},
                {"id": "a2", "name": "game", "enabled": false, "proto": "tcp udp", "srcDport": "27000-27010", "destIp": "192.168.1.120", "destPort": "27000-27010"}],
            "upnp": {"known": true, "enabled": true, "leases": [{"proto": "UDP", "extPort": 3478, "intAddr": "192.168.1.101", "intPort": 3478, "desc": "video call"}]}}),
        "/api/gateway/sqm" => json!({"sections": [{"section": "wan", "interface": "pppoe-wan", "enabled": true, "downKbps": 280_000, "upKbps": 28_000}],
            "queues": [{"dev": "pppoe-wan", "kind": "cake", "bandwidthKbps": 28_000, "drops": 214, "ecnMarks": 1_302, "backlogBytes": 0}]}),
        "/api/gateway/exposure" => json!({"sources": {"static": true, "upnp": true, "kernel": true}, "entries": [
            {"kind": "dnat", "source": "static", "protocol": "tcp", "externalPort": "8443", "target": "192.168.1.10", "internalPort": "8443", "name": "web", "consistency": "match"},
            {"kind": "dnat", "source": "upnp", "protocol": "udp", "externalPort": "3478", "target": "192.168.1.101", "internalPort": "3478", "name": "video call", "consistency": "match"},
            {"kind": "input", "source": "static", "protocol": "udp", "externalPort": "51820", "target": "", "internalPort": "51820", "name": "vpn", "consistency": "unknown"}]}),
        "/api/gateway/notify" => json!({"enabled": false, "events": ["wan", "address", "device"], "webhookConfigured": false, "telegramConfigured": false, "sender": true}),
        "/api/policy/zones" => json!({"zones": [{"name": "lan", "forward": "ACCEPT"}, {"name": "iot", "forward": "REJECT"}, {"name": "wan", "forward": "REJECT"}],
            "forwardings": [["lan", "wan"], ["iot", "wan"]],
            "rules": [{"name": "Allow DNS to gateway", "src": "iot", "dest": "lan", "action": "ACCEPT", "proto": "tcp udp", "port": "53", "enabled": true},
                {"name": "Block IoT to admin ports", "src": "iot", "dest": "lan", "action": "REJECT", "proto": "tcp", "port": "22 80 443", "enabled": true},
                {"name": "Camera uploads", "src": "iot", "dest": "lan", "action": "ACCEPT", "proto": "tcp", "port": "445", "enabled": false}]}),
        "/api/overview" => json!({"tailscale": {"available": true, "online": true, "version": "1.80.0", "addresses": ["100.64.0.1"],
            "routes": ["192.168.1.0/24"], "peers": 4, "direct": 3, "relay": 1}}),
        _ => Value::Null,
    }
}
