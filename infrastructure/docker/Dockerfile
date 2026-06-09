# HSM-II Production Docker Image
# Multi-stage build for minimal final image

# Build stage
FROM rust:1.81-slim-bookworm AS builder

WORKDIR /build

# Install build dependencies
RUN apt-get update && apt-get install -y \
    pkg-config \
    libssl-dev \
    && rm -rf /var/lib/apt/lists/*

# Copy manifests first for better caching
COPY Cargo.toml Cargo.lock ./
COPY external_integrations/hermes/hermes-bridge/Cargo.toml external_integrations/hermes/hermes-bridge/

# Copy source code + migrations (sqlx `migrate!` + runtime)
COPY migrations ./migrations
COPY src ./src
COPY external_integrations/hermes/hermes-bridge/src ./external_integrations/hermes/hermes-bridge/src

# Build all Company OS binaries in one pass
RUN cargo build --release \
    --bin hyper-stigmergy \
    --bin hsm_console \
    --bin hsm-api \
    --bin hsm_a2a_adapter \
    --bin hsm_cc_orchestrate \
    --bin hsm_daemon \
    --bin batch_experiment \
    --bin investigate

# Runtime stage
FROM debian:bookworm-slim

WORKDIR /app

# Install runtime dependencies
RUN apt-get update && apt-get install -y \
    ca-certificates \
    curl \
    jq \
    git \
    && rm -rf /var/lib/apt/lists/*

# Create non-root user
RUN groupadd -r hsm && useradd -r -g hsm hsm

# Copy binaries from builder — all Company OS entry points
COPY --from=builder /build/target/release/hyper-stigmergy /usr/local/bin/
COPY --from=builder /build/target/release/hsm_console /usr/local/bin/
COPY --from=builder /build/target/release/hsm-api /usr/local/bin/
COPY --from=builder /build/target/release/hsm_a2a_adapter /usr/local/bin/
COPY --from=builder /build/target/release/hsm_cc_orchestrate /usr/local/bin/
COPY --from=builder /build/target/release/hsm_daemon /usr/local/bin/
COPY --from=builder /build/target/release/batch_experiment /usr/local/bin/
COPY --from=builder /build/target/release/investigate /usr/local/bin/

# Copy configuration files
COPY infrastructure/config ./config
COPY banner.txt ./

# Set up directories
RUN mkdir -p /app/data /app/logs /app/experiments && \
    chown -R hsm:hsm /app

# Switch to non-root user
USER hsm

# Expose ports
# 8080: hyper-stigmergy / hsm-api HTTP
# 3847: hsm_console Company OS API
# 9000: Prometheus metrics
EXPOSE 8080 3847 9000

# Health check
HEALTHCHECK --interval=30s --timeout=10s --start-period=5s --retries=3 \
    CMD-SHELL curl -fsS "${HSM_DOCKER_HEALTH_URL:-http://localhost:8080/health}" >/dev/null || exit 1

# Environment variables (override at runtime)
ENV RUST_LOG=info
ENV HSM_DATA_DIR=/app/data
ENV HSM_LOG_DIR=/app/logs

# Default command
CMD ["hyper-stigmergy"]
