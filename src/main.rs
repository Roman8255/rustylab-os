//! RustyLab OS.
//!
//! One program, two ways to run it:
//! * window app (default): `cargo run` shows the desktop console (feature `gui`);
//! * router agent: `rustylab-os --serve` serves the same data as a web page from the
//!   router itself. Build it without the window code for small routers:
//!   `cargo build --release --no-default-features`.
mod connect;
mod http;
mod openwrt;
mod server;
mod speedtest;
mod traffic;

#[cfg(feature = "gui")]
include!("gui_main.rs");

#[cfg(not(feature = "gui"))]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--probe") {
        match connect::probe(&args) {
            Ok(text) => println!("{text}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if !server::wants_cli(&args) {
        eprintln!("This build has no window. Run it as the router agent:  rustylab-os --serve [--listen 0.0.0.0:4180] [--password ...]");
        std::process::exit(2);
    }
    server::cli_main(&args);
}
