# RustyLab OS

Native console for a home gateway and home server, written in Rust. One program, two ways to run it:

- **Window app** (default feature `gui`): egui/eframe desktop console. Talks to an OpenWrt router over its ubus JSON-RPC web interface, or shows sample data.
- **Router agent** (`--serve`, built with `--no-default-features`): small program that runs *on* the router, reads its own system files and serves a web console plus a JSON API on port 4180.

The window app shows only real data from a connected router. The made-up sample home (`src/sim.rs`) appears only when switched on (Settings → General, or `--sample`); never show it otherwise. The speed test is always a real measurement, also with sample data on.

## Layout

| Path | What |
|---|---|
| `src/main.rs` | Entry point. Declares `openwrt`, `server` and `speedtest` (always built) and pulls in `gui_main.rs` when feature `gui` is on. |
| `src/gui_main.rs` | The window app: app state, shell (top bar, rail), `--screenshot` option, tests that draw every page. Included with `include!`, so `crate::` paths work. |
| `src/pages/*.rs` | One file per page (overview, clients, hardware, topology, traffic, timeline, proxy, policy, speed, docker, drive, console, settings). |
| `src/server/api/setup.rs`, `src/pages/settings_setup.rs` | Easy setup (router / access point / bridge, DHCP, Wi-Fi). All files go into one `safety::apply_within`; no password ever leaves the agent. |
| `src/pages/messages.rs` | Translates finished sentences from `openwrt.rs` and `connect/` (errors, command names) at the place of drawing. A new error text there needs a line in `TEMPLATES` and in all `lang/` files. |
| `src/widgets.rs`, `widgets_controls.rs`, `icons.rs`, `theme.rs` | Shared widgets (fields, dialogs, tables in `widgets_controls.rs`), painted icons and device glyphs, light/dark palettes. |
| `src/settings.rs` | What the window app remembers between starts (JSON in the user's config folder). Only what the user changed, never passwords; start options and `RUSTYLAB_*` are not saved. A new setting goes into `values` and `apply`. |
| `src/keychain.rs` | The router password in the macOS Keychain and reconnecting at start. Tests use a stand-in, never the real Keychain. |
| `src/watch.rs` | Compares readings of the connected router for the notifications. |
| `src/sim.rs` | Sample data. Curves are pure functions of time (`T0` keeps "seconds ago" positive). |
| `src/openwrt.rs` | ubus client, background worker, commands, and the stand-in router (`--mock-openwrt`) used by tests and Docker. No window code. |
| `src/connect/*.rs` | Read-only connectors for other routers (UPnP, TP-Link, Huawei, SNMP), one file each behind `Connector`. No window code. |
| `src/server/*.rs`, `src/server/api/*.rs` | Router agent: HTTP server, Linux file parsers and commands (`host.rs`), status, traffic; `api/` holds one file per further group of requests. No window code. |
| `src/web/*` | The agent's web page, built into the program (`src/server/web.rs`). Plain scripts without a build step; each page calls `page()` from `core.js`. |
| `src/webapp/*` | The window app in a browser (WebAssembly): start, the `Worker` that asks the agent, capture link, file upload and download, its small HTML page. Served by `src/server/console.rs` from `/usr/share/rustylab/web/`; without those files the light page of `src/web` stays at `/` (always at `/light`). Code that cannot run in a browser goes into `native! { }`; time comes from `clock::Instant`. Plan: `docs/WEB-UI.md`. |
| `src/traffic/*.rs` | Traffic inspector core: pcap, dissectors, flows, filter, capture, agent client, sample traffic. No window code; no unchecked indexing on packet bytes (router build aborts on panic). Design: `docs/TRAFFIC.md`. |
| `src/http.rs` | HTTP client used by everything that talks to a router, the agent or the test server (on top of `ureq`). It ignores proxies from the environment. No window code. |
| `src/speedtest.rs` | Internet speed test used by the window app and the agent. On an OpenWrt router `openwrt::Client::speed_test` runs it; `deploy/openwrt/rustylab-acl.json` must list exactly the commands it starts. No window code. |
| `src/search.rs` | Command palette (Cmd/Ctrl+K). |
| `src/i18n.rs`, `lang/*.txt` | Translations, one file per language. |
| `docker/`, `Dockerfile`, `docker-compose.yml`, `deploy/openwrt/` | Docker test setup, router build, OpenWrt init script and installer. |

## Commands

```sh
cargo run                                   # window app
cargo test                                  # all tests (window + agent code)
cargo test --no-default-features --target-dir target-agent    # agent-only build and tests
cargo build --profile agent --no-default-features --target-dir target-agent   # small router binary
scripts/build-web.sh                        # window app for the browser -> dist/web
cargo run -- --screenshot shots/now.png     # draw ~120 frames, save PNG, exit
cargo run -- --page topology --tab 2 --dark # start on a page (Module name), tab (from 1), theme
scripts/screenshots.sh                      # all README pictures; CI pushes them to branch `screenshots`
cargo run -- --mock-openwrt 8080            # pretend router (user root, password rustylab)
```

Shortcuts for all of this live in `scripts/` (shared helpers in `scripts/common.sh`) and in the `Makefile` (`make help`). Background programs keep pid files and logs in `.run/`. Keep scripts POSIX `sh`; a new task gets a script plus a Makefile line plus a README row.

Use a separate `--target-dir` for the agent build: both builds write `rustylab-os`, and the default one must stay the window app.

## Rules for changes

- UI text is English in the code; the English text is the translation key. Wrap new labels through `rt()` / `i18n::tr()`; for text with values use `i18n::trf("... {} ...", &[..])`. Add every new text to **all** files in `lang/` — the `i18n` tests fail if a language is missing one or a placeholder count differs. `scripts/translate.sh` (and the Translations workflow) fills in what is missing: a text that is not a plain literal in `rt`/`tr`/`trf`/… must be in one language file first.
- Text from outside (device, container and router names) is drawn with `raw()`, never `rt()`, which would translate a device called "Console".
- Upload is blue and goes up, download is green and goes down, on every speed chart. One 2 px bar per sample, newest on the right. Never show a missing measurement as a real zero.
- Keep the look: tokens live in `theme.rs` (porcelain light, graphite dark). The bundled fonts have no arrow glyphs — use `rl()` for `↑`/`↓`.
- Anything that changes the router goes through `openwrt::Cmd` (window app) or `server::Host` (agent). Values are validated (`valid_mac`, `valid_container`), programs start without a shell, nothing from DHCP names or the network is ever put into HTML as markup (the page uses `textContent`).
- In the browser (`State::web`) offer nothing the agent cannot do and no password field.
- The agent must not listen on the network without a password. Keep it that way.
- No window types (`egui`, `eframe`) in `openwrt.rs`, `server/` or `speedtest.rs`: the agent build has to work without them.
- Tests never use the internet: `speedtest::testing::server` stands in for the test server.
- Sample data only: no real names, addresses or brands. Addresses come from documentation ranges.
- Every setting and feature can be found with the search (Cmd/Ctrl+K): a section in `settings_net::SECTIONS` is listed by itself, give it its words in `search::SECTION_WORDS`; anything else gets an entry in `search.rs`. What changes the router is off until someone turns it on.
- Add a test for new behaviour. Pages must keep drawing without panics (`every_page_draws`).
