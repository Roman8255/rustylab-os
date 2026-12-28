//! What the agent reads from the machine it runs on and what it may change there.

use crate::openwrt;
use crate::traffic::capture;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::IpAddr;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Longest time and answer of a command that asks for nothing else.
const RUN_TIME: Duration = Duration::from_secs(60);
const RUN_BYTES: u64 = 4 << 20;

/// Starts programs. Replaced by a recorder in tests.
pub trait Runner: Send + Sync {
    fn run(&self, cmd: &str, args: &[&str]) -> Result<String, String>;
    /// The same for a program that may hang or say very much: it is ended after `time`, and an
    /// answer of more than `max` bytes is an error.
    fn run_limited(&self, cmd: &str, args: &[&str], _time: Duration, _max: u64) -> Result<String, String> {
        self.run(cmd, args)
    }
    /// The same for a program whose exit status is not only about failure (`smartctl`): what it
    /// printed is given also then.
    fn run_any(&self, cmd: &str, args: &[&str], time: Duration, max: u64) -> Result<String, String> {
        self.run_limited(cmd, args, time, max)
    }
    /// Starts a program that goes on by itself, also when the agent ends. Recorders just note it.
    fn detach(&self, cmd: &str, args: &[&str]) -> Result<(), String> {
        self.run(cmd, args).map(|_| ())
    }
    /// Standard output and error output of a program, each cut to its last `max` bytes. For logs.
    fn run_both(&self, cmd: &str, args: &[&str], time: Duration, max: u64) -> Result<(String, String), String> {
        self.run_limited(cmd, args, time, max).map(|out| (out, String::new()))
    }
}

pub struct SysRunner;

impl Runner for SysRunner {
    fn run(&self, cmd: &str, args: &[&str]) -> Result<String, String> {
        self.run_limited(cmd, args, RUN_TIME, RUN_BYTES)
    }

    fn detach(&self, cmd: &str, args: &[&str]) -> Result<(), String> {
        let mut command = Command::new(cmd);
        command.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        // a group of its own, so that what stops the agent does not reach it
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.spawn().map_err(|e| format!("{cmd}: {e}"))?;
        // collected when it ends; without the thread it only stays listed until we end
        let _ = std::thread::Builder::new().spawn(move || child.wait());
        Ok(())
    }

    fn run_limited(&self, cmd: &str, args: &[&str], time: Duration, max: u64) -> Result<String, String> {
        run_bounded(cmd, args, time, max, false)
    }

    fn run_any(&self, cmd: &str, args: &[&str], time: Duration, max: u64) -> Result<String, String> {
        run_bounded(cmd, args, time, max, true)
    }

    fn run_both(&self, cmd: &str, args: &[&str], time: Duration, max: u64) -> Result<(String, String), String> {
        let until = Instant::now() + time;
        let mut child = Command::new(cmd).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{cmd}: {e}"))?;
        let (out, err) = (tail(child.stdout.take(), max as usize), tail(child.stderr.take(), max as usize));
        let status = loop {
            match child.try_wait().map_err(|e| format!("{cmd}: {e}"))? {
                Some(status) => break status,
                None if Instant::now() >= until => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{cmd} did not finish in time"));
                }
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        };
        if !status.success() {
            return Err(format!("{cmd} exited with {status}"));
        }
        let read = |r: Receiver<Vec<u8>>| r.recv_timeout(Duration::from_secs(2)).map(|t| String::from_utf8_lossy(&t).into_owned()).map_err(|_| format!("the answer of {cmd} could not be read"));
        Ok((read(out)?, read(err)?))
    }
}

fn run_bounded(cmd: &str, args: &[&str], time: Duration, max: u64, keep_failed: bool) -> Result<String, String> {
    let until = Instant::now() + time;
    let mut child = Command::new(cmd).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{cmd}: {e}"))?;
    // Both pipes are read in threads, so a full one cannot stop the program. A service that
    // a script leaves running keeps the pipe open: then the wait below ends, not the thread.
    let (out, err) = (drain(child.stdout.take(), max), drain(child.stderr.take(), 64 << 10));
    let left = || until.saturating_duration_since(Instant::now());
    let status = loop {
        match child.try_wait().map_err(|e| format!("{cmd}: {e}"))? {
            Some(status) => break status,
            None if left().is_zero() => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{cmd} did not finish in time"));
            }
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    let grace = left().min(Duration::from_secs(2));
    if status.success() || keep_failed {
        let text = match out.recv_timeout(grace) {
            Ok(text) => text,
            // a service it started keeps the pipe open
            Err(RecvTimeoutError::Timeout) => Vec::new(),
            // nobody could read it: that is not an empty answer
            Err(RecvTimeoutError::Disconnected) => return Err(format!("the answer of {cmd} could not be read")),
        };
        if text.len() as u64 > max {
            return Err(format!("the answer of {cmd} is too long"));
        }
        Ok(String::from_utf8_lossy(&text).into_owned())
    } else {
        let err = String::from_utf8_lossy(&err.recv_timeout(grace).unwrap_or_default()).trim().to_string();
        Err(if err.is_empty() { format!("{cmd} exited with {status}") } else { err })
    }
}

/// Reads a pipe to its end and hands over its last `max` bytes.
fn tail(pipe: Option<impl Read + Send + 'static>, max: usize) -> Receiver<Vec<u8>> {
    let (send, receive) = channel();
    let read = move || {
        let (mut kept, mut chunk) = (Vec::new(), [0u8; 8192]);
        if let Some(mut pipe) = pipe {
            while let Ok(n @ 1..) = pipe.read(&mut chunk) {
                kept.extend_from_slice(chunk.get(..n).unwrap_or_default());
                if kept.len() > max.saturating_mul(2) {
                    kept.drain(..kept.len() - max);
                }
            }
        }
        kept.drain(..kept.len().saturating_sub(max));
        let _ = send.send(kept);
    };
    let _ = std::thread::Builder::new().spawn(read);
    receive
}

/// Reads a pipe to its end and hands over at most `max` + 1 bytes of it.
fn drain(pipe: Option<impl Read + Send + 'static>, max: u64) -> Receiver<Vec<u8>> {
    let (send, receive) = channel();
    let read = move || {
        let mut kept = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.by_ref().take(max + 1).read_to_end(&mut kept);
            let _ = std::io::copy(&mut pipe, &mut std::io::sink());
        }
        let _ = send.send(kept);
    };
    // without a thread the channel closes, which the caller sees as an error
    let _ = std::thread::Builder::new().spawn(read);
    receive
}

/// One line for the system log. `eprintln!` would end the agent when nobody reads its output.
pub(super) fn log_line(text: &str) {
    let _ = writeln!(std::io::stderr(), "rustylab-os: {text}");
}

/// Hold this from the first change of the router's configuration to its reload: `uci` keeps one
/// set of pending changes for everybody. There is one configuration per machine, hence a static.
pub(super) fn config_lock() -> MutexGuard<'static, ()> {
    static CONFIG: Mutex<()> = Mutex::new(());
    CONFIG.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Host {
    /// Files are read below this folder ("/" on a real router, a fixture folder in tests).
    pub root: PathBuf,
    pub wan: String,
    pub runner: Box<dyn Runner>,
    /// The home-side interface that packet capture listens on.
    pub lan: String,
    /// Where captured bytes come from. Replaced by a fake in tests.
    pub capture: Arc<dyn capture::Source>,
}

pub fn parse_uptime(text: &str) -> Option<u64> {
    text.split_whitespace().next()?.parse::<f64>().ok().map(|s| s as u64)
}

pub fn parse_loadavg(text: &str) -> Option<f32> {
    text.split_whitespace().next()?.parse().ok()
}

/// `DISTRIB_DESCRIPTION` of `/etc/openwrt_release`.
pub fn parse_release(text: &str) -> Option<String> {
    let v = text.lines().find_map(|l| l.trim().strip_prefix("DISTRIB_DESCRIPTION="))?;
    let v = v.trim_matches(['\'', '"']).trim();
    (!v.is_empty()).then(|| v.to_string())
}

/// (total, available) in bytes; `None` for what is not written there.
pub fn parse_meminfo(text: &str) -> (Option<u64>, Option<u64>) {
    let get = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|r| r.split_whitespace().next())
            .and_then(|n| n.parse::<u64>().ok())
            .map(|kb| kb.saturating_mul(1024))
    };
    (get("MemTotal:"), get("MemAvailable:").or_else(|| get("MemFree:")))
}

/// (received, sent) byte counters of one interface from `/proc/net/dev`.
pub fn parse_net_dev(text: &str, dev: &str) -> Option<(u64, u64)> {
    text.lines().find_map(|l| {
        let (name, rest) = l.split_once(':')?;
        if name.trim() != dev {
            return None;
        }
        let f: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        Some((*f.first()?, *f.get(8)?))
    })
}

/// First address from `ip -4 -o addr show dev eth0`.
pub fn parse_ip_addr(text: &str) -> Option<String> {
    let rest = text.split(" inet ").nth(1)?;
    Some(rest.split(['/', ' ']).next()?.to_string())
}

/// Pause rules from `uci show firewall`, as MAC addresses.
pub fn parse_uci_paused(text: &str) -> Vec<String> {
    let v = json!({"values": text.lines().filter_map(|l| {
        let name = l.strip_prefix("firewall.")?.split('=').next()?;
        if name.contains('.') { None } else { Some((name.to_string(), Value::Null)) }
    }).collect::<serde_json::Map<String, Value>>()});
    openwrt::paused_from_sections(&v)
}

/// Addresses of a device in the answer of `ip neigh show`:
/// `192.168.1.10 dev br-lan lladdr 02:4c:ab:00:00:0a REACHABLE`.
pub fn parse_neigh(text: &str, mac: &str) -> Vec<IpAddr> {
    text.lines()
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let ip = words.next()?.parse().ok()?;
            words.find(|w| *w == "lladdr")?;
            words.next()?.eq_ignore_ascii_case(mac).then_some(ip)
        })
        .collect()
}

pub fn valid_mac(s: &str) -> bool {
    s.len() == 17 && s.split(':').count() == 6 && s.split(':').all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()))
}

pub fn valid_container(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)) && !s.starts_with('-')
}

impl Host {
    pub(super) fn read(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join(path.trim_start_matches('/'))).ok()
    }

    /// Like `read`, but never more than `max` bytes; empty when the file cannot be read.
    // only `api` may want it: the connection table has to tell unreadable from empty
    #[allow(dead_code)]
    pub(super) fn read_bounded(&self, path: &str, max: u64) -> String {
        self.try_read_bounded(path, max).unwrap_or_default()
    }

    /// The same, but says why the file cannot be read.
    pub(super) fn try_read_bounded(&self, path: &str, max: u64) -> std::io::Result<String> {
        let mut buf = Vec::new();
        std::fs::File::open(self.root.join(path.trim_start_matches('/')))?.take(max).read_to_end(&mut buf)?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    pub(super) fn counters(&self) -> Option<(u64, u64)> {
        parse_net_dev(&self.read("/proc/net/dev")?, &self.wan)
    }

    /// Pauses a device or lets it back in. The answer is something the user should know
    /// although it worked.
    pub fn set_paused(&self, mac: &str, pause: bool) -> Result<Option<String>, String> {
        if !valid_mac(mac) {
            return Err("bad MAC address".into());
        }
        let _guard = config_lock();
        // it commits the firewall, which would spoil a change that waits to be kept
        super::safety::check_free(self)?;
        let r = &self.runner;
        self.write_pause_rule(mac, pause).inspect_err(|_| {
            let _ = r.run("uci", &["revert", "firewall"]);
        })?;
        r.run("/etc/init.d/firewall", &["reload"]).map_err(|e| format!("saved, but the firewall did not take it over: {e}"))?;
        Ok(if pause { self.cut_connections(mac) } else { None })
    }

    fn write_pause_rule(&self, mac: &str, pause: bool) -> Result<(), String> {
        let (r, sec) = (&self.runner, openwrt::pause_section(mac));
        // `uci delete` fails for a missing rule and for a real problem alike, so look first
        let there = r.run("uci", &["show", "firewall"])?.lines().any(|l| l.split('=').next() == Some(&format!("firewall.{sec}")));
        if there {
            r.run("uci", &["delete", &format!("firewall.{sec}")])?;
        }
        if pause {
            let p = |k: &str| format!("firewall.{sec}.{k}");
            r.run("uci", &["set", &format!("firewall.{sec}=rule")])?;
            for (k, v) in [("name", sec.as_str()), ("src", "lan"), ("dest", "wan"), ("target", "REJECT")] {
                r.run("uci", &["set", &format!("{}={v}", p(k))])?;
            }
            r.run("uci", &["set", &format!("{}={}", p("src_mac"), mac.to_uppercase())])?;
        }
        r.run("uci", &["commit", "firewall"]).map(|_| ())
    }

    /// The firewall lets established connections go on, so a paused device would keep its
    /// running ones: takes them out of the kernel's table. Says so when that did not work.
    pub(super) fn cut_connections(&self, mac: &str) -> Option<String> {
        let keep = |why: &str| Some(format!("Paused. Connections that are already open may go on: {why}"));
        let mut ips = self.runner.run("ip", &["neigh", "show"]).map(|t| parse_neigh(&t, mac)).unwrap_or_default();
        let leases = self.read("/tmp/dhcp.leases").map(|t| openwrt::parse_leases(&t)).unwrap_or_default();
        ips.extend(leases.iter().filter(|l| l.mac.eq_ignore_ascii_case(mac)).filter_map(|l| l.ip.parse::<IpAddr>().ok()));
        ips.sort();
        ips.dedup();
        if ips.is_empty() {
            return keep("the address of the device is not known.");
        }
        for ip in ips {
            let family = if ip.is_ipv4() { "ipv4" } else { "ipv6" };
            match self.runner.run("conntrack", &["-D", "-f", family, "-s", &ip.to_string()]) {
                Ok(_) => {}
                // it had none: conntrack calls that a failure
                Err(e) if e.contains("0 flow entries") => {}
                Err(e) => return keep(&format!("they could not be ended ({e}). The program conntrack is needed for that.")),
            }
        }
        None
    }

    pub fn docker(&self, name: &str, action: &str) -> Result<(), String> {
        if !valid_container(name) || !["start", "stop", "restart"].contains(&action) {
            return Err("bad container request".into());
        }
        if action != "start" {
            // `name` may be an id: ask Docker what the container is called
            let shown = self.runner.run("docker", &["inspect", "--type", "container", "--format", "{{.Name}}", name])?;
            let called = shown.trim().trim_start_matches('/');
            if openwrt::protection(if called.is_empty() { name } else { called }) == "locked" {
                return Err("The management entry is protected.".into());
            }
        }
        self.runner.run("docker", &[action, name]).map(|_| ())
    }

    pub fn action(&self, name: &str) -> Result<(), String> {
        let r = &self.runner;
        match name {
            "reboot" => r.run("reboot", &[]).map(|_| ()),
            "dns" => r.run("/etc/init.d/dnsmasq", &["restart"]).map(|_| ()),
            "dhcp" => r.run("/etc/init.d/odhcpd", &["restart"]).map(|_| ()),
            "wan" => {
                r.run("ifdown", &["wan"])?;
                r.run("ifup", &["wan"]).map(|_| ())
            }
            "snapshot" => r.run("sysupgrade", &["-b", "/tmp/rustylab-snapshot.tar.gz"]).map(|_| ()),
            _ => Err("unknown action".into()),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_detached_program_runs_on_by_itself() {
        let file = std::env::temp_dir().join(format!("rustylab-detach-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let began = Instant::now();
        SysRunner.detach("sh", &["-c", "sleep 1; : > \"$0\"", file.to_str().unwrap()]).unwrap();
        assert!(began.elapsed() < Duration::from_millis(900));
        while !file.exists() {
            assert!(began.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(20));
        }
        std::fs::remove_file(&file).unwrap();
        assert!(SysRunner.detach("/no/such/program", &[]).is_err());
    }

    #[test]
    fn a_command_is_ended_and_its_answer_limited() {
        let run = |cmd: &str, args: &[&str], ms: u64, max: u64| SysRunner.run_limited(cmd, args, Duration::from_millis(ms), max);
        assert_eq!(run("echo", &["hi"], 5000, 100).unwrap(), "hi\n");
        assert!(run("echo", &["much too long"], 5000, 4).unwrap_err().contains("too long"));
        assert!(run("false", &[], 5000, 100).unwrap_err().contains("exited"));
        assert!(run("/no/such/program", &[], 5000, 100).is_err());
        let began = Instant::now();
        assert!(run("sleep", &["20"], 200, 100).unwrap_err().contains("in time"));
        assert!(began.elapsed() < Duration::from_secs(5));
        // more than a pipe holds, on both sides of the limit
        assert_eq!(run("head", &["-c", "300000", "/dev/zero"], 5000, 400_000).unwrap().len(), 300_000);
    }
}
