# syntax=docker/dockerfile:1
# Targets:  test     -> runs the automated tests
#           runtime  -> the app itself (GUI runs in a virtual screen, or as a stand-in router)
FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY lang ./lang
RUN cargo build --locked --release

FROM build AS test
CMD ["cargo", "test", "--locked", "--release"]

FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends \
      xvfb xauth libgl1 libgl1-mesa-dri libegl1 libxkbcommon-x11-0 libxkbcommon0 \
      libx11-6 libxcursor1 libxi6 libxrandr2 libwayland-client0 ca-certificates \
    && apt-get clean
COPY --from=build /src/target/release/rustylab-os /usr/local/bin/rustylab-os
ENV LIBGL_ALWAYS_SOFTWARE=1
ENTRYPOINT ["rustylab-os"]
