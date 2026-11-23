#!/bin/sh
# Parse each staged JavaScript file with `node --check`: a syntax error fails the commit before it reaches the running
# research chat. Check-only; nothing is executed or rewritten.
status=0
for file do
  node --check "$file" || status=1
done
exit "$status"
