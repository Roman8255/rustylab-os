<img src="src/logo.svg" width="96" alt="RustyLab OS logo">

# RustyLab OS

A native desktop console for a home gateway and home server, written in Rust with
[egui](https://github.com/emilk/egui). It is a from-scratch rewrite: all code, drawings,
colours and sample data here are original.

## What it does

- **Overview** – gateway summary, live two-way internet speed chart (upload blue and up, download green and down), busiest clients, wireless health, coverage, top traffic.
- **Topology & floor plan**, **Network clients** (filter, detail, pause, speed limit), **Bluetooth**.
- **Hardware & radio** – ports, temperature and load charts, radios per access point.
- **Time machine**, **Proxy & routing** (mode, groups, live connections), **Security & policy** (zone matrix, rules, device limits).
- **Speed test**, **Containers** (start / stop / restart), **Shared storage** (disks, shares, file browser), **Console** quick actions, **Settings** (light / dark theme, notifications, tokens).
- **OpenWrt link** – connect to a real OpenWrt router (Settings → OpenWrt router). Uptime, load, memory, DHCP clients and the WAN speed chart then come from the router. Everything else stays sample data.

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

## License

MIT, see `LICENSE`. Security notes: `SECURITY.md`. Contributor / AI-assistant notes: `CLAUDE.md`.
