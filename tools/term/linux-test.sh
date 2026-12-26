#!/usr/bin/env bash
# Builds and tests the terminal on Linux, on a machine that may be thrown away: it
# changes two things there that a Mac does not need. Run in tools/, after nothing:
#   BLOOD_SRC=$HOME/blood-src bash term/linux-test.sh [COMMAND]
set -uo pipefail
[ "$(uname)" = Linux ] || { echo "for a Linux machine only"; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
export HSM_TERM_WORK=${HSM_TERM_WORK:-$HOME/tw}

# The terminal starts commands through zsh, as on a Mac.
# `look` reads databases and records with these, as a Mac has them already.
for p in zsh fish tmux sqlite3 jq perl pdftoppm:poppler-utils ffmpeg yacc:bison /usr/sbin/sshd:openssh-server zbarimg:zbar-tools; do
  command -v ${p%:*} >/dev/null || { sudo apt-get update >/dev/null && sudo apt-get install -y ${p#*:} >/dev/null; }
done

# macOS's own shell is bash 3.2, so the tests run its hooks in one too.
if [ ! -x "$HOME/bash32/bin/bash" ]; then
  (
    mkdir -p /tmp/bash32 && cd /tmp/bash32 &&
      curl -fsSL -o bash.tar.gz https://ftp.gnu.org/gnu/bash/bash-3.2.57.tar.gz &&
      echo "3fa9daf85ebf35068f090ce51283ddeeb3c75eb5bc70b1a4a7cb05868bfe06a4  bash.tar.gz" | sha256sum -c --quiet && tar xzf bash.tar.gz && cd bash-3.2.57 &&
      CC='gcc -std=gnu89 -w' CC_FOR_BUILD='gcc -std=gnu89 -w' ./configure --prefix="$HOME/bash32" --without-bash-malloc >/dev/null &&
      make >/dev/null 2>&1 && make install >/dev/null 2>&1
  ) || echo "bash 3.2 could not be built"
fi
export BT_BASH32=$HOME/bash32/bin/bash

# Luau, for the plugins written in it: its own release, checked by its digest.
if [ ! -x "$HOME/luau/luau" ]; then
  (
    mkdir -p "$HOME/luau" && cd "$HOME/luau" &&
      curl -fsSL -o luau.zip https://github.com/luau-lang/luau/releases/download/0.751/luau-ubuntu.zip &&
      echo "5078ded062b0fbc9a9250974b4bcaa6cd10886c24ca4cefa75ef6ab6bd4af1e9  luau.zip" | sha256sum -c --quiet &&
      python3 -c 'import zipfile; zipfile.ZipFile("luau.zip").extractall()' && chmod +x luau
  ) || echo "luau could not be fetched"
fi
[ -x "$HOME/luau/luau" ] && export LUAU_DIR=$HOME/luau

# Debian keeps some kernel headers behind links, which Blood refuses.
for l in $(find /usr/include -type l); do
  t=$(readlink -f "$l")
  case $t in /usr/include/*) ;; *) sudo rm "$l" && sudo cp -rL "$t" "$l" ;; esac
done

# The first build stops at keep, after it has laid the sources out.
bash "$here/build.sh" >/tmp/prepare.log 2>&1
cd "$HSM_TERM_WORK" || exit 1

# The program as a Mac would compile it, as far as that goes without one.
failed=0
for p in bterm keep look; do
  blood build "$p.main" --emit ir --target aarch64-apple-darwin --all-errors -o "/tmp/$p-mac.ll" 2>&1 | tail -5 || failed=1
done

# keep hears of ended programs and resized windows through macOS's kqueue. Here a
# resized window is heard through signalfd instead, and a program's end when its
# terminal closes. Only the window that shows asks for resizes, and it starts no
# programs afterwards, so the signal it holds back is inherited by none.
# Skip the patch when keep already watches Linux with signalfd.
if ! grep -q 'std.os.linux()' keep/wire.blood; then
python3 - <<'PY'
import re
p = "keep/wire.blood"
s = open(p).read()
bell = """    if number != 28u64 { return -1i32 }
    let held = std.sys.SigSet { words: [0u64; 16] }
    held.words[0u64] = 134217728u64
    let was = std.sys.SigSet { words: [0u64; 16] }
    let _ = std.sys.ProcSys.sigmask(0i32, mut held, mut was)
    let got = try std.os.EpollSys.signalfd(-1i32, held, 2048i32 | 524288i32)
    match got { .Ok(fd) => fd, .Err(_) => -1i32 }"""
hush = """    let told = std.os.SignalfdSiginfo { words: [0u32; 32] }
    let got = try std.os.EpollSys.signalfd_read(kq, mut told, 128u64)
    got is .Ok(n) && n > 0i64"""
for name, body, asks in (("bell", bell, "std.sys.ProcSys, std.os.EpollSys"), ("hush", hush, "std.os.EpollSys")):
    s = re.sub(rf"(priv fn {name}\(.*needs \{{ )std\.os\.KqueueSys( \}}.*\{{\n)(?:    .*\n|\n)*?\}}\n", lambda m: m[1] + asks + m[2] + body + "\n}\n", s)
open(p, "w").write(s)
# Whoever provides the one provides the others.
for p, line in (("keep/wire.blood", "pub bundle Keep = {"), ("keep/main.blood", "provide { std.os.Libc,")):
    s = open(p).read()
    s = s.replace(line, line + " std.sys.ProcSys, std.os.EpollSys,", 1)
    open(p, "w").write(s)
PY
fi

if [ -n "${1:-}" ]; then eval "$1"; exit; fi
for p in bterm keep look; do blood test "$p" 2>&1 | tail -15 || failed=1; done
blood build bterm.main -o bterm && blood build keep.main -o keep/keep && blood build look.main -o look/look || exit 1
mkdir -p app && cp bterm keep/keep look/look app/
# One file at a time: look and ctl both drive keep, and a file of ctl tests
# takes more than three minutes on this machine.
BTERM=$PWD/app/bterm KEEP_BIN=$PWD/app/keep LOOK_BIN=$PWD/app/look node --test --test-concurrency=1 --test-timeout=600000 "$here"/../look/*.test.mjs || failed=1
BTERM=$PWD/app/bterm KEEP_BIN=$PWD/app/keep LOOK_BIN=$PWD/app/look node --test --test-concurrency=1 --test-timeout=600000 "$here"/ctl.test.mjs || failed=1
exit $failed
