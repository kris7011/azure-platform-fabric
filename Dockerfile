FROM rust:1.100.0-bookworm AS build
ARG CARGO_BUILD_JOBS=2
WORKDIR /usr/src/platform
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates/ crates/
COPY migrations/ migrations/
RUN cargo build --locked --workspace --release

FROM postgres:17-bookworm AS database
RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get upgrade --yes --no-install-recommends \
    && rm -rf /var/lib/apt/lists/*

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get upgrade --yes --no-install-recommends \
    && rm -rf /var/lib/apt/lists/*

FROM runtime AS api
RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get install --yes --no-install-recommends ca-certificates busybox \
    && rm -rf /var/lib/apt/lists/*
USER 10001:10001
COPY --from=build /usr/src/platform/target/release/platform-api /usr/local/bin/platform-api
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/platform-api"]

FROM runtime AS worker
USER 10001:10001
COPY --from=build /usr/src/platform/target/release/platform-worker /usr/local/bin/platform-worker
ENTRYPOINT ["/usr/local/bin/platform-worker"]
