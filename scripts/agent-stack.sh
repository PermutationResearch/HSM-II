#!/usr/bin/env bash
# Runs one agent task in its own checkout and leaves a diff to review.
#
#   bash scripts/agent-stack.sh --check "npm test" "Fix the date parser"
#
#   --check CMD    must pass for the run to succeed (required)
#   --dir DIR      source folder (default: the current directory)
#   --rev REV      start from this git revision instead of the working files
#   --budget USD   stop the agent at this spend (default 2)
#   --minutes M    stop the agent after this long (default 30)
#   --model NAME   model for the agent
#
# The agent works in an ovnfs checkout. The omp sandbox extension
# (tools/omp-extensions) lets its shell commands write only there and to the
# temporary folder. omp's own edit tools are outside that sandbox, so you get a
# warning if the source changed during the run. Apply the result yourself with
# the command printed at the end. The checkout is kept, whether or not it passed.
#
# AGENT_STACK_LOOP replaces the agent (default: `oc persist`); it is run in the
# checkout with the task as its only argument. CODE_INDEX_BIN names the index.
set -euo pipefail

die() { echo "agent-stack: $*" >&2; exit 2; }

dir=$PWD check='' budget=2 minutes=30 model='' rev=()
while [ $# -gt 0 ]; do
  case $1 in
    -h | --help) sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//;p;}' "$0"; exit 0 ;;
    --check | --dir | --rev | --budget | --minutes | --model)
      [ $# -ge 2 ] || die "$1 needs a value"
      case $1 in
        --check) check=$2 ;;
        --dir) dir=$2 ;;
        --rev) rev=(--rev "$2") ;;
        --budget) budget=$2 ;;
        --minutes) minutes=$2 ;;
        --model) model=$2 ;;
      esac
      shift 2 ;;
    -*) die "unknown option $1" ;;
    *) break ;;
  esac
done
[ $# -eq 1 ] && [ -n "$1" ] || die 'give the task as one argument (see --help)'
[ -n "$check" ] || die '--check is required: say how to tell that the task is done'
task=$1
# The agent reads an open pipe to its end before it starts, which can be never.
exec </dev/null
dir=$(cd "$dir" && pwd -P)
index=${CODE_INDEX_BIN:-code-index}
for tool in ovnfs node sandbox-exec "$index"; do
  command -v "$tool" >/dev/null || die "$tool is not installed"
done
index=$(command -v "$index")
if [ -z "${AGENT_STACK_LOOP:-}" ]; then
  "${OMP_BIN:-omp}" plugin list 2>/dev/null | grep -q '● company-os-omp-extensions@' ||
    die 'the omp sandbox extension is off: omp plugin install ./tools/omp-extensions'
fi

name=agent-$(date +%Y%m%d-%H%M%S)-$$
reply=$(ovnfs new "$dir" --name "$name" ${rev[@]+"${rev[@]}"} --json)
checkout=$(node -e 'console.log(JSON.parse(process.argv[1]).checkout.path)' "$reply")
echo "checkout: $checkout" >&2

# The agent's sandbox cannot write to the usual index file, so give it a copy.
# The copy keeps the embeddings that were already paid for.
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
usual=${CODE_INDEX_DB:-${XDG_STATE_HOME:-$HOME/.local/state}/code-index/index.sqlite}
[ ! -f "$usual" ] || sqlite3 "$usual" ".backup '$scratch/index.sqlite'"
export CODE_INDEX_DB=$scratch/index.sqlite
"$index" --root "$checkout" sync >&2

# The last matching rule wins, so the checkout stays writable even when it is
# inside the source folder.
profile="(version 1)(allow default)
(deny file-write* (subpath (param \"SOURCE\")))
(allow file-write* (subpath (param \"CHECKOUT\")))"
confined() {
  (cd "$checkout" && sandbox-exec -p "$profile" \
    -D "SOURCE=$dir" -D "CHECKOUT=$checkout" "$@")
}

objective="$task

To find code by meaning, run: '$index' search \"what the code does\"
To find exact text, run: '$index' grep \"text\"
Both cover this checkout and are always up to date."

fingerprint() {
  (cd "$dir" && { git status --porcelain; git diff HEAD
    git ls-files -oz --exclude-standard | xargs -0 shasum; } || true) 2>/dev/null | shasum
}
before=$(fingerprint)

agent=0
if [ -n "${AGENT_STACK_LOOP:-}" ]; then
  confined bash -c "$AGENT_STACK_LOOP \"\$1\"" loop "$objective" || agent=$?
else
  # Not under `confined`: macOS refuses the extension's sandbox inside another one.
  (cd "$checkout" && oc persist --print --budget "$budget" --minutes "$minutes" \
    --verify "$check" ${model:+--model "$model"} "$objective") || agent=$?
fi

# Check again here: the agent's own report is not evidence.
passed=0
confined bash -c "$check" >&2 || passed=$?

ovnfs diff "$name" --patch
{
  echo
  [ "$(fingerprint)" = "$before" ] || echo "WARNING: $dir changed during the run, by the agent or by someone else"
  [ "$agent" -eq 0 ] || echo "agent stopped with exit $agent"
  if [ "$passed" -eq 0 ]; then
    echo "check passed: $check"
    echo "apply:   ovnfs apply $name"
  else
    echo "check FAILED (exit $passed): $check"
  fi
  echo "discard: ovnfs rm $name"
} >&2
[ "$agent" -eq 0 ] && [ "$passed" -eq 0 ]
