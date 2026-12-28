# syntax=docker/dockerfile:1
# Targets:  program -> the static router agent, for any processor from any computer (scripts/package-router.sh)
#           out     -> OpenWrt packages (.ipk and .apk) of it, without the OpenWrt SDK
#                      (scripts/package-openwrt.sh, which passes the folder of the program as "bin" and that of
#                      the browser console, empty for none, as "web")
FROM rust:1-alpine AS compile
ARG TARGET=x86_64-unknown-linux-musl
RUN apk add --no-cache musl-dev && rustup target add ${TARGET}
WORKDIR /src
COPY Cargo.toml Cargo.lock* ./
COPY src ./src
COPY lang ./lang
# The system's linker knows only its own processor; the one that comes with Rust knows all.
ENV CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
    RUSTFLAGS="-C link-self-contained=yes"
RUN cargo build --locked --profile agent --no-default-features --target ${TARGET} \
 && cp target/${TARGET}/agent/rustylab-os /rustylab-os

FROM scratch AS program
COPY --from=compile /rustylab-os /rustylab-os

# Alpine 3.23 is the first with apk-tools 3, whose `apk mkpkg` writes the format of OpenWrt 25.12.
FROM alpine:3.23 AS build
RUN apk add --no-cache tar
ARG ARCHS VERSION SOURCE_DATE_EPOCH=0
COPY deploy/openwrt /openwrt
COPY --from=bin rustylab-os /bin-in/rustylab-os
COPY --from=web / /web-in/
RUN WEB_DIR=/web-in sh /openwrt/package/build.sh /bin-in/rustylab-os "$VERSION" /out $ARCHS

FROM scratch AS out
COPY --from=build /out/ /
