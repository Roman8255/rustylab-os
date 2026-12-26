//! What the agent reads from the machine it runs on and what it may change there.

use crate::openwrt;
use crate::traffic::capture;
use serde_json::{json, Value};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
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
}

pub struct SysRunner;

impl Runner for SysRunner {
    fn run(&self, cmd: &str, args: &[&str]) -> Result<String, String> {
        self.run_limited(cmd, args, RUN_TIME, RUN_BYTES)
    }

    fn run_limited(&self, cmd: &str, args: &[&str], time: Duration, max: u64) -> Result<String, String> {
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
        if status.success() {
            let text = out.recv_timeout(grace).unwrap_or_default();
            if text.len() as u64 > max {
                return Err(format!("the answer of {cmd} is too long"));
            }
            Ok(String::from_utf8_lossy(&text).into_owned())
        } else {
            let err = String::from_utf8_lossy(&err.recv_timeout(grace).unwrap_or_default()).trim().to_string();
            Err(if err.is_empty() { format!("{cmd} exited with {status}") } else { err })
        }
    }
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
    // without a thread the answer is empty, which the caller sees as such
    let _ = std::thread::Builder::new().spawn(read);
    receive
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

pub fn parse_uptime(text: &str) -> u64 {
    text.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0) as u64
}

pub fn parse_loadavg(text: &str) -> f32 {
    text.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0.0)
}

/// (total, available) in bytes.
pub fn parse_meminfo(text: &str) -> (u64, u64) {
    let get = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|r| r.split_whitespace().next())
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0)
            * 1024
    };
    let total = get("MemTotal:");
    let avail = match get("MemAvailable:") {
        0 => get("MemFree:"),
        a => a,
    };
    (total, avail)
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
    pub(super) fn read_bounded(&self, path: &str, max: u64) -> String {
        let mut buf = Vec::new();
        if let Ok(f) = std::fs::File::open(self.root.join(path.trim_start_matches('/'))) {
            let _ = f.take(max).read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    pub(super) fn counters(&self) -> Option<(u64, u64)> {
        parse_net_dev(&self.read("/proc/net/dev")?, &self.wan)
    }

    pub fn set_paused(&self, mac: &str, pause: bool) -> Result<(), String> {
        if !valid_mac(mac) {
            return Err("bad MAC address".into());
        }
        let sec = openwrt::pause_section(mac);
        let r = &self.runner;
        let _ = r.run("uci", &["-q", "delete", &format!("firewall.{sec}")]);
        if pause {
            let p = |k: &str| format!("firewall.{sec}.{k}");
            r.run("uci", &["set", &format!("firewall.{sec}=rule")])?;
            for (k, v) in [("name", sec.as_str()), ("src", "lan"), ("dest", "wan"), ("target", "REJECT")] {
                r.run("uci", &["set", &format!("{}={v}", p(k))])?;
            }
            r.run("uci", &["set", &format!("{}={}", p("src_mac"), mac.to_uppercase())])?;
        }
        r.run("uci", &["commit", "firewall"])?;
        r.run("/etc/init.d/firewall", &["reload"]).map(|_| ())
    }

    pub fn docker(&self, name: &str, action: &str) -> Result<(), String> {
        if !valid_container(name) || !["start", "stop", "restart"].contains(&action) {
            return Err("bad container request".into());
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
