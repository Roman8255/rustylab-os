<img src="src/logo.svg" width="96" alt="RustyLab OS logo">

# RustyLab OS

**Network tools and an operating console on top of OpenWrt, in one native Rust program.**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/overview-dark.png">
  <img src="https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/overview.png" alt="Overview page: gateway, live internet speed, busiest clients, wireless health">
</picture>

RustyLab OS is two things at once:

- **Network tools** – see who is on the network and how fast the line is running, look at clients, ports, radios and connections in one place, and act on it: pause a client, reconnect the WAN, flush DNS.
- **An OS layer over OpenWrt** – OpenWrt stays the system on the router and keeps doing the routing, firewall and DHCP. RustyLab OS sits on top as one console for the gateway and the home server, containers included. It is not a firmware and does not replace OpenWrt or LuCI.

It is written with [egui](https://github.com/emilk/egui).
The interface speaks English, Slovak, Czech and German.

## Screenshots

All pictures show the made-up sample home or the pretend router. CI draws them again after a change on `main` that can alter them.

| Network clients | Topology |
|---|---|
| ![Network clients](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/clients.png) | ![Topology](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/topology.png) |
| **Live connections** | **Zone matrix** |
| ![Live connections](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/connections.png) | ![Zone matrix](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/policy.png) |
| **Ports and hardware** | **Containers** |
| ![Ports and hardware](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/hardware.png) | ![Containers](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/containers.png) |
| **Traffic inspector** | **Shared storage** |
| ![Traffic inspector](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/traffic.png) | ![Shared storage](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/storage.png) |
| **OpenWrt link, connected to the pretend router** | |
| ![OpenWrt link, connected to the pretend router](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/openwrt.png) | |

## Network tools

- **Overview** – gateway summary, live two-way internet speed chart (upload blue and up, download green and down), busiest clients, wireless health, coverage, top traffic.
- **Network clients** – filter, detail, pause, speed limit; **Bluetooth** devices.
- **Topology & floor plan** – what is connected through what, and where.
- **Hardware & radio** – ports, temperature and load charts, radios per access point.
- **Proxy & routing** – mode, groups, live connections. **Security & policy** – zone matrix, rules, device limits.
- **Traffic inspector** – what is happening on the network: packet list with a display filter, protocol layers and hex, `.pcap` open/save, connections per device, statistics and findings. Live packets come from the router agent (needs `tcpdump` on the router). Design and limits: [docs/TRAFFIC.md](docs/TRAFFIC.md).
- **Speed test** – real internet speed, measured on the router or from this computer (see below).
- **Time machine** – look back at earlier activity.

## The layer over OpenWrt

- **OpenWrt link** – connect to a real router in Settings → *Router connection*, over its standard ubus web interface.
- **Console** – restart the gateway, reconnect WAN, flush DNS, renew DHCP leases, save a settings snapshot.
- **Containers** (start / stop / restart) and **Shared storage** (disks, shares, file browser).
- **Settings** – light / dark theme, language, notifications, tokens.
- **Router agent** – a small program on the router itself with its own web console, see below.

### What is real and what is sample data

The project is young. The app shows only real data. A made-up home for looking around appears when you switch
*Sample data* on (Settings, or `--sample`); pages without real data are grey in the menu.

| Real | Only in the sample home so far |
|---|---|
| Uptime, load, memory, temperature, WAN address (when the router reports them) | Temperature and load charts |
| Network ports: link, negotiated speed, traffic | |
| Wi-Fi radios, their networks and clients with signal (needs `rpcd-mod-iwinfo` and the permission file `deploy/openwrt/rustylab-acl.json`) | |
| WAN speed chart | Speed and traffic of each single client |
| Client list (name, IP, MAC from DHCP) | Topology, floor plan, Bluetooth, time machine |
| Pausing a client (firewall rule) | Speed limits, policy rules, zone matrix, proxy |
| Containers, when Docker runs on the router | Shared storage |
| Restart, WAN reconnect, DNS flush, DHCP renew, snapshot | |
| Traffic inspector (router agent, connection table or a capture file) | |
| Speed test | |

## Other routers (experimental)

Settings → *Router connection* (pick the kind) also reads from routers that are not OpenWrt. Apart from one
Huawei fibre unit none of these has been tried on real hardware yet; a value the router does not send is shown as missing.

| Kind | For | Reads |
|---|---|---|
| UPnP | many home routers with UPnP on | internet IP, traffic counters, connection uptime |
| TP-Link | Archer web login (no HTTPS-only models) | model, internet IP, clients |
| Huawei LTE | HiLink LTE / 5G routers | model, uptime, internet IP, traffic, clients |
| Huawei fibre | HG8245 and similar fibre units (tried on HG8245W5) | model, clients, versions, optical signal, and where the firmware allows uptime, internet IP, traffic |
| SNMP | SNMP v2c enabled | description, uptime, WAN counters, ARP clients |

The same can be tried without the window:

```sh
RUSTYLAB_ROUTER_PASS=... cargo run -- --probe <auto|upnp|tplink|huawei|huawei-ont|snmp> 192.168.1.1
```

## Two ways to run it

| | Where | What you get |
|---|---|---|
| **Window app** | your Mac / Windows / Linux computer | the full desktop console; connects to the router over its ubus interface |
| **Router agent** | on the OpenWrt router itself | a small program (about 1 MB) that reads the router's own data and serves a web console on port 4180 |

Both are the same Rust program. The agent is built without the window code:

```sh
cargo build --profile agent --no-default-features        # small agent for this computer (try-out)
scripts/build-package.sh                                  # OpenWrt packages for all routers -> dist/
scripts/deploy-router.sh root@192.168.1.1 'choose-a-password'   # install the fitting one
```

Building the packages needs Docker and, for the browser console, what `scripts/build-web.sh` needs: the Rust target
`wasm32-unknown-unknown` (`rustup target add`) and `wasm-bindgen` (the script says how to get it). `WEB=no` builds
the agent's packages without it.

The install has two packages of one version:

| Package | What | Download |
|---|---|---|
| `rustylab-agent_…_<architecture>` | the program and its light web page | about 0.8 MB |
| `rustylab-web_…_all.ipk` / `_noarch.apk` | the browser console: the desktop console as WebAssembly (so far only Overview, see `docs/WEB-UI.md`), for every router | about 1.8 MB |

`deploy-router.sh` installs both. A router with little flash keeps the small agent alone with
`RUSTYLAB_WEB=no scripts/deploy-router.sh root@192.168.1.1` (this also removes a console that is there).
The choice is not remembered: give it again at every upgrade, or the console is installed.
When only the static program is copied (`dist/rustylab-os`, no package), the console is taken from `dist/web`
beside it, so build both from the same source (`scripts/build-web.sh dist/web`).
The console depends on the agent of exactly the same version. By hand, upgrade both files in one command; remove both
with `opkg remove rustylab-web rustylab-agent` or `apk del rustylab-web rustylab-agent`, the console alone with
`rustylab-web`. If `opkg` upgrades the agent alone, the new agent switches the old console off and shows the light page
until the console of its version is installed; `apk` refuses such an upgrade.

On the router it is a normal package: settings in `/etc/config/rustylab`, a page in LuCI (Services → RustyLab OS), upgrade
and removal with `opkg` or `apk`. Everything about it: [docs/ROUTER.md](docs/ROUTER.md).

The agent refuses to listen on the network without a password. Every request is checked,
commands only accept validated values, and POSTs must be JSON. The web console is lighter than
the window app (overview, speed test, clients with pause, containers, quick actions).
The agent pings `1.1.1.1`, `8.8.8.8` and `9.9.9.9` about once a minute to show latency, also while nobody is watching.

For live packet capture install `tcpdump` on the router (`apk add tcpdump`; older versions: `opkg install tcpdump`); `--lan` picks the interface (default `br-lan`).
Run `rustylab-os --serve` on a Mac or Linux computer to try it locally (`--listen`, `--password`, `--wan`).

## Run

```sh
cargo run --release                       # asks you to connect a router
cargo run --release -- --sample           # made-up sample home (also a switch in Settings)
cargo run --release -- --openwrt-url http://192.168.1.1 --openwrt-user root --openwrt-pass '…'
cargo run --release -- --screenshot shot.png   # draw ~120 frames, save a PNG, exit
cargo run --release -- --page topology --tab 2 --dark   # open a certain page, tab and theme
```

The app remembers its settings (theme, language, router address and user, notifications, …). On macOS it also
keeps the router's password in the Keychain and connects again at start (Settings → "Remember password" switches
that off); the settings file never holds a password. It is at:
`~/Library/Application Support/RustyLab OS/settings.json` on macOS, `~/.config/rustylab-os/settings.json` on Linux,
`%APPDATA%\RustyLab OS\settings.json` on Windows. Start options win over the file and are not saved.

The router needs `uhttpd-mod-ubus`, `rpcd` and `rpcd-mod-file` (`opkg install uhttpd-mod-ubus rpcd rpcd-mod-file`).
The link uses plain HTTP, so use it on your LAN only.

## Speed test

The speed test is always real, also while the rest of the app shows sample data. It runs only when you
start it, contacts `speed.cloudflare.com` over plain HTTP and uses the full line for about 15 seconds
(on a gigabit line that is well over 1 GB). *Automatic* takes the first of these that works:

1. **On the router, by the RustyLab agent**, when it is installed there.
2. **On the router, with OpenWrt's own programs** (`uclient-fetch`, `ping`). Nothing to install, but less exact on
   very fast lines, and the upload test briefly needs a few MB of the router's memory.
3. **From this computer.** Also used when no router is connected.

OpenWrt does not let the web interface start programs it does not know. Allow the test once (the agent
installer does it for you); the file permits only the exact commands of the test, and reading ports and Wi-Fi for
the *Hardware & radio* page:

```sh
scripts/allow-speed-test.sh root@192.168.1.1
```

On the agent's web console the test runs on the router. In a terminal: `rustylab-os --speed-test`.
`RUSTYLAB_SPEED_URL` points this computer or the agent to another server with the same `__down` / `__up` pages.

## Test

```sh
cargo test                                          # unit + headless drawing tests
docker compose --profile test run --rm test         # the same inside Docker
```

## Try it in Docker (no router needed)

```sh
docker compose up mock-openwrt                      # pretend OpenWrt on :8080  (root / rustylab)
docker compose --profile shot run --rm app-shot     # app in a virtual screen, picture in out/shot.png
```

One command for the router and the window app connected to it (`make openwrt-up`):

```sh
scripts/openwrt-up.sh                               # closing the window removes the router; --keep leaves it
```

To run only the router with the agent inside (`make docker-openwrt`):

```sh
scripts/docker.sh openwrt                           # agent on http://localhost:4180 (password: demo), ubus on :8081 (root / rustylab)
```

OpenWrt boots with its own services, but on Docker's kernel: there is no Wi-Fi and there are no DHCP clients.

A real OpenWrt system image is also wired up (`--profile real`, see `docker-compose.yml`).
It downloads packages, so it needs internet access.

## Scripts

Everything above has a short script in `scripts/` (and a `make` name — run `make help`).

| Script | What it does |
|---|---|
| `scripts/run.sh [options]` | Start the window app |
| `scripts/demo.sh` | Window app + pretend router; the pretend router stops when you close the window |
| `scripts/build.sh [app\|agent\|all]` | Build the window app and/or the small router agent |
| `scripts/build-web.sh [folder]` | Build the window app for the browser → `dist/web`; the agent serves it from `/usr/share/rustylab/web/` (so far only Overview, see `docs/WEB-UI.md`) |
| `scripts/test.sh [--docker]` | All tests (window app and agent), optionally inside Docker |
| `scripts/e2e-capture.sh` | Packet capture with a real `tcpdump` in a Linux container (needs Docker) |
| `scripts/start-agent.sh [listen] [password]` / `stop-agent.sh` | Router agent in the background (default `127.0.0.1:4180`; a network address needs a password) |
| `scripts/start-mock-router.sh [port]` / `stop-mock-router.sh` | Pretend OpenWrt router in the background (root / rustylab) |
| `scripts/status.sh` | What is running (pid files and logs live in `.run/`) |
| `scripts/screenshot.sh [file] [options]` | Save a picture of the window |
| `scripts/screenshots.sh [folder]` | Draw all README pictures (default `shots/readme/`) |
| `scripts/docker.sh test\|shot\|agent\|openwrt\|mock\|real\|down` | Docker shortcuts |
| `scripts/openwrt-up.sh [--keep]` | OpenWrt in Docker and the window app connected to it, in one command |
| `scripts/package-router.sh [target]` | Build the static router binary in Docker → `dist/rustylab-os` |
| `scripts/build-package.sh` | Build the packages for all supported routers with nothing to set: release number counted up, wasm tools installed, Docker Desktop started on a Mac |
| `scripts/package-openwrt.sh [x86_64\|aarch64\|all] [binary]` | Pack the agent and the browser console for OpenWrt → `dist/*.ipk`, `dist/*.apk` (Docker; `WEB=no` without the console, `WEB=folder` with a built one) |
| `scripts/check-package.sh [folder]` | Check contents, owners and modes of these packages (Docker) |
| `scripts/e2e-package.sh [binary] [version…]` | Install, use, upgrade and remove them on real OpenWrt systems (Docker; `WEB=folder` takes a built console) |
| `scripts/bundle-macos.sh` | macOS app `dist/RustyLab OS.app`, signed with `SIGN_IDENTITY` |
| `scripts/deploy-router.sh root@host ['password'] [file]` | Install or upgrade the agent and browser console on an OpenWrt router; settings stay (`RUSTYLAB_WEB=no`: agent alone) |
| `SSID=name scripts/pi-router.sh setup` | Make a Raspberry Pi on a cable a router: cable = internet, built-in Wi-Fi = new network `192.168.1.0/24`; `confirm` keeps it, else the old settings return |
| `scripts/allow-speed-test.sh root@host` | Let the window app run the speed test and read ports and Wi-Fi on an OpenWrt router |
| `scripts/virus-scan.sh [path…]` | Antivirus check with ClamAV (the source tree by default) |
| `scripts/translate.sh [--check]` | Translate texts missing in `lang/` with Claude (`ant auth login` or `ANTHROPIC_API_KEY`, ant CLI: https://platform.claude.com/docs/en/cli-sdks-libraries/cli/quickstart); `--check` only lists them |
| `scripts/clean.sh` | Stop everything and remove build output |

## Checks and releases

Every pull request and every change on `main` runs in GitHub Actions: tests of the window app on Linux,
macOS and Windows, tests and build of the router agent, clippy, shellcheck and actionlint, the browser build and the OpenWrt packages
on real OpenWrt systems, `cargo deny`
(vulnerable or wrongly licensed dependencies), a secret scan (gitleaks) and an antivirus scan (ClamAV).
A new push to a pull request cancels the run of the older one. Release builds of the window app and saving the
build caches happen only on `main`.

A change on `main` to the program or the drawing also draws the README pictures (`screenshots.yml`) and replaces
the branch `screenshots`, which holds nothing else.

A tag `vX.Y.Z` (the same version as in `Cargo.toml`) builds the release: the window app for Linux, macOS and
Windows and the router agent for x86-64 and ARM64, as a static program and as OpenWrt packages, the browser console package, all scanned with ClamAV, with `SHA256SUMS` and a
build provenance attestation. With the repository secret `VT_API_KEY` the files also go to VirusTotal and
the report links are added to the release notes. *Actions → Release → Run workflow* builds and scans
everything without publishing.

Texts missing in `lang/` are translated by the *Translations* workflow: after a change on `main`, or by hand on
any branch (*Actions → Translations → Run workflow*). It opens a pull request with the new lines for a person to
check. It needs the repository secret `ANTHROPIC_API_KEY` and the setting *Actions → General → Allow GitHub
Actions to create and approve pull requests*. Fixed labels in the code are found automatically; a text that
comes from a table or a variable has to be in one language file first.

```sh
sha256sum -c SHA256SUMS --ignore-missing
gh attestation verify <file> --repo Roman8255/rustylab-os
```

## Contributing

Pull requests are welcome, see `CONTRIBUTING.md`. Only the maintainer merges into `main`.

## License

MIT, see `LICENSE`. Security notes: `SECURITY.md`. Contributor / AI-assistant notes: `CLAUDE.md`.
