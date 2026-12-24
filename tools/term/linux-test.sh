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
for p in zsh fish sqlite3 jq perl pdftoppm:poppler-utils ffmpeg; do
  command -v ${p%:*} >/dev/null || { sudo apt-get update >/dev/null && sudo apt-get install -y ${p#*:} >/dev/null; }
done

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
# program's end is still heard when its terminal closes.
python3 - <<'PY'
import re
p = "keep/wire.blood"
s = open(p).read()
for name, body in (("bell", "-1i32"), ("hush", "false")):
    s = re.sub(rf"(priv fn {name}\(.*\{{\n)(?:    .*\n|\n)*?\}}\n", rf"\g<1>    {body}\n}}\n", s)
open(p, "w").write(s)
PY

if [ -n "${1:-}" ]; then eval "$1"; exit; fi
for p in bterm keep look; do blood test "$p" 2>&1 | tail -15 || failed=1; done
blood build bterm.main -o bterm && blood build keep.main -o keep/keep && blood build look.main -o look/look || exit 1
mkdir -p app && cp bterm keep/keep look/look app/
BTERM=$PWD/app/bterm KEEP_BIN=$PWD/app/keep LOOK_BIN=$PWD/app/look node --test --test-timeout=60000 "$here"/ctl.test.mjs "$here"/../look/*.test.mjs || failed=1
exit $failed
