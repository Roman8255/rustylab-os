# The console on an OpenWrt router

The router agent installs like any other OpenWrt package. OpenWrt keeps doing the routing, firewall, DHCP
and LuCI; the package adds one service, its web console on port 4180 and a page in LuCI.

## Which file

| OpenWrt | Package manager | File |
|---|---|---|
| 23.05, 24.10 | `opkg` | `rustylab-agent_<version>_<architecture>.ipk` |
| 25.12 and newer | `apk` | `rustylab-agent_<version>_<architecture>.apk` |

The architecture is `DISTRIB_ARCH` in `/etc/openwrt_release` on the router. There are packages for `x86_64`,
`aarch64_generic`, `aarch64_cortex-a53`, `aarch64_cortex-a72` and `aarch64_cortex-a76`. MIPS and 32-bit ARM
routers are not supported. The package takes about 0.75 MB to download and 1.5 MB unpacked.

There is also `rustylab-web_<version>_all.ipk` / `_noarch.apk`, the browser console, the same for every router.
It is optional, about 1.8 MB, and needs the agent of exactly the same version.

**The packages are not signed.** Compare the file with `SHA256SUMS` of the release, or check where it was built:
`gh attestation verify <file> --repo Roman8255/rustylab-os`.

## Install

From a computer with this repository (picks the fitting package; over SSH):

```sh
scripts/build-package.sh                                       # or put the files of a release into dist/
scripts/deploy-router.sh root@192.168.1.1 'choose-a-password'
```

Or by hand: copy the file to `/tmp` on the router, then there

```sh
opkg install /tmp/rustylab-agent_*.ipk                         # 23.05, 24.10
apk add --allow-untrusted /tmp/rustylab-agent_*.apk            # 25.12 and newer
```

`--allow-untrusted` is needed because the package is not signed.

For live packet capture (Traffic page) also install `tcpdump`.

## The first password

Without a password the service does not start and nothing listens. Set one in **LuCI → Services → RustyLab OS**, or on the router:

```sh
/etc/init.d/rustylab-agent set_password
```

It is kept in `/etc/rustylab/password`, readable for root only. It is not in the UCI settings, because LuCI can read those,
and not in the process list. The page in LuCI can set it but never shows it.

Then open `http://192.168.1.1:4180/` (the address of your router). User: anything, password: the one you chose.

## Easy setup

**Gateway settings → Easy setup** asks what the router shall be and writes only what you changed:

| Mode | What it does |
|---|---|
| Router | Internet connection (left as it is, DHCP, PPPoE, fixed), home address, DHCP range, Wi-Fi name and password |
| Access point | Puts the internet port into the home bridge, switches DHCP off, gives the router an address in the other network, Wi-Fi on |
| Bridge | The same with the Wi-Fi off |

Everything is applied in one go and has to be kept within 3 minutes with **Keep**, otherwise the router goes
back. After a new address the window app looks for the router there; in the browser open the new address.
Passwords (Wi-Fi, PPPoE) are typed in the window app only. A network with VLAN filtering or without a LAN
bridge cannot change its mode here. Repeater, mesh and guest networks are not covered.

## On a phone

Join the home Wi-Fi, open the same address in the browser and add the page to the home screen. Away from home use a VPN
into your home network (for example WireGuard on the router). Do not forward port 4180.

## Settings

`/etc/config/rustylab`, also on the page in LuCI:

| Option | Default | Meaning |
|---|---|---|
| `enabled` | `1` | `0` keeps the service off |
| `interface` | `lan` | the console listens only on the IPv4 address of this network |
| `port` | `4180` | |
| `wan` | `auto` | whose traffic counts as internet traffic: `auto` (the network with the default route), a network (`wan`) or a device (`eth1`) |

After a change by hand: `/etc/init.d/rustylab-agent reload`. A reload restarts the agent only when something
that matters to it changed; a running packet capture would be lost by a restart. An internet line that drops and comes back
does not restart it. Messages: `logread -e rustylab`.

## Ad blocker

It is off until you turn it on. **Gateway settings → Ad blocker** (or search "ads" with Cmd/Ctrl+K) blocks ad and tracker names for every device that asks the
router for them. It needs no further package: the agent downloads a public list (StevenBlack or AdAway), writes
it to `/tmp/hosts/rustylab-adblock` and tells dnsmasq to read it. No setting of OpenWrt is changed; turning it
off removes the file. The list is downloaded again once a day and after a restart, and only your choice and
allowed names are kept in `/etc/rustylab/adblock.json`.

**Blocked per device** (a switch of its own, off too) counts how often a blocked name was asked for by each
device. For this the agent turns on the query log of dnsmasq (`logqueries`, `logfacility`), which **is** a
change of the router's settings: it is kept like every other one (press Keep), the router then writes down which
names every device looks up, and dnsmasq's messages go to `/tmp/dnsmasq-queries.log` instead of the system log.
The log is emptied above 2 MB, the counts live in `/tmp` and a restart of the router forgets them. If dnsmasq
already logs in another way, the agent leaves it alone and says so. Turn the switch off before removing the agent:
without it nothing keeps the log small.

Not covered:

- devices with their own DNS server, private DNS or DNS over HTTPS
- ads that come from the same name as the content (most video sites)
- a router where Nikki takes over DNS: the page says so

A large list takes memory on the router (tens of MB). On a small one choose AdAway.

## Upgrade

Install the newer file the same way. Settings and password stay. With the console, give both files in one
command: `opkg install /tmp/rustylab-agent_*.ipk /tmp/rustylab-web_*.ipk` or
`apk add --allow-untrusted /tmp/rustylab-agent_*.apk /tmp/rustylab-web_*.apk`. If `opkg` upgrades the agent
alone, the light page shows until the matching console is installed; `apk` refuses such an upgrade.
`RUSTYLAB_WEB=no scripts/deploy-router.sh …` keeps the router without the console. When the default settings differ from yours, the package manager
puts them beside as `/etc/config/rustylab-opkg` or `/etc/config/rustylab.apk-new`; you can delete that file.

**After a firmware upgrade** (`sysupgrade`) the settings and the password are still there, but the package is not: OpenWrt
replaces the whole system. Install the package again and it takes up the old settings. *Attended Sysupgrade* builds images
from the official OpenWrt packages only and does not know this one, so it cannot put it into the new image.

**From the first installer** (before there was a package): install the package over it. It takes over password, port and
networks from `/etc/rustylab/agent.env` and removes that file. Only what it cannot read as plain text stays there. The agent then
listens on the LAN address only, no longer on all addresses.

## Remove

```sh
opkg remove rustylab-web rustylab-agent        # 23.05, 24.10
apk del rustylab-web rustylab-agent            # 25.12 and newer
```

Devices you paused stay paused: their firewall rules (`rustylab_pause_…`) are named during the removal, not deleted. To let one back:

```sh
uci delete firewall.rustylab_pause_024CAB00000A
uci commit firewall
/etc/init.d/firewall reload
```

Leave out the name you did not install; `rustylab-web` can also be removed alone.

The password stays in `/etc/rustylab`, changed settings in `/etc/config/rustylab`; delete them if you do not want them any more.

## Limits

- Plain HTTP with a password: anyone who can listen in on the network can read both. Use it in the home network only.
- One password for everyone, with full rights: who has it can pause devices and restart the router.
- The console uses the first IPv4 address of the network, no IPv6.
- Tested in containers with the real OpenWrt 23.05, 24.10 and 25.12 systems (`scripts/e2e-package.sh`), not on every router.

## Build and test

`scripts/package-openwrt.sh` needs Docker, not the OpenWrt SDK. `scripts/check-package.sh` checks contents, owners and modes,
`scripts/e2e-package.sh` installs, uses, upgrades and removes the packages on real OpenWrt systems.
The files of the package are in `deploy/openwrt/files`, the scripts of the package managers in `deploy/openwrt/package`.
