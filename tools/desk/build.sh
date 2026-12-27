#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
if (( $# == 0 )); then set -- build -o desk; fi
if [[ $(uname -s) != Linux ]]; then exec blood "$@"; fi
here=$PWD
if [[ $1 == --prepare ]]; then
  if [[ $# != 2 || ! -f /usr/include/wayland-client.h ]]; then
    echo "usage: ./build.sh --prepare NEW_DIR (requires Linux graphics headers)" >&2
    exit 2
  fi
  mkdir -- "$2"
  work=$(cd "$2" && pwd)
else
  work=$(mktemp -d)
  trap 'rm -rf "$work"' EXIT
fi
# The 0.0.23 Linux UI host emits .deplibs via assembly when graphics
# headers are present. Use Terminal's explicit linking in a private copy.
if [[ -f /usr/include/wayland-client.h ]]; then
  source_repo=${BLOOD_SRC:-$HOME/hsm-stack/blood-src}
  rev=f3fc22cb0beab5bef698feaf274a7d472deb61af
  git -C "$source_repo" archive "$rev" ':(glob)pkg/ui/*.blood' ':(glob)pkg/ui/*.h' \
    pkg/ui/{app,field,gpu,host,inspect,ios,kit,motion,routing,session,slab,text,window,linux} \
    ':(glob)pkg/ui/mac/*.h' | tar -x -C "$work"
  mv "$work/pkg/ui" "$work/ui"
  mv "$work/ui/app" "$work/app"
  find "$work/ui" "$work/app" -name '*_tests.blood' -delete
  mkdir "$work/desk"
  cp ./*.blood "$work/desk/"
  grep -v '^ *toolchain:' package.blood > "$work/desk/package.blood"
  cd "$work"
  echo 'Workspace { toolchain: "0.0.23", members: ["desk", "app"] }' > workspace.blood
  python3 "$here/../term/linux-ui.py"
  blood pkg lock
  if [[ $1 == --prepare ]]; then exit 0; fi
  case $1 in
    build)
      shift
      args=()
      target=desk
      while (( $# )); do
        if [[ $1 == -o ]]; then target=$2; shift 2; else args+=("$1"); shift; fi
      done
      if [[ $target != /* ]]; then target="$here/$target"; fi
      set -- build desk.main "${args[@]}" -o "$target"
      ;;
    test|check) action=$1; shift; set -- "$action" desk "$@" ;;
  esac
fi
# Debian redirects kernel headers into /usr/lib/linux/uapi, which the
# compiler rejects. Dereference them in a temporary mount only.
run=(blood)
if [[ -d /usr/lib/linux/uapi ]]; then
  cp -a /usr/include "$work/include"
  (
    cd /usr/include
    find . -type l -lname '*/lib/linux/uapi/*' -exec \
      cp --parents --remove-destination -rL -t "$work/include" {} +
  )
  run=(bwrap --die-with-parent --bind / / --dev /dev --ro-bind "$work/include" /usr/include -- blood)
fi
"${run[@]}" "$@"
