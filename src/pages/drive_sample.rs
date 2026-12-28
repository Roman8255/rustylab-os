//! Made-up answers in the shape of the agent's, for the sample home.
use serde_json::{json, Value};

pub fn answer(path: &str) -> Value {
    let route = path.split('?').next().unwrap_or(path);
    const T: i64 = 1_798_400_000;
    match route {
        "/api/files/roots" => json!({"available": true, "roots": [{"name": "Media", "path": "/mnt/data/media"}, {"name": "Backups", "path": "/mnt/archive/backups"}]}),
        "/api/files/list" => json!({"readOnly": false, "partial": false, "entries": [
            {"name": "Movies", "kind": "dir", "size": null, "mtime": T}, {"name": "Photos", "kind": "dir", "size": null, "mtime": T - 90_000},
            {"name": "holiday.mp4", "kind": "file", "size": 1_400_000_000u64, "mtime": T - 500_000}, {"name": "notes.txt", "kind": "file", "size": 11_000, "mtime": T - 7_000}]}),
        "/api/files/text" => json!({"text": "Sample text file.\n", "truncated": false}),
        "/api/disks" => json!({"available": true, "disks": [
            {"name": "nvme0n1", "model": "Sample NVMe", "size": 1_000_000_000_000u64, "rotational": false, "state": null, "mounts": [{"point": "/mnt/data", "total": 980_000_000_000u64, "free": 370_000_000_000u64}]},
            {"name": "sda", "model": "Sample HDD", "size": 2_000_000_000_000u64, "rotational": true, "state": "standby", "mounts": [{"point": "/mnt/archive", "total": 1_960_000_000_000u64, "free": 580_000_000_000u64}]}]}),
        "/api/disks/usage" => json!({"running": false, "busy": false, "spinning": false, "result": {"total": 610_000_000_000u64, "partial": false, "at": T, "entries": [
            {"name": "Movies", "bytes": 420_000_000_000u64, "dir": true}, {"name": "Photos", "bytes": 180_000_000_000u64, "dir": true}, {"name": "holiday.mp4", "bytes": 1_400_000_000u64, "dir": false}]}}),
        "/api/disks/sleep" => json!({"available": true, "enabled": true, "idleMinutes": 20, "running": true}),
        "/api/disks/wake" => json!({"now": T + 600, "disks": [{"disk": "sda", "lastIo": T, "events": [{"at": T, "reads": 120, "writes": 0, "readBytes": 2_400_000, "writeBytes": 0, "holders": ["smbd"]}]}]}),
        "/api/disks/smart" => json!({"state": "active", "readAt": T, "attrs": [
            {"name": "Reallocated_Sector_Ct", "value": "100", "worst": "100", "thresh": "010", "raw": "0"},
            {"name": "Temperature_Celsius", "value": "064", "worst": "052", "thresh": "000", "raw": "36"}]}),
        "/api/samba" => json!({"available": true, "shares": [{"id": "a", "name": "media", "path": "/mnt/data/media", "users": "", "readOnly": true, "guest": true},
            {"id": "b", "name": "backups", "path": "/mnt/archive/backups", "users": "sam", "readOnly": false, "guest": false}],
            "sessions": [{"ip": "192.0.2.20", "connections": 2}]}),
        _ => json!({}),
    }
}
