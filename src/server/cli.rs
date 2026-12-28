//! Command line of the agent.

use super::{safety, start, Host, SysRunner};
use crate::openwrt;
use crate::speedtest;
use crate::traffic::capture;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub fn wants_cli(args: &[String]) -> bool {
    args.iter().any(|a| a == "--serve" || a == "--mock-openwrt" || a == "--speed-test" || a == "--guard")
}

/// The password: `--password-file` before `--password` before the environment. A file that was
/// asked for has to hold one. Falling back to "no password" would hide the mistake.
fn password(args: &[String], env: Option<String>) -> Result<String, String> {
    let value = |name: &str| args.iter().position(|a| a == name).map(|i| args.get(i + 1).cloned());
    match value("--password-file") {
        Some(Some(path)) => read_password(Path::new(&path)),
        Some(None) => Err("--password-file needs the name of a file".into()),
        None => Ok(value("--password").flatten().or(env).unwrap_or_default()),
    }
}

/// One line of text; the line end is not part of the password.
fn read_password(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read the password file {}: {e}", path.display()))?;
    let line = text.strip_suffix('\n').unwrap_or(&text);
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.trim().is_empty() {
        return Err(format!("the password file {} is empty", path.display()));
    }
    if line.chars().any(char::is_control) {
        return Err(format!("the password file {} must hold one line of text", path.display()));
    }
    Ok(line.to_string())
}

pub fn cli_main(args: &[String]) {
    if let Some(i) = args.iter().position(|a| a == "--speed-test") {
        std::process::exit(speedtest::cli(args.get(i + 1).map(|s| s.as_str())));
    }
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    if args.iter().any(|a| a == "--guard") {
        let root = PathBuf::from(flag("--root").unwrap_or_else(|| "/".into()));
        let host = Host { root, wan: String::new(), lan: String::new(), capture: Arc::new(capture::Tcpdump::default()), runner: Box::new(SysRunner) };
        if let Err(e) = safety::guard(&host, Duration::from_secs(1)) {
            super::host::log_line(&format!("guard: {e}"));
            std::process::exit(1);
        }
        return;
    }
    if let Some(port) = flag("--mock-openwrt").or_else(|| args.iter().any(|a| a == "--mock-openwrt").then(|| "8080".to_string())) {
        let addr = openwrt::serve_mock(&format!("0.0.0.0:{port}")).expect("cannot start the stand-in router");
        println!("stand-in OpenWrt router listening on {addr} (user {}, password {})", openwrt::MOCK_USER, openwrt::MOCK_PASS);
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }
    let listen = flag("--listen").or_else(|| std::env::var("RUSTYLAB_LISTEN").ok()).unwrap_or_else(|| "127.0.0.1:4180".into());
    let password = password(args, std::env::var("RUSTYLAB_PASSWORD").ok()).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1)
    });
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::testkit::host;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// Writes a password file and reads it through the command line.
    fn from_file(tag: &str, text: &str) -> Result<String, String> {
        let path = std::env::temp_dir().join(format!("rustylab-pw-{}-{tag}", std::process::id()));
        std::fs::write(&path, text).unwrap();
        let got = password(&args(&["--serve", "--password", "other", "--password-file", path.to_str().unwrap()]), Some("env".into()));
        std::fs::remove_file(&path).unwrap();
        got
    }

    #[test]
    fn the_password_comes_from_the_file_first() {
        assert_eq!(from_file("plain", "long pass 'word\"\\$x").unwrap(), "long pass 'word\"\\$x");
        assert_eq!(from_file("unix", "secret\n").unwrap(), "secret");
        assert_eq!(from_file("dos", "secret\r\n").unwrap(), "secret");
        assert_eq!(password(&args(&["--password", "arg"]), Some("env".into())).unwrap(), "arg");
        assert_eq!(password(&args(&["--serve"]), Some("env".into())).unwrap(), "env");
        assert_eq!(password(&args(&["--serve"]), None).unwrap(), "");
    }

    #[test]
    fn a_missing_or_empty_password_file_never_means_no_password() {
        for (tag, text) in [("none", ""), ("line", "\n"), ("blank", "  \r\n")] {
            assert!(from_file(tag, text).unwrap_err().contains("empty"), "{tag}");
        }
        assert!(from_file("two", "one\ntwo\n").unwrap_err().contains("one line"));
        // the other sources are not used instead
        assert!(password(&args(&["--password-file", "/no/such/file", "--password", "x"]), Some("env".into())).unwrap_err().contains("cannot read"));
        assert!(password(&args(&["--serve", "--password-file"]), Some("env".into())).is_err());
        // and without any password the network stays closed
        let none = password(&args(&["--serve"]), None).unwrap();
        assert!(start(host("cli", Box::new(SysRunner), Default::default()), none, "0.0.0.0:0").err().unwrap().contains("password"));
    }
}
