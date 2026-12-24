# Company OS runtime image: the API binary and the operator console, prebuilt.
#
# This image exists so installing Company OS is a pull, not a build. Nothing here
# should be compiled on an operator's machine — `install.sh` pulls a published
# tag and starts it.
#
# Stages:
#   console-builder — Next standalone bundle (no npm at install time)
#   rust-builder    — hsm_console, with migrations embedded by `sqlx::migrate!`
#   runtime         — both, on a Node base so the console's API route handlers run
#
# RTK output projection is not shipped here: model-authored shell in this image
# runs only through the Docker bash wrapper, which never offers RTK a rewrite
# (docs/company-os/RTK_OUTPUT_PROJECTION.md).

# ---------------------------------------------------------------------------
# Console
# ---------------------------------------------------------------------------
FROM oven/bun:1.4.4-slim@sha256:1846adf22496bd711036aae8be147e57bdebbaea2e5264e3e0b5af1db187d9a4 AS bun
FROM node:22-bookworm-slim@sha256:83f487e0a63425e5b4d146fb5e5be574bcbe1b7b843d3ebafdd95eaf7767a7e5 AS console-builder

ARG SOURCE_DATE_EPOCH=0
ARG DEBIAN_SNAPSHOT=20260902T000000Z
ENV SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH
COPY --from=bun /usr/local/bin/bun /usr/local/bin/bun

# setup-effectcraft.mjs extracts its checksum-verified release with unzip.
RUN printf 'deb [check-valid-until=no] http://snapshot.debian.org/archive/debian/%s bookworm main\n' \
      "$DEBIAN_SNAPSHOT" > /etc/apt/sources.list \
    && rm -f /etc/apt/sources.list.d/debian.sources \
    && apt-get -o Acquire::Check-Valid-Until=false update \
    && apt-get install -y --no-install-recommends unzip ca-certificates \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /build/web/company-console

# Lockfile-only layer so dependency installs cache across source edits.
COPY web/company-console/package.json web/company-console/bun.lock ./
RUN bun install --frozen-lockfile

# run-next-with-path.sh builds OpenUI relative to the repository root.
COPY integrations/company-os-openui /build/integrations/company-os-openui
COPY config/company-os-quality-pack.v1.json /build/config/
COPY web/company-console/ ./

# `next build` (output: "standalone") plus the asset copy that Next omits —
# without it the bundle serves HTML with 404s on /_next/static/*.
ENV NEXT_TELEMETRY_DISABLED=1
RUN bun run build

# ---------------------------------------------------------------------------
# API binary
# ---------------------------------------------------------------------------
FROM rust:1.93-slim-bookworm@sha256:5b9332190bb3b9ece73b810cd1f1e9f06343b294ce184bcb067f0747d7d333ea AS rust-builder

ARG SOURCE_DATE_EPOCH=0
ARG DEBIAN_SNAPSHOT=20260902T000000Z
ARG VCS_REF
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

WORKDIR /build

# Every workspace member's manifest has to be present for cargo to resolve the
# workspace, even though only hsm_console is built.
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY native ./native
COPY research ./research
COPY src ./src

# `sqlx::migrate!("../../migrations")` embeds every migration into the binary at
# compile time, so the running image carries its own schema history.
COPY migrations ./migrations
COPY infrastructure/docker/verify-migration-release.sh /tmp/verify-migration-release.sh
# Verify publication before compiling SQL into a release image.
RUN sh /tmp/verify-migration-release.sh "$VCS_REF" /build/migrations /tmp/company-os-migration-provenance

# `include_str!` reaches outside src/ for the architecture blueprint, review
# eval pack, memory export context, and two console TypeScript modules the
# agent-chat contract tests assert against.
COPY config ./config
COPY web/company-console/app ./web/company-console/app
COPY architecture ./architecture
COPY docs/company-os/hsm-ii-context-v1.jsonld ./docs/company-os/
COPY integrations/company-os-openui/dist/server-compiler.js ./integrations/company-os-openui/dist/
COPY scripts/agent-research.mjs scripts/agent-research-openjev-judge.mjs ./scripts/
COPY scripts/lib/agent-research-discovery.mjs scripts/lib/agent-research-symbols.mjs ./scripts/lib/

# Keep the release build within the memory envelope of the local/CI builder.
# `full` is the default feature set, named here so the image is explicit about
# shipping the whole plugin ring (docs/company-os/PLUGIN_RING.md).
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    HSM_VERIFIED_MIGRATION_MANIFEST=/tmp/company-os-migration-provenance CARGO_BUILD_JOBS=1 cargo build --locked --release --bin hsm_console --features full,otlp-telemetry \
    && cp target/release/hsm_console /usr/local/bin/hsm_console

# ---------------------------------------------------------------------------
# Runtime
# ---------------------------------------------------------------------------
FROM node:22-bookworm-slim@sha256:83f487e0a63425e5b4d146fb5e5be574bcbe1b7b843d3ebafdd95eaf7767a7e5 AS runtime

ARG SOURCE_DATE_EPOCH=0
ARG DEBIAN_SNAPSHOT=20260902T000000Z
ARG VCS_REF=unknown
ARG VERSION=dev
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

RUN groupadd -r hsm && useradd -r -g hsm -m -d /home/hsm hsm

WORKDIR /app

COPY --from=rust-builder /usr/local/bin/hsm_console /usr/local/bin/hsm_console
COPY --from=rust-builder /tmp/company-os-migration-provenance /etc/company-os-migration-provenance
COPY --from=console-builder /build/web/company-console/.next/standalone /app/console
COPY --from=console-builder /build/web/company-console/public /app/console/public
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
    NEXT_TELEMETRY_DISABLED=1 \
    NODE_ENV=production \
    APP_ENV=production

# tini reaps children and forwards SIGINT — hsm_console settles in-flight work on
# signal, and losing that would strand runs.
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/company-os-entrypoint"]
CMD ["hsm_console", "--host", "0.0.0.0", "--port", "3847"]
