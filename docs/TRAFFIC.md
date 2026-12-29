# Traffic inspector

"What is happening on my network?" — a small cousin of Wireshark inside RustyLab OS.

## What you see

| Tab | Content |
|---|---|
| Packets | Counters, ready-made filters (also "problem"), CSV of the shown packets, a packet copied as text. Live packet list, display filter, detail tree per protocol layer, hex view. Arrow keys move the selection. Rows that report a problem (reset, error answer, refusal) are tinted red. Right-click a field to filter by it; "Filter help" lists examples. A selected DNS question or answer shows the answer time, unless either was seen twice or is missing. Open `.pcap` and `.pcapng` (also by dropping a file on the window), save `.pcap`. |
| Connections | Which device talks to which host right now, grouped by device. |
| "Follow stream" (in Packets and Connections) | One TCP connection put back together, opened from a selected packet or from a row in Connections; it takes the place of that tab. |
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

The console in a browser is the same page against the agent it came from: no address or password field,
`.pcap` files are uploaded (at most 64 MB) and downloaded instead of opened by path, and connections
without a capture are the router's table from `/api/snapshot`.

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
| `POST /api/traffic` `{"action":"start"\|"stop"\|"clear"}`, with `start` optionally `"preset":"all"\|"device"\|"dns"\|"port"`, `"value"` and `"minutes"` (1 to 240) | `{"ok"}` |
| `GET /api/traffic/packets?since=&filter=&limit=` | `{"next","packets":[{"seq","t_us","len","src","dst","src_name","dst_name","proto","info"}]}` |
| `GET /api/traffic/packet?seq=` | `{"seq","layers":[{"name","range","fields":[{"name","value","range"}]}],"hex"}` |
| `GET /api/traffic/pcap?since=&limit=` | pcap file; headers `X-Next-Seq` and `X-Missed` (dropped before this reader got them) |
| `GET /api/traffic/flows` | `{"source":"capture"\|"conntrack","flows":[..],"devices":[..],"protocols":[..],"error"}`; `error` says why the connection table could not be read (then an empty list does not mean "no connections"), otherwise `null`; flows and devices carry `hostname` from the DHCP leases |

## Follow stream

`traffic/follow.rs` puts the bytes of one TCP connection in order, `traffic/exchanges.rs` finds
the HTTP requests in them, `pages/traffic/follow.rs` shows both. It works with every packet
source, but not with the kernel's connection table, which has no packets.

* Sent (by the home device) is blue, received is green; as text or hex, both directions or one.
  "Copy" takes exactly the lines shown.
* Missing bytes are marked where they are missing. Retransmissions, segments out of order,
  duplicate ACKs and resets are listed after the piece of data during which they came. A click
  on a marked packet selects it in the packet list.
* Times are those seen at the capture point: the handshake (to the server and to the client),
  the first answer, and each HTTP answer. A handshake that was sent twice gives no time.
* HTTP/1.x requests are listed with status, time and body size. When the beginning of the
  connection is missing they cannot be matched, and the page says so.
* TLS is never shown as text or hex: only the server name, the version and the kind and size of
  each record. A connection to a TLS port counts as TLS from its first byte, and so does
  one picked up half way in which TLS records are found. The bytes of a
  single packet are still in the hex view of the packet list.
* Packet contents are untrusted: control characters, invisible characters and those that
  change the text direction are shown as escapes such as `\u{1b}`, other bytes as `\xff`.
* The view keeps its own copy of the packets of its connection, so it stays whole while the store
  drops old ones. The stream is put together again only when new packets of this connection
  arrived, at most four times a second.
* Limits, each stated on the page when reached: 256 KB of stream data, 5000 packets or 8 MB of
  frames, 500 marked packets, 100 requests.

## Marks in the packet list

A TCP packet that was sent again, came out of order or repeats an acknowledgment is marked in
the list, and `retransmission`, `out-of-order` and `duplicate-ack` filter for them. They are
judged as the packets arrive, by the same rules as in "Follow stream", for the last 2048
directions of connections. A capture that starts in the middle of a connection cannot mark
what repeats packets from before it.

## Safety and limits

* Capture is off until started by hand, lives only in memory, and stops by itself after
  10 minutes. 30 minutes, 1 hour or 4 hours can be chosen instead; the memory limits stay.
* The window app and the browser console drop nothing unless asked. "Drop old packets" sets a
  number of packets, a size in MB or an age in minutes; it is remembered. An opened file is
  always kept whole. At 2 GB (768 MB in a browser) no more packets are taken in and the capture
  is stopped; nothing is removed.
* The agent's buffer is bounded: a sixteenth of the router's free memory, 8 to 64 MB of frames
  and text, and at most one packet per KB of that. It only has to hold what has not been fetched
  yet. Names learnt from DNS answers are kept once, at most 4096, not with each packet.
* While the window app is paused the agent's packets wait and count against the same limits.
  What the agent drops before it is fetched is counted and shown.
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
* QUIC: only the client's Initial packets are decrypted (their keys follow from the packet,
  RFC 9001), for QUIC version 1. That gives the server name and the ClientHello; version 2,
  Encrypted Client Hello and everything after the handshake stay unreadable. A ClientHello
  split over several packets gives the name to the connection and to the packet that completed
  it, not to the earlier rows.
* The packet list decodes each packet on its own: a header split over several packets is not
  decoded there. Only the server name and "Follow stream" put segments together.
* Only traffic that crosses the router's LAN bridge is seen; device-to-device traffic
  through a switch is not. Flow offloading hides packets from capture:
  the window app and the web page warn when the firewall has `flow_offloading` on.
* Wi-Fi monitor mode is not supported.
