#!/usr/bin/env bash
# Run a build or test command inside Anthropic's sandbox (`srt`), so dependency
# build scripts cannot read credentials, write outside the build, or call home.
#
#   npm ci --ignore-scripts --prefix tools/srt          # once per checkout
#   bash scripts/srt-run.sh bash scripts/cargo-reliable.sh check --lib
#   bash scripts/srt-run.sh bun install --no-env-file --frozen-lockfile --cwd web/company-console
#
# The policy and its limits are described in tools/srt/README.md. Knobs, shared
# with src/harness/srt_sandbox.rs:
#   HSM_SRT_BIN                another srt executable
#   HSM_SRT_ALLOWED_DOMAINS    comma-separated; unset = package registries only,
#                              empty = no network
#   HSM_SRT_EXTRA_ALLOW_WRITE  comma-separated extra writable directories
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"

[[ $# -gt 0 ]] || {
  echo "usage: srt-run.sh COMMAND [ARGS...]" >&2
  exit 64
}

SRT="${HSM_SRT_BIN:-${ROOT}/tools/srt/node_modules/.bin/srt}"
command -v "${SRT}" >/dev/null 2>&1 || {
  echo "srt-run: ${SRT} is missing; refusing to run unsandboxed." >&2
  echo "  Install the pinned version: npm ci --ignore-scripts --prefix ${ROOT}/tools/srt" >&2
  exit 69
}

# npm gets its cache path directly because the sandbox hides ~/.npmrc.
npm_config_cache="$(npm config get cache)"
export npm_config_cache npm_config_userconfig=/dev/null
settings="$(ROOT="${ROOT}" node "${ROOT}/scripts/srt-build-policy.mjs")"

# Compiler wrappers talk to daemons and process lists the sandbox cannot reach.
export RUSTC_WRAPPER="" CARGO_BUILD_RUSTC_WRAPPER="" RUSTC_WORKSPACE_WRAPPER="" CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER=""

# Cargo takes its machine-wide build slot out here; the ticket it exports tells
# a nested cargo-reliable.sh that the slot is already held.
launcher=()
case " $* " in
  *cargo*) launcher=(bash "${ROOT}/scripts/build-queue.sh" run --) ;;
esac

# The policy arrives on a descriptor, so no settings file is left to clean up or edit.
exec ${launcher[@]+"${launcher[@]}"} "${SRT}" --settings /dev/fd/9 -- "$@" 9<<<"${settings}"
