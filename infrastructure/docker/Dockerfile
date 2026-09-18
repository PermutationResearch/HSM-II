# Company OS runtime image: the API binary and the operator console, prebuilt.
#
# This image exists so installing Company OS is a pull, not a build. Nothing here
# should be compiled on an operator's machine — `install.sh` pulls a published
# tag and starts it.
#
# Stages:
#   console-builder — Next standalone bundle (no npm at install time)
#   rust-builder    — hsm_console, with migrations embedded by `sqlx::migrate!`
#   runtime         — both plus the pinned RTK output projector, on a Node base
#                     so the console's API route handlers run

# ---------------------------------------------------------------------------
# Console
# ---------------------------------------------------------------------------
FROM node:22-bookworm-slim@sha256:83f487e0a63425e5b4d146fb5e5be574bcbe1b7b843d3ebafdd95eaf7767a7e5 AS console-builder

ARG SOURCE_DATE_EPOCH=0
ENV SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH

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
FROM rust:1.93-slim-bookworm@sha256:5b9332190bb3b9ece73b810cd1f1e9f06343b294ce184bcb067f0747d7d333ea AS rust-builder

ARG SOURCE_DATE_EPOCH=0
ARG DEBIAN_SNAPSHOT=20260902T000000Z
ARG TARGETARCH
ENV SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH

# The snapshot must not predate the pinned base images (node 2026-08-25,
# rust 2026-02-25, pinned 2026-09-02): an older snapshot cannot satisfy the
# dependencies of packages the base already carries at newer versions.
# The slim base images ship no ca-certificates, so the snapshot mirror is
# reached over plain http; apt still verifies every Release file against the
# Debian archive keyring, and the snapshot timestamp keeps the build
# reproducible. ca-certificates is installed below for everything else.
RUN printf 'deb [check-valid-until=no] http://snapshot.debian.org/archive/debian/%s bookworm main\n\
deb [check-valid-until=no] http://snapshot.debian.org/archive/debian/%s bookworm-updates main\n\
deb [check-valid-until=no] http://snapshot.debian.org/archive/debian-security/%s bookworm-security main\n' \
      "$DEBIAN_SNAPSHOT" "$DEBIAN_SNAPSHOT" "$DEBIAN_SNAPSHOT" > /etc/apt/sources.list \
    && rm -f /etc/apt/sources.list.d/debian.sources \
    && apt-get -o Acquire::Check-Valid-Until=false update \
    && apt-get install -y --no-install-recommends \
      pkg-config \
      libssl-dev \
      ca-certificates \
      curl \
      git \
    && rm -rf /var/lib/apt/lists/*

# RTK is a model-facing output projector, not an execution authority. The
# amd64 payload is the upstream static musl release, pinned by SHA-256. No
# aarch64 musl release exists and the aarch64 gnu release needs glibc 2.39
# (bookworm ships 2.36), so arm64 builds RTK from the tagged source at a
# pinned commit with its own lockfile. Either way the runtime stage copies a
# verified /opt/rtk and never downloads anything.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    set -eu; \
    mkdir -p /opt/rtk/bin /opt/rtk/licenses; \
    case "${TARGETARCH:-$(dpkg --print-architecture)}" in \
      amd64) \
        curl --fail --silent --show-error --location --proto '=https' --tlsv1.2 \
          https://github.com/rtk-ai/rtk/releases/download/v0.49.0/rtk-x86_64-unknown-linux-musl.tar.gz \
          --output /tmp/rtk.tar.gz; \
        echo '7278231dfd7e6a730a4ab7f847b195bcf02289c2d57622b0dab75a6411100c8f  /tmp/rtk.tar.gz' \
          | sha256sum --check --strict; \
        tar -xzf /tmp/rtk.tar.gz -C /tmp; \
        install -m 0755 /tmp/rtk /opt/rtk/bin/rtk; \
        rm -f /tmp/rtk.tar.gz /tmp/rtk ;; \
      arm64) \
        git clone --quiet --depth 1 --branch v0.49.0 https://github.com/rtk-ai/rtk /tmp/rtk-src; \
        test "$(git -C /tmp/rtk-src rev-parse HEAD)" = b1c0dc00649c50fbe8930f849c800d4d6ca12091; \
        cargo install --quiet --locked --path /tmp/rtk-src --root /opt/rtk; \
        rm -rf /tmp/rtk-src /opt/rtk/.crates.toml /opt/rtk/.crates2.json ;; \
      *) echo "unsupported RTK runtime architecture: ${TARGETARCH:-unknown}" >&2; exit 1 ;; \
    esac; \
    curl --fail --silent --show-error --location --proto '=https' --tlsv1.2 \
      https://raw.githubusercontent.com/rtk-ai/rtk/v0.49.0/LICENSE \
      --output /opt/rtk/licenses/LICENSE; \
    echo '4044ade9c21d8b084d3d16a03375cf3b7e166b946a327bb37a3fbbdb53287cfd  /opt/rtk/licenses/LICENSE' \
      | sha256sum --check --strict; \
    /opt/rtk/bin/rtk --version | grep -F 'rtk 0.49.0'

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

# `include_str!` reaches outside src/ for the architecture blueprint, review
# eval pack, and two console TypeScript modules the agent-chat contract tests
# assert against.
COPY config ./config
COPY web/company-console/app ./web/company-console/app
COPY architecture ./architecture

# Keep the release build within the memory envelope of the local/CI builder.
# `full` is the default feature set, named here so the image is explicit about
# shipping the whole plugin ring (docs/company-os/PLUGIN_RING.md).
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    CARGO_BUILD_JOBS=1 cargo build --locked --release --bin hsm_console --features full,otlp-telemetry \
    && cp target/release/hsm_console /usr/local/bin/hsm_console

# A published image has no Git checkout, so the runtime provenance guard cannot
# compare its embedded migrations with origin/main. The versions are generated
# from this exact build input and copied into the runtime image as an auditable,
# explicit allowlist rather than disabling the guard wholesale.
RUN set -eu; \
    for migration in migrations/*.sql; do \
      basename "$migration" | awk -F__ '{print $1}'; \
    done | sort -n | paste -sd, - > /tmp/company-os-migration-allowlist; \
    test -s /tmp/company-os-migration-allowlist

# ---------------------------------------------------------------------------
# Runtime
# ---------------------------------------------------------------------------
FROM node:22-bookworm-slim@sha256:83f487e0a63425e5b4d146fb5e5be574bcbe1b7b843d3ebafdd95eaf7767a7e5 AS runtime

ARG SOURCE_DATE_EPOCH=0
ARG DEBIAN_SNAPSHOT=20260902T000000Z
ARG VCS_REF=unknown
ARG VERSION=dev
ARG TARGETARCH
LABEL org.opencontainers.image.source="https://github.com/PermutationResearch/HSM-II" \
      org.opencontainers.image.revision="$VCS_REF" \
      org.opencontainers.image.version="$VERSION"

RUN printf 'deb [check-valid-until=no] http://snapshot.debian.org/archive/debian/%s bookworm main\n\
deb [check-valid-until=no] http://snapshot.debian.org/archive/debian/%s bookworm-updates main\n\
deb [check-valid-until=no] http://snapshot.debian.org/archive/debian-security/%s bookworm-security main\n' \
      "$DEBIAN_SNAPSHOT" "$DEBIAN_SNAPSHOT" "$DEBIAN_SNAPSHOT" > /etc/apt/sources.list \
    && rm -f /etc/apt/sources.list.d/debian.sources \
    && apt-get -o Acquire::Check-Valid-Until=false update \
    && apt-get install -y --no-install-recommends \
      ca-certificates \
      curl \
      git \
      libssl3 \
      # psql, so the role-lane bootstrap ships with the image and works against
      # a managed Postgres as well as the bundled one.
      postgresql-client \
      tini \
    && rm -rf /var/lib/apt/lists/*

# RTK arrives verified from the builder stage (see the rust-builder notes);
# the runtime never downloads it. The adapter disables telemetry and retains
# Company OS admission, receipts, timeouts, and recovery ownership around
# every rewritten command.
COPY --from=rust-builder /opt/rtk/bin/rtk /usr/local/bin/rtk
COPY --from=rust-builder /opt/rtk/licenses/LICENSE /usr/share/licenses/rtk/LICENSE
RUN rtk --version | grep -F 'rtk 0.49.0'

RUN groupadd -r hsm && useradd -r -g hsm -m -d /home/hsm hsm

WORKDIR /app

COPY --from=rust-builder /usr/local/bin/hsm_console /usr/local/bin/hsm_console
COPY --from=rust-builder /tmp/company-os-migration-allowlist /etc/company-os-migration-allowlist
COPY --from=console-builder /console/.next/standalone /app/console
COPY --from=console-builder /console/public /app/console/public
COPY infrastructure/docker/company-os-entrypoint.sh /usr/local/bin/company-os-entrypoint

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
COPY services/company-os-credential-gateway ./services/company-os-credential-gateway

RUN mkdir -p /app/data /app/logs && chown -R hsm:hsm /app
RUN chmod 0555 /usr/local/bin/company-os-entrypoint

USER hsm

# 3847: Company OS API (hsm_console) · 3050: operator console (Next)
EXPOSE 3847 3050

ENV RUST_LOG=info \
    HSM_DATA_DIR=/app/data \
    HSM_LOG_DIR=/app/logs \
    HSM_RTK_BIN=/usr/local/bin/rtk \
    HSM_RTK_MODE=auto \
    HSM_RTK_RECALL_DB=/app/data/rtk/recall.db \
    RTK_TELEMETRY_DISABLED=1 \
    NEXT_TELEMETRY_DISABLED=1 \
    NODE_ENV=production

# tini reaps children and forwards SIGINT — hsm_console settles in-flight work on
# signal, and losing that would strand runs.
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/company-os-entrypoint"]
CMD ["hsm_console", "--host", "0.0.0.0", "--port", "3847"]
