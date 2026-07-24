FROM rust:1-slim-bookworm AS builder
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /data
COPY --from=builder /app/target/release/insider-hyper /usr/local/bin/insider-hyper
# state.json lives in /data — mount a volume there
ENV STATE_FILE=/data/state.json
ENTRYPOINT ["insider-hyper"]
