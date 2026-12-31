#!/bin/bash
# Run against the installed Mac pair in a fresh home. Use only synthetic prompts.
set -euo pipefail
cd "$(dirname "$0")"
bin="$HOME/.local/bin"
guard="$HOME/.local/share/omp-blood-privacy"
app="$HOME/Applications/Blood Terminal.app"
term="${BTERM:-$app/Contents/MacOS/bterm}"
node="$app/Contents/MacOS/roam-node"
work=$(mktemp -d /private/tmp/blood-native.XXXXXXXX)
trap 'case "$work" in /private/tmp/blood-native.????????) /bin/rm -rf -- "$work";; esac' EXIT
mkdir -p "$work/home/Applications" "$work/bin"
ln -s "$app" "$work/home/Applications/Blood Terminal.app"
ln -s "$node" "$work/bin/node"
cmp "$guard/originals/blood-agent" "$guard/originals/code-agent"
for name in blood-agent code-agent; do
  grep -Fq "omp-blood-privacy/launch $name" "$bin/$name"
  codesign --verify --strict "$guard/originals/$name"
  env -i HOME="$work/home" TMPDIR=/tmp SHELL=/bin/sh LANG=en_US.UTF-8 \
    PATH="$work/bin:/usr/bin:/bin:/usr/sbin:/sbin" \
    TEST_MANAGED_BLOOD=1 BLOOD_AGENT_ROAM_TEST=1 TEST_GUI="${TEST_GUI:-0}" \
    BTERM="$term" HSM_BTERM="$term" AGENT_BIN="$bin/$name" \
    KNOWLEDGE_BIN="$bin/blood-knowledge" SLASHML_BIN="$bin/blood-web" \
    "$node" --test --test-concurrency=1 local-privacy.test.mjs site.test.mjs editor.test.mjs
  cmp "$guard/originals/$name" "$guard/engine/$name"
done
