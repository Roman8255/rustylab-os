<img src="src/logo.svg" width="96" alt="RustyLab OS logo">

# RustyLab OS

A native desktop console for a home gateway and home server, written in Rust with
[egui](https://github.com/emilk/egui). It is a from-scratch rewrite: all code, drawings,
colours and sample data here are original.

## What it does

- **Overview** – gateway summary, live two-way internet speed chart (upload blue and up, download green and down), busiest clients, wireless health, coverage, top traffic.
- **Topology & floor plan**, **Network clients** (filter, detail, pause, speed limit), **Bluetooth**.
- **Traffic inspector** – what is happening on the network: packet list with a display filter, protocol layers and hex, `.pcap` open/save, connections per device, statistics. Live packets come from the router agent (needs `tcpdump` on the router). Design and limits: [docs/TRAFFIC.md](docs/TRAFFIC.md).
- **Hardware & radio** – ports, temperature and load charts, radios per access point.
- **Time machine**, **Proxy & routing** (mode, groups, live connections), **Security & policy** (zone matrix, rules, device limits).
- **Speed test** – real internet speed, measured on the router or from this computer (see below).
- **Containers** (start / stop / restart), **Shared storage** (disks, shares, file browser), **Console** quick actions, **Settings** (light / dark theme, notifications, tokens).
- **OpenWrt link** – connect to a real OpenWrt router (Settings → OpenWrt router). Uptime, load, memory, DHCP clients and the WAN speed chart then come from the router. Everything else stays sample data.

## Other routers (experimental)

Settings → *Router connection* (pick the kind) also reads from routers that are not OpenWrt. None of these has been
tried on real hardware yet; a value the router does not send is shown as missing.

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
docker build -f docker/router.Dockerfile -o dist .        # static agent for an x86-64 router -> dist/rustylab-os
./deploy/openwrt/install.sh root@192.168.1.1 dist/rustylab-os 'choose-a-password'
```

The agent refuses to listen on the network without a password. Every request is checked,
commands only accept validated values, and POSTs must be JSON. The web console is lighter than
the window app (overview, speed test, clients with pause, containers, quick actions).
For live packet capture install `tcpdump` on the router (`opkg install tcpdump`); `--lan` picks the interface (default `br-lan`).
Run `rustylab-os --serve` on a Mac or Linux computer to try it locally (`--listen`, `--password`, `--wan`).

## Run

```sh
cargo run --release                       # asks you to connect a router
cargo run --release -- --sample           # made-up sample home (also a switch in Settings)
cargo run --release -- --openwrt-url http://192.168.1.1 --openwrt-user root --openwrt-pass '…'
cargo run --release -- --screenshot shot.png   # draw ~120 frames, save a PNG, exit
```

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
installer does it for you); the file permits only the exact commands of the test:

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
| `scripts/docker.sh test\|shot\|agent\|mock\|real\|down` | Docker shortcuts |
| `scripts/package-router.sh [target]` | Build the static router binary in Docker → `dist/rustylab-os` |
| `scripts/deploy-router.sh root@host 'password'` | Copy the agent to an OpenWrt router and start it |
| `scripts/allow-speed-test.sh root@host` | Let the window app run the speed test on an OpenWrt router |
| `scripts/virus-scan.sh [path…]` | Antivirus check with ClamAV (the source tree by default) |
| `scripts/translate.sh [--check]` | Translate texts missing in `lang/` with Claude (`ant auth login` or `ANTHROPIC_API_KEY`, ant CLI: https://platform.claude.com/docs/en/cli-sdks-libraries/cli/quickstart); `--check` only lists them |
| `scripts/clean.sh` | Stop everything and remove build output |

## Checks and releases

Every pull request and every change on `main` runs in GitHub Actions: tests of the window app on Linux,
macOS and Windows, tests and build of the router agent, clippy, shellcheck and actionlint, `cargo deny`
(vulnerable or wrongly licensed dependencies), a secret scan (gitleaks) and an antivirus scan (ClamAV).

A tag `vX.Y.Z` (the same version as in `Cargo.toml`) builds the release: the window app for Linux, macOS and
Windows and the static router agent for x86-64 and ARM64, scanned with ClamAV, with `SHA256SUMS` and a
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
