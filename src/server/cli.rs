//! Command line of the agent.

use super::{start, Host, SysRunner};
use crate::openwrt;
use crate::speedtest;
use crate::traffic::capture;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub fn wants_cli(args: &[String]) -> bool {
    args.iter().any(|a| a == "--serve" || a == "--mock-openwrt" || a == "--speed-test")
}

pub fn cli_main(args: &[String]) {
    if let Some(i) = args.iter().position(|a| a == "--speed-test") {
        std::process::exit(speedtest::cli(args.get(i + 1).map(|s| s.as_str())));
    }
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    if let Some(port) = flag("--mock-openwrt").or_else(|| args.iter().any(|a| a == "--mock-openwrt").then(|| "8080".to_string())) {
        let addr = openwrt::serve_mock(&format!("0.0.0.0:{port}")).expect("cannot start the stand-in router");
        println!("stand-in OpenWrt router listening on {addr} (user {}, password {})", openwrt::MOCK_USER, openwrt::MOCK_PASS);
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }
    let listen = flag("--listen").or_else(|| std::env::var("RUSTYLAB_LISTEN").ok()).unwrap_or_else(|| "127.0.0.1:4180".into());
    let password = flag("--password").or_else(|| std::env::var("RUSTYLAB_PASSWORD").ok()).unwrap_or_default();
    let wan = flag("--wan").or_else(|| std::env::var("RUSTYLAB_WAN").ok()).unwrap_or_else(|| "eth0".into());
    let lan = flag("--lan").or_else(|| std::env::var("RUSTYLAB_LAN").ok()).unwrap_or_else(|| "br-lan".into());
    let root = PathBuf::from(flag("--root").unwrap_or_else(|| "/".into()));
    let capture = Arc::new(capture::Tcpdump::default());
    match start(Host { root, wan, lan, capture, runner: Box::new(SysRunner) }, password, &listen) {
        Ok((addr, _)) => {
            println!("RustyLab OS agent: open http://{addr}/  (Ctrl+C to stop)");
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
