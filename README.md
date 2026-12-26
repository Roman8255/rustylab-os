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

It is written with [egui](https://github.com/emilk/egui); all code, drawings, colours and sample data here are original.
The interface speaks English, Slovak, Czech and German.

## Screenshots

All pictures show the made-up sample home. CI draws them again after every change on `main`.

| Network clients | Topology |
|---|---|
| ![Network clients](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/clients.png) | ![Topology](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/topology.png) |
| **Live connections** | **Zone matrix** |
| ![Live connections](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/connections.png) | ![Zone matrix](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/policy.png) |
| **Ports and hardware** | **Containers** |
| ![Ports and hardware](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/hardware.png) | ![Containers](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/containers.png) |
| **Shared storage** | **OpenWrt link, connected to the pretend router** |
| ![Shared storage](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/storage.png) | ![OpenWrt link, connected to the pretend router](https://raw.githubusercontent.com/Roman8255/rustylab-os/screenshots/openwrt.png) |

## Network tools

- **Overview** – gateway summary, live two-way internet speed chart (upload blue and up, download green and down), busiest clients, wireless health, coverage, top traffic.
- **Network clients** – filter, detail, pause, speed limit; **Bluetooth** devices.
- **Topology & floor plan** – what is connected through what, and where.
- **Hardware & radio** – ports, temperature and load charts, radios per access point.
- **Proxy & routing** – mode, groups, live connections. **Security & policy** – zone matrix, rules, device limits.
- **Speed test** and **Time machine** (look back at earlier activity).

## The layer over OpenWrt

- **OpenWrt link** – connect to a real router in Settings → OpenWrt router, over its standard ubus web interface.
- **Console** – restart the gateway, reconnect WAN, flush DNS, renew DHCP leases, save a settings snapshot.
- **Containers** (start / stop / restart) and **Shared storage** (disks, shares, file browser).
- **Settings** – light / dark theme, language, notifications, tokens.
- **Router agent** – a small program on the router itself with its own web console, see below.

### What is real and what is sample data

The project is young. Without a router everything is sample data. With one connected in the window app:

| From / on the router | Still sample data |
|---|---|
| Uptime, load, memory, temperature, WAN address (when the router reports them) | Ports, hardware details, radios |
| WAN speed chart | Speed, signal and traffic of each single client |
| Client list (name, IP, MAC from DHCP) | Topology, floor plan, Bluetooth, time machine |
| Pausing a client (firewall rule) | Speed limits, policy rules, zone matrix, proxy |
| Containers, when Docker runs on the router | Shared storage |
| Restart, WAN reconnect, DNS flush, DHCP renew, snapshot | Speed test (a demonstration, it measures nothing yet) |

## Two ways to run it

| | Where | What you get |
|---|---|---|
| **Window app** | your Mac / Windows / Linux computer | the full desktop console; connects to the router over its ubus interface |
| **Router agent** | on the OpenWrt router itself | a small program (about 1 MB) that reads the router's own data and serves a web console on port 4180 |

Both are the same Rust program. The agent is built without the window code:

```sh
cargo build --profile agent --no-default-features        # small agent for this computer (try-out)
docker build -f docker/router.Dockerfile -o dist .        # static agent for an x86-64 router -> dist/rustylab-os
./deploy/openwrt/install.sh root@192.168.1.1 dist/rustylab-os 'choose-a-password'
```

The agent refuses to listen on the network without a password. Every request is checked,
commands only accept validated values, and POSTs must be JSON. The web console is lighter than
the window app (overview, clients with pause, containers, quick actions).
Run `rustylab-os --serve` on a Mac or Linux computer to try it locally (`--listen`, `--password`, `--wan`).

## Run

```sh
cargo run --release                       # sample data
cargo run --release -- --openwrt-url http://192.168.1.1 --openwrt-user root --openwrt-pass '…'
cargo run --release -- --screenshot shot.png   # draw ~120 frames, save a PNG, exit
cargo run --release -- --page topology --tab 2 --dark   # open a certain page, tab and theme
```

The router needs `uhttpd-mod-ubus`, `rpcd` and `rpcd-mod-file` (`opkg install uhttpd-mod-ubus rpcd rpcd-mod-file`).
The link uses plain HTTP, so use it on your LAN only.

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

A real OpenWrt system image is also wired up (`--profile real`, see `docker-compose.yml`).
It downloads packages, so it needs internet access.

## Scripts

Everything above has a short script in `scripts/` (and a `make` name — run `make help`).

| Script | What it does |
|---|---|
| `scripts/run.sh [options]` | Start the window app |
| `scripts/demo.sh` | Window app + pretend router; the pretend router stops when you close the window |
| `scripts/build.sh [app\|agent\|all]` | Build the window app and/or the small router agent |
| `scripts/test.sh [--docker]` | All tests (window app and agent), optionally inside Docker |
| `scripts/start-agent.sh [listen] [password]` / `stop-agent.sh` | Router agent in the background (default `127.0.0.1:4180`; a network address needs a password) |
| `scripts/start-mock-router.sh [port]` / `stop-mock-router.sh` | Pretend OpenWrt router in the background (root / rustylab) |
| `scripts/status.sh` | What is running (pid files and logs live in `.run/`) |
| `scripts/screenshot.sh [file] [options]` | Save a picture of the window |
| `scripts/screenshots.sh [folder]` | Draw all README pictures (default `shots/readme/`) |
| `scripts/docker.sh test\|shot\|agent\|mock\|real\|down` | Docker shortcuts |
| `scripts/package-router.sh [target]` | Build the static router binary in Docker → `dist/rustylab-os` |
| `scripts/deploy-router.sh root@host 'password'` | Copy the agent to an OpenWrt router and start it |
| `scripts/virus-scan.sh [path…]` | Antivirus check with ClamAV (the source tree by default) |
| `scripts/clean.sh` | Stop everything and remove build output |

## Checks and releases

Every pull request and every change on `main` runs in GitHub Actions: tests of the window app on Linux,
macOS and Windows, tests and build of the router agent, clippy, shellcheck and actionlint, `cargo deny`
(vulnerable or wrongly licensed dependencies), a secret scan (gitleaks) and an antivirus scan (ClamAV).

Every change on `main` also draws the README pictures (`screenshots.yml`) and replaces the branch `screenshots`,
which holds nothing else.

A tag `vX.Y.Z` (the same version as in `Cargo.toml`) builds the release: the window app for Linux, macOS and
Windows and the static router agent for x86-64 and ARM64, scanned with ClamAV, with `SHA256SUMS` and a
build provenance attestation. With the repository secret `VT_API_KEY` the files also go to VirusTotal and
the report links are added to the release notes. *Actions → Release → Run workflow* builds and scans
everything without publishing.

```sh
sha256sum -c SHA256SUMS --ignore-missing
gh attestation verify <file> --repo Roman8255/rustylab-os
```

## Contributing

Pull requests are welcome, see `CONTRIBUTING.md`. Only the maintainer merges into `main`.

## License

MIT, see `LICENSE`. Security notes: `SECURITY.md`. Contributor / AI-assistant notes: `CLAUDE.md`.
