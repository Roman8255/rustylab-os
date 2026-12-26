# syntax=docker/dockerfile:1
# A real OpenWrt system (official rootfs image) with the RustyLab OS router agent running inside it.
# Build context is the repository root; see the "openwrt-agent" service in docker-compose.yml.
# The three arguments must match the processor: the default is x86-64, scripts/docker.sh picks ARM on ARM.
# (OpenWrt names its ARM images linux/aarch64_generic, not linux/arm64.)
ARG ROOTFS=x86-64-23.05.5
ARG PLATFORM=linux/amd64
ARG ROOTFS_PLATFORM=linux/amd64

FROM --platform=$PLATFORM rust:1-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock* ./
COPY src ./src
COPY lang ./lang
RUN cargo build --profile agent --no-default-features && cp target/agent/rustylab-os /rustylab-os

FROM --platform=$ROOTFS_PLATFORM openwrt/rootfs:${ROOTFS}
RUN mkdir -p /var/lock /var/run && opkg update \
 && opkg install uhttpd uhttpd-mod-ubus rpcd rpcd-mod-file tcpdump \
 && printf 'rustylab\nrustylab\n' | passwd root
COPY --from=build /rustylab-os /usr/bin/rustylab-os
COPY deploy/openwrt/rustylab-acl.json /usr/share/rpcd/acl.d/rustylab.json
# the files the router package installs: init script, settings, LuCI page
COPY deploy/openwrt/files/ /
COPY docker/openwrt-agent-start.sh /usr/bin/openwrt-agent-start
RUN chmod +x /etc/init.d/rustylab-agent /etc/uci-defaults/90-rustylab /usr/libexec/rpcd/rustylab
EXPOSE 80 4180
CMD ["/bin/sh", "/usr/bin/openwrt-agent-start"]
