#!/usr/bin/env bash
# Install suite-specific tools outside the checkout. Both tests use the real
# public dependency and the inventory rejects a skipped test.
set -euo pipefail

tools=$(mktemp -d "${RUNNER_TEMP:?}/python-tools.XXXXXXXX")
download() {
  curl --proto '=https' --proto-redir '=https' -fsSL "$1" -o "$tools/archive"
  echo "$2  $tools/archive" | shasum -a 256 -c -
}

case "${1:?expected Python suite ID}" in
  python:tests:unittest)
    download https://codeload.github.com/arnaudbellemare/ai-history-kit/tar.gz/6561de32421676e42d452fb914b1d40b7320004d \
      13c1516d2f4d77ba9c0e7fc4d1a5eab0d5ecbeede6f86bf9e74f65734f327197
    tar -xzf "$tools/archive" --strip-components=1 -C "$tools"
    test -f "$tools/aihistory/adapters/claude_code.py"
    test -f "$tools/aihistory/adapters/codex.py"
    echo "AIHISTORY_KIT=$tools" >> "${GITHUB_ENV:?}"
    ;;
  python:integrations/tern-spotifast:unittest)
    test "$(uname -sm)" = "Darwin arm64"
    download https://github.com/stencil-hq/tern/releases/download/v1.0.3/Tern-1.0.3-macos-arm64.zip \
      7beb34493531825ff0dc9ac22446bf8112b3f10e4acb3cb3fe09b233d989be4b
    ditto -x -k "$tools/archive" "$tools"
    bin="$tools/Tern.app/Contents/MacOS"
    test -x "$bin/tern"
    echo "$bin" >> "${GITHUB_PATH:?}"
    echo "TERN_TEST_HEADLESS=1" >> "${GITHUB_ENV:?}"
    ;;
  *)
    echo "Unexpected Python suite: $1" >&2
    exit 1
    ;;
esac
