# Plan: the desktop console in the browser

Status: **stage 1 is done (Overview), the rest is a proposal.**

Goal: open `http://router:4180/` and get the same pages as the window app, drawn by the same
`src/pages/*.rs`, compiled to WebAssembly and served by the router agent.

## What we knew before stage 1

- `cargo check --target wasm32-unknown-unknown` stops with three errors, all from the native window
  launch in `gui_main.rs` (`NativeOptions`, `run_native`, `icon_data`). These are name errors, so the
  compiler may still report more once they are gone.
- Code that compiles can still fail in a browser: `std::thread::spawn` and `std::time::Instant::now()`
  do not work there. Both are used by the app shell, `openwrt::Worker`, `traffic/remote.rs` and the
  speed test.
- The agent sends `Content-Security-Policy: script-src 'self'`, which blocks WebAssembly, and `Cache-Control: no-store`, which would download the whole console on every visit.

## Design

```
browser: pages/*.rs (wasm)  --fetch, same origin-->  agent :4180  -->  router files and programs
```

- The browser talks only to the agent. No router root password in the browser; the console password
  (HTTP Basic) stays as it is.
- The browser gets its own `Worker` with the same shape (`rx` + `send(Cmd)`), so pages barely change.
  `traffic/remote.rs` gets the same treatment.
- `Cmd` maps to the existing `/api/pause`, `/api/docker`, `/api/action`, `/api/speedtest`.
  `Cmd::Exec` is **not** exposed as generic remote execution; its uses translate to the named actions
  `dns`, `dhcp` and `snapshot`.
- The current HTML page stays as the light version and as the fallback when the wasm files are not
  installed. Small routers keep the small agent.
- The wasm files are installed next to the agent (`/usr/share/rustylab/web/`), not embedded, and only a
  fixed list of names is served. Agent tests then need no wasm build.

## Stages

### 1. Proof: Overview with live data
- Web entry point (`eframe::WebRunner`); leave `server`, `connect`, native speed test, `--screenshot`
  and environment/argument start-up out of the web build.
- A clock that works in the browser.
- `GET /api/snapshot` in the agent: what `openwrt::Snapshot` needs and `/api/status` lacks (release,
  raw byte counters, LAN IPv6 prefixes, offload). (`release` was in `/api/status` already.)
- Serve the files: routes, `application/wasm`, new CSP (`script-src 'self' 'wasm-unsafe-eval'`),
  caching with a version tag, a write timeout that suits a large file.

**Done when** Overview shows the Pi's real values in a browser, and the raw and compressed size are
written down here. **Stop and decide** whether size and speed are acceptable.

#### Result

Built with `scripts/build-web.sh` (profile `web`, `opt-level = "s"`, without `wasm-opt`):

| File | Raw | gzip -9 (what is stored and sent) |
|---|---|---|
| `app.wasm` | 4 533 856 bytes | 1 825 855 bytes |
| `app.js` | 77 849 bytes | 12 040 bytes |

- With `opt-level = "z"` `app.wasm` would have 4 043 149 bytes, 1 644 099 compressed (10 % less). Its drawing
  speed was not compared, so `s` stays.
- All pages are compiled in although only Overview can be opened, so later stages should add little.
- The files take about 1.8 MB of storage on the router. The agent itself did not grow noticeably.
- Files are stored as gzip, not Brotli: browsers accept Brotli only over HTTPS and on localhost.
- The address carries a version made from the content, so a browser downloads the console once.
- The agent sends the time of each reading (`taken_ms`) and speeds are made from it. With the time of
  arrival a late frame or a slow network showed 15 Mbps of a steady 8.
- Checked in a browser against `rustylab-os --serve --root` with a password and made-up system files:
  values, chart, theme, search, stopping a container, losing and regaining the agent, the way to `/light`
  on a phone, the cache. **Not yet checked on the Pi**: its real values, the loading time over its
  network and how smoothly it draws in a visible window are still open.
- Search finds only Overview, the theme and the pause of live data, no devices yet.
- `/api/snapshot` leaves out ports, Wi-Fi and connection counts; Overview does not show them. Hardware
  and Topology will need them in stage 2.
- The browser console cannot be read by a screen reader, being one drawn picture; the light page can.

### 2. All other pages and actions
Clients, Policy, Docker, Console, Topology, Hardware, Timeline, Speed (run by the agent), Settings,
search. Settings are kept in the browser.

**Done when** every page draws from live data and pause, container and quick actions work.

### 3. Traffic
Live capture and connections over the existing `/api/traffic/*`; opening and saving `.pcap` becomes
file upload and download.

**Done when** a capture started in the browser shows packets and can be saved.

### 4. Packaging
`docker/router.Dockerfile`, `scripts/`, `Makefile`, `install.sh`, README, release workflow, a wasm
check in CI, tests for the new routes (including 401 without password).

**Done when** `scripts/deploy-router.sh` installs the full web console on a clean router.

## What differs in the browser

| Window app | Browser |
|---|---|
| Connect to other routers (UPnP, TP-Link, Huawei, SNMP) | Not available, the console belongs to this router |
| Speed test from this computer | Only the router's test |
| Open and save capture files by path | Upload and download |
| Window at least 980 px wide | Phones keep the light page |

## Not covered

Internet access and the WAN interface of a single-port Pi are router configuration. If `eth0` is the
LAN port there, the "internet throughput" shown now is really LAN traffic.
