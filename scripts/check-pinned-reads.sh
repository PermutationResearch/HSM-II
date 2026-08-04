#!/usr/bin/env bash
# Fail CI when a module that mediates agent-writable files reads a path with a
# raw filesystem API instead of the identity-pinned helper
# (bead hsm-invariant-grep-ratchets-sqeo, ratchet 1).
#
# `read_pinned_bounded_bytes` (vcs_backend.rs) opens with O_NOFOLLOW, runs the
# regular-file and size checks on fstat OF THAT DESCRIPTOR, and bounds the read
# from the same descriptor. A raw `fs::read` / `fs::read_to_string` /
# `File::open` on an agent-writable path is a symlink-swap primitive: the agent
# controls the file, so it controls what the broker actually opens. The rule
# existed in prose; this makes it mechanical for the modules where it applies.
#
# Scope: production code (everything before the first `#[cfg(test)]`) of the
# modules that mediate agent-writable control/workspace files. Broker-private
# paths inside those modules that legitimately need a raw read must be
# allowlisted here BY CONTENT (a string from the same statement), so the
# exemption dies with the code it describes instead of rotting as a line number.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

MODULES=(
  "src/company_os/vcs_backend.rs"
  "src/company_os/vcs_broker.rs"
  "src/company_os/vcs_broker/wire_protocol.rs"
  "src/company_os/vcs_broker/workspace_clone.rs"
  "src/company_os/agent_file_leases.rs"
)
# Tests inject fixture modules (absolute paths, one per line).
if [[ -n "${HSM_PINNED_READ_MODULES:-}" ]]; then
  MODULES=()
  while IFS= read -r module; do
    [[ -n "$module" ]] && MODULES+=("$module")
  done <<< "$HSM_PINNED_READ_MODULES"
fi

# Raw path-based read APIs. `OpenOptions::new()` stays allowed: it is the
# primitive the pinned helper itself is built from (with .custom_flags).
FORBIDDEN='(std::fs::read\(|std::fs::read_to_string\(|[^_a-z]fs::read\(|[^_a-z]fs::read_to_string\(|File::open\()'

# Content-anchored exemptions: one grep -v pattern per known site, each with a
# reason. Adding an entry requires justifying why the path is broker-private
# or why the debt is tracked elsewhere.
ALLOW=(
  # vcs_broker review hashing reads workspace files after a symlink_metadata
  # check — a check-then-open TOCTOU on agent-writable content. Known debt,
  # tracked in hsm-vcs-broker-hardening-followups-mdo; new sites must not
  # copy it.
  "VCS broker review file"
  # workspace_clone's diff enumerator pins identity INLINE: after File::open
  # it re-reads metadata from the open descriptor and refuses on any dev/ino
  # mismatch with the symlink_metadata pre-check ("content changed during
  # clone diff"), which is the same fstat-on-fd guarantee the helper gives.
  "VCS broker clone diff file failed"
)

VIOLATIONS=0
for module in "${MODULES[@]}"; do
  [[ -f "$module" ]] || continue
  # Production prefix: the test module convention places `#[cfg(test)]` last.
  production="$(sed -n '1,/#\[cfg(test)\]/p' "$module")"
  matches="$(printf '%s\n' "$production" | grep -nE "$FORBIDDEN" || true)"
  [[ -n "$matches" ]] || continue
  while IFS= read -r line; do
    allowed=0
    for pattern in "${ALLOW[@]}"; do
      # The exemption string may live on an adjacent line of the same
      # statement; check a three-line window around the match.
      n="${line%%:*}"
      window="$(printf '%s\n' "$production" | sed -n "$((n > 1 ? n - 1 : 1)),$((n + 2))p")"
      if printf '%s' "$window" | grep -qF "$pattern"; then
        allowed=1
        break
      fi
    done
    if [[ "$allowed" -eq 0 ]]; then
      VIOLATIONS=$((VIOLATIONS + 1))
      echo "pinned-read violation: $module:$line"
    fi
  done <<< "$matches"
done

if [[ "$VIOLATIONS" -gt 0 ]]; then
  echo "Raw filesystem reads in agent-writable-file mediators must go through" >&2
  echo "read_pinned_bounded_bytes (O_NOFOLLOW + fstat-on-fd + bounded read)," >&2
  echo "or carry a content-anchored allowlist entry in this script with a reason." >&2
  exit 1
fi
echo "OK: agent-writable-file mediators read through the pinned helper"
