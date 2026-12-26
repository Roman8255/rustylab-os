#!/bin/sh
# Boots OpenWrt inside the container with the RustyLab OS agent as one of its services.
# Docker has already set up eth0, so OpenWrt's configuration is written to match it first:
# eth0 is the uplink (WAN), the LAN is an empty bridge.
set -e
ADDR=$(ip -4 -o addr show dev eth0 | awk '{print $4; exit}')
GATEWAY=$(ip route | awk '/^default/ {print $3; exit}')

cat > /etc/config/network <<CONFIG
config interface 'loopback'
	option device 'lo'
	option proto 'static'
	list ipaddr '127.0.0.1/8'

config device
	option name 'br-lan'
	option type 'bridge'
	option bridge_empty '1'

config interface 'lan'
	option device 'br-lan'
	option proto 'static'
	list ipaddr '192.168.1.1/24'

config interface 'wan'
	option device 'eth0'
	option proto 'static'
	list ipaddr '$ADDR'
	option gateway '$GATEWAY'
CONFIG

# Docker reaches the container through the uplink, which the firewall closes by default.
uci -q batch <<CONFIG
set firewall.rustylab_docker=rule
set firewall.rustylab_docker.name='RustyLab-Docker'
set firewall.rustylab_docker.src='wan'
set firewall.rustylab_docker.proto='tcp'
set firewall.rustylab_docker.dest_port='80 4180'
set firewall.rustylab_docker.target='ACCEPT'
commit firewall
CONFIG

# The console listens on the address of one network, here the one Docker reaches. The service is
# the one a router gets; eth0 is then both the uplink and what the traffic page watches.
uci -q set rustylab.agent.interface='wan'
uci commit rustylab
(
  umask 077
  mkdir -p /etc/rustylab
  printf '%s\n' "${RUSTYLAB_PASSWORD:-demo}" > /etc/rustylab/password
)
/etc/init.d/rustylab-agent enable

exec /sbin/init
