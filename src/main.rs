//! RustyLab OS.
//!
//! One program, two ways to run it:
//! * window app (default): `cargo run` shows the desktop console (feature `gui`);
//! * router agent: `rustylab-os --serve` serves the same data as a web page from the
//!   router itself. Build it without the window code for small routers:
//!   `cargo build --release --no-default-features`.
//!
//! The window app is also built for the browser (`wasm32`, see `webapp`): the agent hands it out.
// the browser build leaves out what only a computer or a router can do
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

/// Code with threads, sockets, files or programs: not in the browser build.
macro_rules! native {
    ($($item:item)*) => { $(#[cfg(not(target_arch = "wasm32"))] $item)* };
}

// the pages use it; the agent build has no pages
#[cfg(feature = "gui")]
mod agent;
mod clock;
mod connect;
// the pages and the agent read the same file
mod floorplan;
mod openwrt;
mod route;
mod speedtest;
mod traffic;
// also in tests, where it is checked against the agent
#[cfg(any(test, target_arch = "wasm32"))]
mod webapp;
native! {
    mod http;
    mod server;
}

#[cfg(feature = "gui")]
include!("gui_main.rs");

#[cfg(all(target_arch = "wasm32", not(feature = "gui")))]
compile_error!("the browser build is the window app: it needs the feature `gui`");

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
