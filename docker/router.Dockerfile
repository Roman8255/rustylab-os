# Builds the router agent (no window code) as one small static file.
#   docker build -f docker/router.Dockerfile -o dist .          # x86-64 router (default)
#   docker build -f docker/router.Dockerfile -o dist \
#       --build-arg TARGET=aarch64-unknown-linux-musl .         # ARM router
# The result is dist/rustylab-os. Copy it to the router (see deploy/openwrt/install.sh).
# The browser console is not in it: scripts/build-web.sh dist/web, which install.sh copies along.
FROM rust:1-alpine AS build
ARG TARGET=x86_64-unknown-linux-musl
RUN apk add --no-cache musl-dev && rustup target add ${TARGET}
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY lang ./lang
RUN cargo build --locked --profile agent --no-default-features --target ${TARGET} \
 && cp target/${TARGET}/agent/rustylab-os /rustylab-os

FROM scratch AS out
COPY --from=build /rustylab-os /rustylab-os
