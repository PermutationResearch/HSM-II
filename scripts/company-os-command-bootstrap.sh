#!/usr/bin/env bash
# Sourced only by trusted Company OS command wrappers. The desktop deliberately
# clears broker environments, so Cargo and Node cannot depend on a login shell.
# This configures local build plumbing; it does not admit or execute a command.

if [[ -z "${HOME:-}" ]]; then
  _company_os_account="$(/usr/bin/id -un)"
  if [[ "$(/usr/bin/uname -s)" == "Darwin" ]]; then
    _company_os_account_home="$(/usr/bin/dscl . -read "/Users/$_company_os_account" NFSHomeDirectory | /usr/bin/sed -n 's/^NFSHomeDirectory: //p' || true)"
  else
    _company_os_account_home="$(/usr/bin/getent passwd "$_company_os_account" | /usr/bin/cut -d: -f6 || true)"
  fi
  [[ "$_company_os_account_home" == /* && -d "$_company_os_account_home" ]] || {
    echo 'Company OS command bootstrap: cannot resolve the local account home.' >&2
    exit 78
  }
  export HOME="$_company_os_account_home"
  unset _company_os_account _company_os_account_home
fi

_company_os_cargo_home="${CARGO_HOME:-$HOME/.cargo}"
export PATH="${PATH:+$PATH:}$_company_os_cargo_home/bin:$HOME/.cargo/bin:$HOME/.local/bin:$HOME/.npm-global/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
unset _company_os_cargo_home
# Command wrappers build into their own target directory. The repository's
# shared `target/` is also used by operator and agent sessions, whose long
# `cargo test` runs hold the build lock for minutes and use a different
# toolchain; a readiness probe that shares that lock times out behind them and
# both sides keep invalidating each other's artifacts. A wrapper-owned cache
# keeps runner admission fresh without queueing on anyone else's build.
export CARGO_TARGET_DIR="$ROOT/target/company-os-commands"
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=1
export RUSTC_WRAPPER= RUSTC_WORKSPACE_WRAPPER=
export CARGO_BUILD_RUSTC_WRAPPER= CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER=
# The installed September 2026 desktop/runtime builds were verified with 1.97.0.
# This host's rustup default is 1.93.0, which creates a different cache and can
# fail newer dependency MSRVs. Pin only these local command wrappers; never
# change the user's rustup default or install a toolchain during a provider run.
export RUSTUP_TOOLCHAIN=1.97.0 RUSTUP_AUTO_INSTALL=0

# Run the typed command runner for a compatibility wrapper. `cargo run` keeps
# the build-directory lock for the whole life of the program it starts, so a
# wrapper launched from inside a running governed command (an MCP sidecar the
# provider spawns, the binding resolver that sidecar calls) would block on its
# own ancestor until the provider's connect timeout killed it. A caller that
# already went through the runner hands its binary down instead; only a
# regular executable inside this wrapper-owned cache is honored, everything
# else keeps building through cargo.
company_os_exec_typed_command() {
  local legacy_path="$1"
  shift
  local prebuilt="${HSM_COMMAND_RUNNER_EXECUTABLE:-}" prebuilt_dir=""
  if [[ -n "$prebuilt" && -f "$prebuilt" && -x "$prebuilt" && ! -L "$prebuilt" ]]; then
    # Compare resolved paths: the cache root is resolved, the handed-down
    # path may not be.
    prebuilt_dir="$(cd -- "$(dirname -- "$prebuilt")" 2>/dev/null && pwd -P || true)"
    prebuilt="${prebuilt_dir:+$prebuilt_dir/$(basename -- "$prebuilt")}"
  else
    prebuilt=""
  fi
  if [[ -n "$prebuilt" && "$prebuilt" == "$CARGO_TARGET_DIR"/* ]]; then
    exec "$prebuilt" dispatch --legacy-path "$legacy_path" -- "$@"
  fi
  exec env RUSTC_WRAPPER= RUSTC_WORKSPACE_WRAPPER= cargo run --quiet -p company-os-command-runner -- dispatch \
    --legacy-path "$legacy_path" -- "$@"
}
