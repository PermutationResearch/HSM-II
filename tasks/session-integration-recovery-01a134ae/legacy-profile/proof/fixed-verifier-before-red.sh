#!/bin/sh
# Release-build authority for the explicitly named legacy profile, never runtime input.
set -eu
release_commit=${1:?expected full release commit}
project=${2:?expected project directory}
manifest=${3:?expected output manifest}
case "$release_commit" in *[!0-9a-f]*|'') echo 'release commit must be a full Git SHA' >&2; exit 1 ;; esac
[ "${#release_commit}" = 40 ] || exit 1
verification_repo=$(mktemp -d)
trap 'rm -rf "$verification_repo"' EXIT HUP INT TERM
git -C "$verification_repo" init --quiet
git -C "$verification_repo" remote add origin https://github.com/PermutationResearch/HSM-II.git
git -C "$verification_repo" fetch --quiet --no-tags origin main
published_main=$(git -C "$verification_repo" rev-parse FETCH_HEAD)
git -C "$verification_repo" cat-file -e "$release_commit^{commit}"
git -C "$verification_repo" merge-base --is-ancestor "$release_commit" "$published_main"
mkdir "$verification_repo/published"
git -C "$verification_repo" archive "$release_commit" migrations migration_profiles/legacy493 |
  tar -x -C "$verification_repo/published"
for directory in migrations migration_profiles/legacy493; do
  diff -r "$verification_repo/published/$directory" "$project/$directory" >/dev/null || {
    echo 'profile build inputs differ from the published release commit' >&2; exit 1;
  }
done
emit_source() {
  source=$1
  [ -f "$project/$source" ] && [ ! -L "$project/$source" ] || {
    echo 'profile publication source must be a regular file' >&2; exit 1;
  }
  checksum=$(sha384sum "$project/$source")
  printf 'source\t%s\t%s\n' "$source" "${checksum%% *}"
}
{
  printf 'hsm.company_os.migration_profile_release.v1\nprofile\tlegacy493-v1\nrelease_commit\t%s\npublished_main\t%s\n' "$release_commit" "$published_main"
  for migration in "$project"/migrations/*.sql; do
    file=$(basename "$migration")
    version=${file%%__*}
    case "$version" in *[!0-9]*|'') exit 1 ;; esac
    [ "$version" != 20261013010000 ] || continue
    emit_source "migrations/$file"
  done
  for file in 20261013010000__desktop_agent_assignment_scope.sql \
              20261013020200__company_erasure_outbox.sql \
              20261007150000__agent_app_sessions.sql \
              20261008030000__human_crm_capture_agent_exchange.sql \
              baseline-0001-0250.tsv baseline-0251-0493.tsv canonical-backfills.tsv overrides.tsv; do
    emit_source "migration_profiles/legacy493/$file"
  done
} > "$manifest"
