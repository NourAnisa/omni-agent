# Multi-stage Dockerfile for deploying Omni Agent as a Self-Hosted Website / Mobile PWA Server
FROM rust:1.85-slim AS builder

WORKDIR /app
COPY . .
RUN cargo build --release -p agent-server --bin omni-server

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates git && rm -rf /var/lib/apt/lists/*

WORKDIR /workspace
COPY --from=builder /app/target/release/omni-server /usr/local/bin/omni-server

EXPOSE 18790
ENTRYPOINT ["omni-server", "--host", "0.0.0.0", "--port", "18790", "--workspace", "/workspace"]
