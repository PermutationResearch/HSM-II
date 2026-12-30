#!/usr/bin/env bash
# Standalone Company OS C/C++ programs on Apple silicon. Only setup uses the network.
set -euo pipefail
version=0.5.6
dir=$HOME/hsm-stack/ftlc/$version
host=$dir/ftlc-a64-macos
guest=$dir/ftlc-a64-linux

usage() {
  echo 'Usage: tools/ftlc.sh setup | build SOURCE... -o OUTPUT | run SOURCE [ARG...]'
}

if [[ $(uname -sm) != "Darwin arm64" ]]; then
  echo "Company OS FTLC needs an Apple silicon Mac" >&2
  exit 1
fi

fetch() {
  local name=$1 sha=$2
  if [[ -f $dir/$name ]] && (cd "$dir" && echo "$sha  $name" | shasum -a 256 -c -); then
    chmod 755 "$dir/$name"
    return
  fi
  curl -fsSL --proto '=https' "https://github.com/rysana-os/ftlc/releases/download/$version/$name" -o "$name"
  echo "$sha  $name" | shasum -a 256 -c -
  chmod 755 "$name"
  mv "$name" "$dir/$name"
}

case ${1:-} in
  setup)
    mkdir -p "$dir"
    tmp=$(mktemp -d "$dir/setup.XXXXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    cd "$tmp"
    fetch ftlc-a64-macos 5bf019b20896358ac36f19d1e0580f0b9d63429aeb6557055ae8f5d8597cb968
    fetch ftlc-a64-linux 9345ec767622d87376f493a3b3bdda6f092770faba1b37741231d622479720ea
    "$host" --version
    ;;
  build)
    shift
    [[ $# -gt 0 ]] || { usage >&2; exit 2; }
    [[ -x $host ]] || { echo 'Run tools/ftlc.sh setup first' >&2; exit 1; }
    export FTLC_CACHE_DIR="$dir/cache"
    exec "$host" --cache "$@"
    ;;
  run)
    shift
    [[ $# -gt 0 && -f $1 ]] || { usage >&2; exit 2; }
    case $1 in
      *.c|*.cpp|*.cc|*.cxx) source=/work/main.${1##*.} ;;
      *) echo 'Expected a single .c, .cpp, .cc or .cxx file' >&2; exit 2 ;;
    esac
    [[ -x $guest ]] || { echo 'Run tools/ftlc.sh setup first' >&2; exit 1; }
    # Keep the checkout and the host cache outside the read-only share.
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    cp "$guest" "$tmp/ftlc"
    cat < "$1" > "$tmp/${source##*/}"
    shift
    "${MICROVM_BIN:-microvm}" run --dir "$tmp" --seconds 30 -- /work/ftlc run "$source" "$@"
    ;;
  -h|--help) usage ;;
  *) usage >&2; exit 2 ;;
esac
