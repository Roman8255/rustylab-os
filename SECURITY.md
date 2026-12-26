# Security

RustyLab OS can change settings on a router (pause a device, restart services, control containers).
Please treat it like an admin tool.

- The router agent (`--serve`) refuses to listen on the network without a password. Choose a long one.
- The link between the window app and a router uses plain HTTP (`uhttpd-mod-ubus`). Use it on your home LAN only, or put a TLS reverse proxy in front.
- Do not expose port 4180 to the internet.
- A TLS proxy in front of the agent has to pass on the original `Host` header; otherwise the agent takes changes for requests of a foreign web page and refuses them. Wrong passwords are slowed down per address, and everybody behind a proxy shares one.

Found a problem? Please open a private security advisory on GitHub instead of a public issue.
