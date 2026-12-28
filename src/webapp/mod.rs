//! The window app in a browser. The router agent hands it out (`server/console.rs`) and it asks
//! only that agent, on the same address, so the browser never sees the router's root password.
//!
//! `api` translates between the agent's JSON and the types of `openwrt` and is tested on the
//! computer against a real agent; `worker` and `start` run only in a browser.
//! Plan and state: `docs/WEB-UI.md`.
#[cfg(target_arch = "wasm32")]
pub mod address;
pub mod api;
#[cfg(target_arch = "wasm32")]
pub mod files;
#[cfg(target_arch = "wasm32")]
pub mod start;
#[cfg(target_arch = "wasm32")]
pub mod traffic;
#[cfg(target_arch = "wasm32")]
pub mod worker;
