# Company OS runtime image: the API binary and the operator console, prebuilt.
#
# This image exists so installing Company OS is a pull, not a build. Nothing here
# should be compiled on an operator's machine — `install.sh` pulls a published
# tag and starts it.
#
# Stages:
#   console-builder — Next standalone bundle (no npm at install time)
#   rust-builder    — hsm_console, with migrations embedded by `sqlx::migrate!`
#   runtime         — both, on a Node base so the console's 29 route handlers run

# ---------------------------------------------------------------------------
# Console
# ---------------------------------------------------------------------------
FROM node:22-bookworm-slim AS console-builder

WORKDIR /console

# Lockfile-only layer so dependency installs cache across source edits.
COPY web/company-console/package.json web/company-console/package-lock.json ./
RUN npm ci --no-audit --no-fund

COPY web/company-console/ ./

# `next build` (output: "standalone") plus the asset copy that Next omits —
# without it the bundle serves HTML with 404s on /_next/static/*.
ENV NEXT_TELEMETRY_DISABLED=1
RUN npm run build

# ---------------------------------------------------------------------------
# API binary
# ---------------------------------------------------------------------------
FROM rust:1.93-slim-bookworm AS rust-builder

RUN apt-get update && apt-get install -y --no-install-recommends \
      pkg-config \
      libssl-dev \
      ca-certificates \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /build

# Every workspace member's manifest has to be present for cargo to resolve the
# workspace, even though only hsm_console is built.
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY native ./native
COPY research ./research
COPY external_integrations/hermes/hermes-bridge ./external_integrations/hermes/hermes-bridge
COPY src ./src

# `sqlx::migrate!("../../migrations")` embeds every migration into the binary at
# compile time, so the running image carries its own schema history.
COPY migrations ./migrations

# `include_str!` reaches outside src/ for the review eval pack and two console
# TypeScript modules the agent-chat contract tests assert against.
COPY config ./config
COPY web/company-console/app ./web/company-console/app

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    cargo build --release --bin hsm_console \
    && cp target/release/hsm_console /usr/local/bin/hsm_console

# ---------------------------------------------------------------------------
# Runtime
# ---------------------------------------------------------------------------
FROM node:22-bookworm-slim AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates \
      curl \
      git \
      libssl3 \
      # psql, so the role-lane bootstrap ships with the image and works against
      # a managed Postgres as well as the bundled one.
      postgresql-client \
      tini \
    && rm -rf /var/lib/apt/lists/*

RUN groupadd -r hsm && useradd -r -g hsm -m -d /home/hsm hsm

WORKDIR /app

COPY --from=rust-builder /usr/local/bin/hsm_console /usr/local/bin/hsm_console
COPY --from=console-builder /console/.next/standalone /app/console
COPY --from=console-builder /console/public /app/console/public

# Read-only runtime data. `repo_root_guess()` resolves to the working directory,
# so these have to sit under /app rather than anywhere else.
COPY config ./config
COPY schemas ./schemas
COPY skills ./skills
COPY templates ./templates
COPY company-files ./company-files
COPY agent_tools ./agent_tools
COPY migrations ./migrations
COPY infrastructure/docker/postgres-init ./infrastructure/docker/postgres-init

RUN mkdir -p /app/data /app/logs && chown -R hsm:hsm /app

USER hsm

# 3847: Company OS API (hsm_console) · 3050: operator console (Next)
EXPOSE 3847 3050

ENV RUST_LOG=info \
    HSM_DATA_DIR=/app/data \
    HSM_LOG_DIR=/app/logs \
    NEXT_TELEMETRY_DISABLED=1 \
    NODE_ENV=production

# tini reaps children and forwards SIGINT — hsm_console settles in-flight work on
# signal, and losing that would strand runs.
ENTRYPOINT ["/usr/bin/tini", "--"]
CMD ["hsm_console", "--host", "0.0.0.0", "--port", "3847"]
