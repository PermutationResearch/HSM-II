#!/usr/bin/env bash
# Builds and tests the terminal on Linux, on a machine that may be thrown away: it
# changes two things there that a Mac does not need. Run in tools/, after nothing:
#   BLOOD_SRC=$HOME/blood-src bash term/linux-test.sh [COMMAND]
set -uo pipefail
[ "$(uname)" = Linux ] || { echo "for a Linux machine only"; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
export HSM_TERM_WORK=${HSM_TERM_WORK:-$HOME/tw}

# The full suite drives a real Agent in the native composer. Fail before
# provisioning the machine if this integration cannot be exercised.
if [ -z "${1:-}" ]; then
  export AGENT_BIN=${AGENT_BIN:-$here/../agent/agent}
  [[ $AGENT_BIN = /* && -x $AGENT_BIN ]] || {
    echo "Set AGENT_BIN to an absolute path to the built Blood agent" >&2
    exit 2
  }
fi

# The terminal starts commands through zsh, as on a Mac.
# `look` reads databases and records with these, as a Mac has them already.
missing=()
# Building Bash 3.2 needs a working C compiler, libc development files and make.
if ! command -v gcc >/dev/null || ! command -v make >/dev/null ||
  ! printf 'int main(void) { return 0; }\n' | gcc -x c - -o /dev/null 2>/dev/null; then
  missing+=(build-essential)
fi
for p in patch zsh fish tmux sqlite3 jq perl lsof pdftoppm:poppler-utils ffmpeg lua:lua5.4 yacc:bison /usr/sbin/sshd:openssh-server zbarimg:zbar-tools; do
  command -v "${p%:*}" >/dev/null || missing+=("${p#*:}")
done
missing+=(libwayland-dev libfreetype-dev libharfbuzz-dev libfontconfig-dev libxkbcommon-dev libxcb1-dev mesa-vulkan-drivers libvulkan1 fonts-dejavu-core curl unzip ncurses-bin python3 util-linux)
if (( ${#missing[@]} )); then
  sudo apt-get update >/dev/null && sudo apt-get install -y "${missing[@]}" >/dev/null || exit 1
fi

# Blood's no-header Linux host can drive a PTY, but cannot render a PNG.
# Install the same v29 ABI on both Linux architectures. Mesa supplies a
# CPU Vulkan driver when the disposable machine has no GPU.
arch=$(uname -m)
case "$arch" in
  x86_64) digest=95a4d90c071005a98d03eab348beaa6b07e16eb00d1dcdb9f8348f75eb97ec5a ;;
  aarch64) digest=015fcdf1dbae82e614a783cc38017e5399ae0927a889fe9b69c9b664bc61b47a ;;
  *) echo "No tested wgpu-native package for $arch" >&2; exit 1 ;;
esac
set -e
(
  work=$(mktemp -d)
  trap 'rm -rf "$work"' EXIT
  cd "$work"
  curl -fsSL "https://github.com/gfx-rs/wgpu-native/releases/download/v29.0.1.1/wgpu-linux-$arch-release.zip" -o wgpu.zip
  echo "$digest  wgpu.zip" | sha256sum -c -
  unzip -q wgpu.zip 'include/webgpu/*.h' lib/libwgpu_native.so
  sudo install -d /usr/local/include/webgpu
  sudo install -m 644 include/webgpu/*.h /usr/local/include/webgpu/
  sudo install -m 755 lib/libwgpu_native.so /usr/local/lib/
  sudo ldconfig
)
set +e
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-$(mktemp -d)}

# macOS's own shell is bash 3.2, so the tests run its hooks in one too.
if [ ! -x "$HOME/bash32/bin/bash" ]; then
  # Bash 3.2 predates AArch64. Use Debian's platform probes on newer hosts.
  if [ ! -f /usr/share/misc/config.guess ] || [ ! -f /usr/share/misc/config.sub ]; then
    sudo apt-get update >/dev/null && sudo apt-get install -y autotools-dev >/dev/null
  fi
  (
    mkdir -p /tmp/bash32 && cd /tmp/bash32 &&
      curl -fsSL -o bash.tar.gz https://ftp.gnu.org/gnu/bash/bash-3.2.57.tar.gz &&
      echo "3fa9daf85ebf35068f090ce51283ddeeb3c75eb5bc70b1a4a7cb05868bfe06a4  bash.tar.gz" | sha256sum -c --quiet && tar xzf bash.tar.gz && cd bash-3.2.57 &&
      cp /usr/share/misc/config.guess /usr/share/misc/config.sub support/ &&
      CC='gcc -std=gnu89 -w' CC_FOR_BUILD='gcc -std=gnu89 -w' ./configure --prefix="$HOME/bash32" --without-bash-malloc >/dev/null &&
      make >/dev/null 2>&1 && make install >/dev/null 2>&1
  ) || echo "bash 3.2 could not be built"
fi
export BT_BASH32=$HOME/bash32/bin/bash

# Luau, for the plugins written in it: its own release, checked by its digest.
if [ "$(uname -m)" = x86_64 ] && [ ! -x "$HOME/luau/luau" ]; then
  (
    mkdir -p "$HOME/luau" && cd "$HOME/luau" &&
      curl -fsSL -o luau.zip https://github.com/luau-lang/luau/releases/download/0.751/luau-ubuntu.zip &&
      echo "5078ded062b0fbc9a9250974b4bcaa6cd10886c24ca4cefa75ef6ab6bd4af1e9  luau.zip" | sha256sum -c --quiet &&
      python3 -c 'import zipfile; zipfile.ZipFile("luau.zip").extractall()' && chmod +x luau
  ) || echo "luau could not be fetched"
fi
[ -x "$HOME/luau/luau" ] && export LUAU_DIR=$HOME/luau

# Debian keeps some kernel headers behind links, which Blood refuses.
while IFS= read -r -d '' link; do
  target=$(readlink -e "$link") || continue
  case $target in /usr/include/*) continue ;; esac
  sudo rm "$link" && sudo cp -rL "$target" "$link" || exit 1
done < <(find /usr/include -type l -print0)

# Custom commands control their own builds. The full suite exercises the
# Linux installer in the disposable workspace, away from the user's PATH.
if [ -n "${1:-}" ]; then
  bash "$here/build.sh" --prepare || exit 1
else
  INSTALL_DIR="$HSM_TERM_WORK/app" bash "$here/build.sh" --install || exit 1
fi
cd "$HSM_TERM_WORK" || exit 1

# The program as a Mac would compile it, as far as that goes without one.
failed=0
for p in bterm keep look; do
  blood build "$p.main" --emit ir --target aarch64-apple-darwin --all-errors -o "/tmp/$p-mac.ll" 2>&1 | tail -5 || failed=1
done

if [ -n "${1:-}" ]; then
  eval "$1" || exit $?
  exit "$failed"
fi
for p in bterm keep look; do blood test "$p" 2>&1 | tail -15 || failed=1; done
for p in bterm keep look; do
  test -x "app/$p" || { echo "missing installed binary: app/$p"; exit 1; }
done
# Exercise a slow, fragmented response from a private fixture socket.
(cd "$here/../keep" && KEEP_BIN="$HSM_TERM_WORK/app/keep" python3 -m unittest \
  test_keep.Keep.test_show_reads_a_slow_screen_in_many_pieces) || failed=1

# One file at a time: look and ctl both drive keep, and a file of ctl tests
# takes more than three minutes on this machine.
BTERM=$PWD/app/bterm KEEP_BIN=$PWD/app/keep LOOK_BIN=$PWD/app/look node --test --test-reporter="$here/../ci/reporter.mjs" --test-concurrency=1 --test-timeout=600000 "$here"/../look/*.test.mjs || failed=1
BTERM=$PWD/app/bterm KEEP_BIN=$PWD/app/keep LOOK_BIN=$PWD/app/look node --test --test-reporter="$here/../ci/reporter.mjs" --test-concurrency=1 --test-timeout=600000 \
  "$here"/ctl.test.mjs "$here"/omp.test.mjs "$here"/report.test.mjs "$here"/release.test.mjs \
  "$here"/film-edit.test.mjs "$here"/limits_scope.test.mjs "$here"/plugin-runtime.test.mjs || failed=1
exit $failed
