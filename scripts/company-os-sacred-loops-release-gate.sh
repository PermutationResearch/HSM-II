#!/usr/bin/env bash
# Market-readiness "Sacred loops" gate.
#
# The sacred-loop suite seeds throwaway companies, so a release report may only
# record it from the isolated five-role release lane, never from a database this
# run already treats as operating. This gate resolves the five lane URLs the
# release-lane recipe would export, proves they name one target that no
# inherited lane URL names, and then delegates to the one guarded entrypoint,
# scripts/company-os-release-lane-proof.sh. It reads no database itself; the
# proof's own preflight still proves zero operating companies before seeding.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
LANES=(
  HSM_COMPANY_OS_DATABASE_URL
  HSM_COMPANY_OS_MIGRATION_DATABASE_URL
  HSM_COMPANY_OS_EXECUTOR_DATABASE_URL
  HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL
  HSM_COMPANY_OS_READ_ONLY_DATABASE_URL
)

fail() {
  printf 'sacred-loops release gate: %s\n' "$1" >&2
  exit 1
}

# Print host:port/database for a postgres URL, folding loopback aliases and
# making the default port explicit, so two spellings of one server compare equal.
database_target() {
  local pattern='^postgres(ql)?://([^@/?#]*@)?(\[[^]]+\]|[^:/?#]+)(:([0-9]+))?/([^/?#]+)([?#].*)?$'
  [[ "$1" =~ $pattern ]] || return 1
  local host="${BASH_REMATCH[3]}"
  local port="${BASH_REMATCH[5]:-5432}"
  local database="${BASH_REMATCH[6]}"
  case "$host" in
    localhost | "[::1]") host=127.0.0.1 ;;
  esac
  printf '%s:%s/%s\n' "$host" "$((10#$port))" "$database"
}

if [[ "${HSM_RELEASE_LANE_RUN:-0}" != "1" ]]; then
  fail "sacred-loop evidence comes only from the isolated release lane; set HSM_RELEASE_LANE_RUN=1 and the five HSM_RELEASE_LANE_*_PASSWORD_URLENCODED inputs (docs/company-os/RELEASE_CANDIDATE_V1.md)"
fi

# Every lane URL inherited from the caller names a database this run already
# uses: market readiness exports the one its ledger-integrity gates audit.
operating_targets="|"
for lane in "${LANES[@]}"; do
  value="${!lane:-}"
  [[ -n "$value" ]] || continue
  target="$(database_target "$value")" ||
    fail "${lane} is not a parseable postgres://host[:port]/database URL, so the release lane cannot be proven distinct from it"
  operating_targets="${operating_targets}${target}|"
done
if [[ "$operating_targets" == "|" ]]; then
  fail "no operating database URL is set; run this gate from scripts/company-os-market-readiness.sh, which names the database its ledger gates audit"
fi

# Resolve the release lanes in a child shell so the recipe's exports never leak
# into this one. The recipe refuses missing or malformed inputs, duplicate login
# principals, split targets, and the operating database name.
# shellcheck disable=SC2016 # expanded by the child shell
resolve_lanes='set -euo pipefail
source "$1"
shift
for lane in "$@"; do printf "%s\n" "${!lane}"; done'
if ! release_lanes="$(bash --noprofile --norc -c "$resolve_lanes" release-lane \
  "$ROOT/config/company-os-isolated-release-lane.env" "${LANES[@]}")"; then
  fail "the isolated release-lane recipe refused its inputs"
fi

release_target=""
lane_count=0
while IFS= read -r url; do
  target="$(database_target "$url")" || fail "the release-lane recipe produced an unparseable lane URL"
  if [[ -z "$release_target" ]]; then
    release_target="$target"
  elif [[ "$target" != "$release_target" ]]; then
    fail "all five release lanes must resolve to one database; found ${release_target} and ${target}"
  fi
  lane_count=$((lane_count + 1))
done <<<"$release_lanes"

if [[ "$lane_count" -ne "${#LANES[@]}" ]]; then
  fail "expected ${#LANES[@]} release lanes but resolved ${lane_count}"
fi
if [[ "$operating_targets" == *"|${release_target}|"* ]]; then
  fail "release lane ${release_target} is a database this run already names as operating; refusing to seed fixtures there"
fi

printf 'sacred-loops release gate: isolated target %s on all five lanes\n' "$release_target"
exec bash "$ROOT/scripts/company-os-release-lane-proof.sh"
