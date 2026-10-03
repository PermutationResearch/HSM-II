#!/bin/sh
# The image build, not an operator-supplied manifest, proves publication.
set -eu
release_commit=${1:?expected full release commit}
migrations_dir=${2:?expected migrations directory}
manifest=${3:?expected output manifest}
case "$release_commit" in *[!0-9a-f]*|'') echo 'release commit must be a full Git SHA' >&2; exit 1 ;; esac
[ "${#release_commit}" = 40 ] || { echo 'release commit must be a full Git SHA' >&2; exit 1; }
verification_repo=$(mktemp -d)
trap 'rm -rf "$verification_repo"' EXIT HUP INT TERM
git -C "$verification_repo" init --quiet
# Fixed release authority. No caller-provided URL or local remote-tracking ref.
git -C "$verification_repo" remote add origin https://github.com/PermutationResearch/HSM-II.git
git -C "$verification_repo" fetch --quiet --no-tags origin main
published_main=$(git -C "$verification_repo" rev-parse FETCH_HEAD)
git -C "$verification_repo" cat-file -e "$release_commit^{commit}" 2>/dev/null || {
  echo 'release commit is not published on canonical origin/main' >&2; exit 1;
}
git -C "$verification_repo" merge-base --is-ancestor "$release_commit" "$published_main" || {
  echo 'release commit is not published on canonical origin/main' >&2; exit 1;
}
mkdir "$verification_repo/published"
git -C "$verification_repo" archive "$release_commit" migrations | tar -x -C "$verification_repo/published"
# Compare sets and bytes, rejecting extra, deleted, modified and symlink SQL.
diff -r "$verification_repo/published/migrations" "$migrations_dir" >/dev/null || {
  echo 'build migrations differ from the published release commit' >&2; exit 1;
}
{
  printf 'hsm.company_os.migration_release.v1\nrelease_commit\t%s\npublished_main\t%s\n' "$release_commit" "$published_main"
  for migration in "$migrations_dir"/*.sql; do
    [ -f "$migration" ] && [ ! -L "$migration" ] || { echo 'migration must be a regular file' >&2; exit 1; }
    file=$(basename "$migration")
    version=${file%%__*}
    case "$version" in *[!0-9]*|'') echo 'invalid migration version' >&2; exit 1 ;; esac
    checksum=$(sha384sum "$migration")
    printf 'migration\t%s\t%s\t%s\n' "$version" "$file" "${checksum%% *}"
  done
} > "$manifest"
