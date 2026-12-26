# Traffic inspector

"What is happening on my network?" — a small cousin of Wireshark inside RustyLab OS.

## What you see

| Tab | Content |
|---|---|
| Packets | Live packet list, display filter, detail tree per protocol layer, hex view. Open `.pcap` and `.pcapng`, save `.pcap`. |
| Connections | Which device talks to which host right now, grouped by device. |
| Statistics | Protocol shares, top devices, most visited names. |

## Where data comes from

| Source | Packets | Connections | Needs |
|---|---|---|---|
| Sample (only with sample data on) | invented, same dissectors | from those packets | nothing |
| pcap file | yes | from those packets | a `.pcap` or `.pcapng` file (from Wireshark/tcpdump); Ethernet only |
| Router agent | live | from those packets | `tcpdump` on the router, agent password |
| Router over ubus | no | kernel table `/proc/net/nf_conntrack` | OpenWrt login |

Packets never travel over ubus: `file.exec` blocks and returns text. The connection table is
read with `file.exec cat` every fifth poll (`file.read` would cut it at 4096 bytes); a table
above 256 KiB cannot be read this way, and the page says so.

```
sample ──┐
pcap ────┼─> RawPacket ─> dissect ─> flows::Store ─> filter ─> window page / web page
agent ───┘
nf_conntrack ──> conntrack::parse ──> Flow ──> Connections
```

## Agent API (same password as everything else)

| Request | Answer |
|---|---|
| `GET /api/traffic/status` | `{"running","iface","preset":{"kind","value"},"home6":[..],"offload":true\|false\|null,"error","count","next_seq","dropped","kernel_dropped"}`; `kernel_dropped` is what `tcpdump` said when the latest run ended, `null` before that or if it did not say |
| `POST /api/traffic` `{"action":"start"\|"stop"\|"clear"}`, with `start` optionally `"preset":"all"\|"device"\|"dns"\|"port"` and `"value"` | `{"ok"}` |
| `GET /api/traffic/packets?since=&filter=&limit=` | `{"next","packets":[{"seq","t_us","len","src","dst","src_name","dst_name","proto","info"}]}` |
| `GET /api/traffic/packet?seq=` | `{"seq","layers":[{"name","range","fields":[{"name","value","range"}]}],"hex"}` |
| `GET /api/traffic/pcap?since=&limit=` | pcap file; headers `X-Next-Seq` and `X-Missed` (dropped before this reader got them) |
| `GET /api/traffic/flows` | `{"source":"capture"\|"conntrack","flows":[..],"devices":[..],"protocols":[..],"error"}`; `error` says why the connection table could not be read (then an empty list does not mean "no connections"), otherwise `null`; flows and devices carry `hostname` from the DHCP leases |

## Safety and limits

* Capture is off until started by hand, lives only in memory, and stops by itself after
  10 minutes. Kept: at most 5000 packets / 8 MB of frames and the text decoded from
  them (addresses, names, the summary line). Names learnt from DNS answers are kept once, at
  most 4096, not with each packet. Before the text was counted, with the store full the agent used about 8 MB of memory, about 16 MB after the whole list, the pcap and many packet
  details had been asked for (measured on macOS with sample traffic, not on a router).
* While the window app is paused the agent's packets wait in a buffer of the same size; what
  does not fit, there or on the agent, is counted and shown.
* Ending a capture asks `tcpdump` to stop (SIGTERM), so that it can say how many packets the
  kernel dropped because it was too slow; after 1.5 seconds it is killed. The count is separate
  from `dropped`, which are older packets that made room for new ones.
* A kept packet holds its bytes and a summary. The layer tree of the detail view is read from the
  bytes again when somebody asks for it.
* The interface comes from `--lan` (default `br-lan`), never from the network. No
  free-form tcpdump expressions are accepted: a preset (one device by IP or MAC address, DNS,
  one port) is parsed and printed again, one argument per word. The agent's own port is left out.
* Captures contain other people's traffic. Tell the people who use your network.
* The agent speaks plain HTTP: use it on a network you trust.

## Statistics and findings

Only in the window app; the router build leaves this out.

`traffic/insight.rs` is fed by the store packet by packet, so its numbers survive old packets
being dropped. History: the last 600 seconds, one bar per second; a second in which nothing at
all was captured stays empty (not measured), a quiet one shows a stub. At most 128 devices,
256 destinations and 128 looked-up names per device, 200 findings. Findings are observations,
not proof of a problem.

| Finding | Severity | When |
|---|---|---|
| Two network cards used one address | check | ARP from two MACs for one address within 60 s |
| Many connection attempts | check | TCP SYN to 20 ports of one host, or one port (not 80/443) on 30 hosts, within 60 s |
| Traffic without encryption | worth a look (HTTP), check (FTP, Telnet, SMTP, POP3, IMAP) | data sent or received, not only an attempt |
| Large upload | worth a look | 50 MB sent outside home within 10 minutes and at least 4x what came back |
| Many name lookups failed | worth a look | 10 failed answers within 60 s that are at least half of the answers |
| Name server outside your network | worth a look | a DNS query to an address outside home |
| New device, new destinations | information | first seen after the first 60 s of the capture |

CSV export (connections, devices, findings) never overwrites a file; cells that a spreadsheet
would read as a formula get a leading `'`. Unmeasured numbers are left empty.

## Tests

`scripts/test.sh` uses stand-ins for `tcpdump`. `scripts/e2e-capture.sh` (`make test-capture`)
runs the agent with a real one in a Linux container and checks the password, the presets,
the pcap download and that stopping leaves no process.

## Known limits

* Device names in the agent's answers come from DHCP leases (IPv4), so IPv6 addresses stay unnamed.
* Public IPv6 addresses count as home when the router reports their /64 on the LAN (agent:
  `ip -6 addr`, ubus: `network.interface.lan status`) or a neighbor-discovery message from
  that network was captured. A pcap file has only the latter.
* No TLS decryption (only the server name from the handshake is visible).
* No TCP stream reassembly: a header split over several packets is not decoded.
* Only traffic that crosses the router's LAN bridge is seen; device-to-device traffic
  through a switch is not. Flow offloading hides packets from capture:
  the window app and the web page warn when the firewall has `flow_offloading` on.
* Wi-Fi monitor mode is not supported.
