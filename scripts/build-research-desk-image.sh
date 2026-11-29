#!/usr/bin/env bash
# Builds the hosted Research Chat desk image (web/market-desk/research/hosted.Dockerfile) from one commit's tracked
# files: web/market-desk and web/research without their tests. Nothing from the working tree reaches the build, so
# uncommitted edits, node_modules and local secrets cannot end up in the image.
#
#   scripts/build-research-desk-image.sh [commit] [tag]
#     commit  default HEAD
#     tag     default research-desk:<short commit>
#
# Needs a running Docker engine. Prints the tag it built.
set -euo pipefail

ref="${1:-HEAD}"
root="$(git rev-parse --show-toplevel)"
commit="$(git -C "$root" rev-parse --verify "${ref}^{commit}")"
tag="${2:-research-desk:${commit:0:12}}"

context="$(mktemp -d)"
trap 'rm -rf "$context"' EXIT

git -C "$root" archive "$commit" -- web/market-desk web/research \
  ':(exclude)web/market-desk/tests' ':(exclude)web/research/tests' | tar -x -C "$context"

docker build --pull \
  --label "org.opencontainers.image.revision=$commit" \
  -f "$context/web/market-desk/research/hosted.Dockerfile" \
  -t "$tag" \
  "$context" >&2

echo "$tag"
