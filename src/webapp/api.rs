//! The agent's requests and answers. Nothing here needs a browser.
use crate::openwrt::{Cmd, ContainerInfo, Lease, Snapshot};
use crate::speedtest::{Event, Part, Report};
use serde_json::{json, Value};

/// `/api/snapshot`. `None`: this is not an answer of the agent.
pub fn snapshot(v: &Value) -> Option<Snapshot> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let hostname = v["hostname"].as_str()?.to_string();
    // Load and memory are shown together. A snapshot says "not known" with a memory of zero, so
    // one missing number leaves out all three instead of becoming a zero on the screen.
    let machine = v["load1"].as_f64().zip(v["mem_total"].as_u64()).zip(v["mem_free"].as_u64());
    let ((load1, mem_total), mem_free) = machine.unwrap_or_default();
    let list = |key: &str| v[key].as_array().map(|a| a.iter());
    Some(Snapshot {
        taken_ms: v["taken_ms"].as_u64(),
        hostname,
        model: text(&v["model"]),
        release: text(&v["release"]),
        uptime_s: v["uptime_s"].as_u64().unwrap_or(0),
        load1: load1 as f32,
        mem_total,
        mem_free,
        leases: list("leases").map(|all| all.map(|l| Lease { hostname: text(&l["hostname"]), ip: text(&l["ip"]), mac: text(&l["mac"]) }).collect()),
        rx_bytes: v["rx_bytes"].as_u64(),
        tx_bytes: v["tx_bytes"].as_u64(),
        wan_ip: v["wan_ip"].as_str().map(String::from),
        temp_c: v["temp_c"].as_f64().map(|t| t as f32),
        paused: list("paused").map(|all| all.map(text).collect()),
        containers: list("containers").map(|all| {
            all.map(|c| ContainerInfo { name: text(&c["name"]), image: text(&c["image"]), running: c["running"] == true, port: text(&c["port"]), status: text(&c["status"]) }).collect()
        }),
        lan6: list("lan6").into_iter().flatten().filter_map(|a| a.as_str()?.parse().ok()).collect(),
        offload: v["offload"].as_bool(),
        // ports, Wi-Fi and connections are not asked for yet
        hw: None,
        conntrack: None,
        conntrack_asked: false,
    })
}

/// Where a command goes and what is sent. The agent knows a few named actions and runs nothing
/// else: a program from `Cmd::Exec` is matched whole against them, never passed on.
pub fn request(cmd: &Cmd) -> Result<(&'static str, Value), String> {
    let action = |name: &str| Ok(("/api/action", json!({"name": name})));
    match cmd {
        Cmd::Reboot => action("reboot"),
        Cmd::ReconnectWan => action("wan"),
        Cmd::Exec { command, params, .. } => {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            match (command.as_str(), params.as_slice()) {
                ("/etc/init.d/dnsmasq", ["restart"]) => action("dns"),
                ("/etc/init.d/odhcpd", ["restart"]) => action("dhcp"),
                ("/sbin/sysupgrade", ["-b", "/tmp/rustylab-snapshot.tar.gz"]) => action("snapshot"),
                _ => Err("not available on this router".into()),
            }
        }
        Cmd::Pause { mac, pause } => Ok(("/api/pause", json!({"mac": mac, "pause": pause}))),
        Cmd::Docker { name, action } => Ok(("/api/docker", json!({"name": name, "action": action}))),
        // how it goes is asked of `/api/status`, see `speed`
        Cmd::SpeedTest => Ok(("/api/speedtest", json!({}))),
    }
}

/// How a started speed test is doing, from `/api/status`. `None`: this is not such an answer.
pub fn speed(status: &Value) -> Option<Event> {
    let s = status.get("speedtest")?.as_object()?;
    let number = |v: &Value| v.as_f64().map(|n| n as f32);
    if let Some(now) = s.get("running").filter(|v| !v.is_null()) {
        return Some(Event::Progress(Part::parse(now["part"].as_str()?)?, number(&now["mbps"])));
    }
    if let Some(r) = s.get("result").filter(|v| !v.is_null()) {
        let report = Report { latency_ms: number(&r["latency_ms"]), down_mbps: number(&r["down_mbps"]), up_mbps: number(&r["up_mbps"]), problem: r["problem"].as_str().map(String::from) };
        return Some(Event::Done(Ok(report)));
    }
    // neither running nor over: the agent was started again meanwhile
    let why = s.get("error").and_then(Value::as_str).unwrap_or("the speed test was lost");
    Some(Event::Done(Err(why.into())))
}

/// Why the agent did not do it: its own words, else the number.
pub fn refusal(code: u16, body: &str) -> String {
    if code == 401 {
        return "the agent refused the password".into();
    }
    let said = serde_json::from_str::<Value>(body).ok().and_then(|v| v["error"].as_str().map(String::from));
    said.unwrap_or_else(|| format!("the agent answered HTTP {code}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exec(command: &str, params: &[&str]) -> Cmd {
        Cmd::Exec { label: "x".into(), command: command.into(), params: params.iter().map(|p| p.to_string()).collect() }
    }

    #[test]
    fn a_program_is_never_passed_on() {
        assert_eq!(request(&exec("/etc/init.d/dnsmasq", &["restart"])).unwrap(), ("/api/action", json!({"name": "dns"})));
        assert_eq!(request(&exec("/etc/init.d/odhcpd", &["restart"])).unwrap().1, json!({"name": "dhcp"}));
        for (command, params) in [("/bin/sh", &["-c", "id"][..]), ("/etc/init.d/dnsmasq", &["stop"]), ("/etc/init.d/dnsmasq", &["restart", "x"]), ("/sbin/sysupgrade", &["-b", "/etc/passwd"]), ("dns", &[])] {
            assert!(request(&exec(command, params)).is_err(), "{command} {params:?}");
        }
    }

    /// What the console page sends has to stay known here.
    #[cfg(feature = "gui")]
    #[test]
    fn every_console_action_has_a_name() {
        let mut sim = crate::sim::Sim::empty();
        sim.real = Some(crate::openwrt::Real::new(Snapshot::default()));
        let mut st = crate::State::default();
        for i in (0..crate::pages::console::ACTIONS.len()).filter(|i| *i != 2) {
            crate::pages::console::run_action(&mut sim, &mut st, i, 0.0);
        }
        assert_eq!(st.cmds.len(), 5);
        let names: Vec<_> = st.cmds.iter().map(|c| request(c).unwrap().1["name"].as_str().unwrap().to_string()).collect();
        assert_eq!(names, ["reboot", "dns", "snapshot", "dhcp", "wan"]);
    }

    #[test]
    fn a_speed_test_is_followed_as_the_agent_tells_it() {
        assert_eq!(request(&Cmd::SpeedTest).unwrap().0, "/api/speedtest");
        let at = |running: Value, result: Value, error: Value| speed(&json!({"speedtest": {"running": running, "result": result, "error": error}}));
        let no = Value::Null;
        assert_eq!(at(json!({"part": "latency", "mbps": null}), no.clone(), no.clone()), Some(Event::Progress(Part::Latency, None)));
        assert_eq!(at(json!({"part": "upload", "mbps": 2.5}), no.clone(), no.clone()), Some(Event::Progress(Part::Upload, Some(2.5))));
        let report = Report { latency_ms: Some(1.5), down_mbps: Some(90.0), up_mbps: None, problem: Some("upload: refused".into()) };
        assert_eq!(at(no.clone(), report.json(), no.clone()), Some(Event::Done(Ok(report))));
        assert_eq!(at(no.clone(), no.clone(), json!("cannot reach it")), Some(Event::Done(Err("cannot reach it".into()))));
        assert_eq!(at(no.clone(), no.clone(), no.clone()), Some(Event::Done(Err("the speed test was lost".into()))));
        assert_eq!((speed(&json!({"error": "x"})), speed(&json!({"speedtest": null}))), (None, None));
    }

    #[test]
    fn missing_values_do_not_become_zeros() {
        assert!(snapshot(&json!({"error": "x"})).is_none() && snapshot(&Value::Null).is_none());
        let s = snapshot(&json!({"hostname": "", "load1": 0.5, "mem_total": 1000, "mem_free": null})).unwrap();
        assert_eq!((s.mem_total, s.rx_bytes, s.temp_c, s.offload), (0, None, None, None));
        assert!(s.leases.is_none() && s.paused.is_none() && s.containers.is_none() && s.wan_ip.is_none());
        #[cfg(feature = "gui")]
        assert_eq!(crate::pages::router::from_openwrt(&s), crate::connect::Status::default());
    }

    #[test]
    fn refusals_say_why() {
        assert_eq!(refusal(401, "password required"), "the agent refused the password");
        assert_eq!(refusal(400, r#"{"ok":false,"error":"bad MAC address"}"#), "bad MAC address");
        assert_eq!(refusal(500, "<html>"), "the agent answered HTTP 500");
    }
}
