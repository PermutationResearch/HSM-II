#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/hsm-cargo-reliable.XXXXXX")"
trap 'rm -rf "${TMP_DIR}"' EXIT

cat >"${TMP_DIR}/cargo" <<'EOF'
#!/usr/bin/env bash
printf 'RUSTC_WRAPPER=%s\n' "${RUSTC_WRAPPER-<unset>}"
printf 'CARGO_BUILD_RUSTC_WRAPPER=%s\n' "${CARGO_BUILD_RUSTC_WRAPPER-<unset>}"
EOF
chmod +x "${TMP_DIR}/cargo"

run_wrapper() {
  PATH="${TMP_DIR}:${PATH}" \
    RUSTC_WRAPPER="/opt/homebrew/bin/sccache" \
    CARGO_BUILD_RUSTC_WRAPPER="/opt/homebrew/bin/sccache" \
    "$@" bash "${ROOT}/scripts/cargo-reliable.sh" --version
}

sandbox_output="$(run_wrapper env CODEX_SANDBOX=seatbelt)"
[[ "${sandbox_output}" == $'RUSTC_WRAPPER=\nCARGO_BUILD_RUSTC_WRAPPER=' ]] || {
  printf 'sandboxed wrapper must bypass sccache; got:\n%s\n' "${sandbox_output}" >&2
  exit 1
}

terminal_output="$(run_wrapper env -u CODEX_SANDBOX)"
[[ "${terminal_output}" == $'RUSTC_WRAPPER=/opt/homebrew/bin/sccache\nCARGO_BUILD_RUSTC_WRAPPER=/opt/homebrew/bin/sccache' ]] || {
  printf 'ordinary wrapper must preserve sccache; got:\n%s\n' "${terminal_output}" >&2
  exit 1
}

printf 'cargo-reliable sandbox contract passed\n'
