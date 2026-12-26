# The router agent with a real tcpdump, for scripts/e2e-capture.sh. Built natively, so it
# also runs on ARM hosts. Build context: the repository root.
FROM rust:1-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY lang ./lang
RUN cargo build --locked --profile agent --no-default-features \
 && cp target/agent/rustylab-os /rustylab-os

FROM alpine:3.20
RUN apk add --no-cache tcpdump curl
COPY --from=build /rustylab-os /usr/local/bin/rustylab-os
COPY docker/capture-e2e-test.sh /capture-e2e-test.sh
CMD ["sh", "/capture-e2e-test.sh"]
