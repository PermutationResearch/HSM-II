#!/usr/bin/env bash
# The guest's zstd decoder against what the real zstd makes, and against what is
# cut off or changed, with the compiler's checks of every access to memory.
set -euo pipefail
cd "$(dirname "$0")/.."
command -v zstd >/dev/null || { sudo apt-get update -qq && sudo apt-get install -y -qq zstd >/dev/null; }
work=$(mktemp -d -p /var/tmp)
trap 'rm -rf "$work"' EXIT
cc -g -O1 -Wall -fsanitize=address,undefined -fno-sanitize-recover=all -o "$work/unzstd" standin/zstd.c
export ASAN_OPTIONS=exitcode=99 UBSAN_OPTIONS=exitcode=99

cd "$work"
# Layers as they are: programs and their text, then noise, zeros, one byte
# repeated, and nothing at all.
tar -cf files /usr/bin/bash /usr/bin/zstd /usr/include /usr/share/common-licenses 2>/dev/null
head -c 3000000 /dev/urandom >noise
head -c 20000000 /dev/zero >zeros
printf a >one
: >none
# The same far apart, which only a long window finds.
{ head -c 4000000 /dev/urandom >half && cat half noise half >far; }

same() { ./unzstd <"$1" >out && cmp -s out "$2" || { echo "FAIL $1 is not $2"; exit 1; }; }
for file in files noise zeros one none far; do
  for how in -1 -3 -19 "--long=27 -3" "--no-check -3" "--ultra -22"; do
    # shellcheck disable=SC2086
    zstd -q -f $how -o packed "$file"
    same packed "$file"
    # From a pipe, so that no size is told ahead.
    # shellcheck disable=SC2086
    zstd -q $how -c <"$file" >piped
    same piped "$file"
  done
done
echo "ok   what zstd makes at levels 1, 3, 19 and 22, with --long and without checksums"

zstd -q -c one >both && printf '\x50\x2a\x4d\x18\x03\x00\x00\x00abc' >>both && zstd -q -c noise >>both
cat one noise >joined
same both joined
echo "ok   several frames, and one to be skipped"

refused() {
  local code=0
  ./unzstd <"$1" >out 2>why || code=$?
  [ "$code" = 1 ] || { echo "FAIL $2: exit $code"; head -c 2000 why; exit 1; }
}
zstd -q -f -3 -o packed files
size=$(stat -c %s packed)
for cut in 2 4 5 6 9 12 100 1000 $((size / 2)) $((size - 5)) $((size - 1)); do
  head -c "$cut" packed >bad
  refused bad "cut at $cut"
done
printf 'not zstd at all' >bad && refused bad "other bytes"
cp packed bad && printf '\x00\x00\x00\x00' | dd of=bad bs=1 seek=$((size - 4)) conv=notrunc status=none && refused bad "a wrong checksum"
printf 'x' >dictionary-bytes
# A frame that asks for a window of 256 MiB, and one for a dictionary.
printf '\x28\xb5\x2f\xfd\x00\x90\x01\x00\x00' >bad && refused bad "a window too large"
grep -q "128 MiB" why
printf '\x28\xb5\x2f\xfd\x01\x00\x07\x01\x00\x00' >bad && refused bad "a dictionary"
grep -q dictionary why
echo "ok   cut off, wrong, too large and with a dictionary are refused"

# Bytes changed at random, in frames of each kind, without checksums so that the
# decoder goes on as far as it can. It may give anything, and only must not stray.
for how in -1 -19; do
  head -c 300000 files >part
  zstd -q -f $how --no-check -o small part
  size=$(stat -c %s small)
  for i in $(seq 1500); do
    cp small bad
    for _ in 1 2 3; do
      printf '%b' "\\x$(printf %02x $((RANDOM % 256)))" | dd of=bad bs=1 seek=$(((RANDOM * 32768 + RANDOM) % (i % 2 ? size : 300))) conv=notrunc status=none
    done
    code=0
    timeout 20 ./unzstd <bad >out 2>why || code=$?
    [ "$code" -le 1 ] || { echo "FAIL changed bytes $how $i: exit $code"; head -c 3000 why; cp bad /tmp/zstd-bad; exit 1; }
  done
done
echo "ok   3000 changed frames are decoded or refused"
