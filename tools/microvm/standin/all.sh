#!/usr/bin/env bash
# Runs the parts of `standin/check.sh` side by side, each on a machine of its
# own, and says of each whether it ran to its end. `$MV_RUN` is a command that
# runs the command given to it on a fresh Linux machine, in this folder:
#
#   MV_RUN=/path/to/run-on-a-machine standin/all.sh [PART...]
#
# What each part printed is left in `$MV_LOGS` (a new folder unless said).
set -uo pipefail
: "${MV_RUN:?say in MV_RUN how to run a command on a fresh Linux machine}"
[ $# -gt 0 ] || set -- server clients build provision stores templates interpreter desktop
logs=${MV_LOGS:-$(mktemp -d)}
mkdir -p "$logs"
for part; do
  "$MV_RUN" "standin/check.sh $part 2>&1" >"$logs/$part.log" 2>&1 &
  sleep "${MV_STAGGER:-5}" # two snapshots taken at once can collide
done
wait
bad=0
for part; do
  said=$(grep -F "part $part: ran to its end" "$logs/$part.log" | tail -1)
  case $said in
    *"all passed") echo "$said" ;;
    "") echo "part $part: DID NOT run to its end; see $logs/$part.log"; bad=1 ;;
    *) echo "$said; see $logs/$part.log"; bad=1 ;;
  esac
done
exit $bad
