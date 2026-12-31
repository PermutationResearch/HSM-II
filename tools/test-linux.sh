#!/usr/bin/env bash
# Run in a disposable Linux checkout with Blood installed. No package installation.
# Run the stand-in and terminal separately: both change system settings.
set -euo pipefail
[[ $(uname) == Linux ]] || { echo "Requires a disposable Linux checkout" >&2; exit 2; }
cd "$(dirname "$0")"
reporter="$PWD/ci/reporter.mjs"
export PATH="$HOME/.blood/bin:$PATH"
logs=${BLOOD_TEST_LOGS:-$(mktemp -d)}
mkdir -p "$logs"
logs=$(cd "$logs" && pwd)
echo "Logs: $logs"
[ "$#" -gt 0 ] || set -- core
for part; do
  case "$part" in
    core|checkout|agent|issues|relay|browser|desktop|extended|desk|code-index|flywheel|e2b|durable-js|abhost) ;;
    *) echo "Unknown suite: $part" >&2; exit 2 ;;
  esac
done

# Preserve every result, including a partially written log on timeout.
failed=0
run() {
  local name=$1 status=0 limit=600
  # The ARM64 agent build alone takes just over ten minutes on a cold guest.
  if [ "$name" = agent-build ]; then limit=1200; fi
  shift
  printf '%s ' "$name"
  printf '%q ' "$@" >"$logs/$name.log"
  printf '\n' >>"$logs/$name.log"
  timeout -k 10 "${BLOOD_TEST_SECONDS:-$limit}" "$@" >>"$logs/$name.log" 2>&1 || status=$?
  if [[ $name == checkout-options && $status == 0 ]] &&
      ! grep -Eq '^ok [0-9]+ - with --fsync, a sync through nfs reaches the disk$' "$logs/$name.log"; then
    echo "No passing NFS fsync test. Check strace and NFS support." >>"$logs/$name.log"
    status=1
  fi
  echo "$status" >"$logs/$name.exit"
  if (( status != 0 )); then
    echo "failed ($status), see $logs/$name.log" >&2
    failed=1
    return 1
  fi
  echo "passed"
}
need() {
  local command
  for command; do
    command -v "$command" >/dev/null || { echo "Missing $command" >&2; return 1; }
  done
}
need node blood timeout git
{ uname -a; node --version; blood --version; git --version; } >"$logs/environment.log"
export CHECKOUT_BIN="$PWD/checkout/checkout" AGENT_BIN="$PWD/agent/agent" CODE_INDEX_BIN="$PWD/code-index/code-index"
built=" "
build() {
  local tool=$1
  [[ $built == *" $tool "* ]] && return 0
  if [ "$tool" = code-index ]; then
    need clang shasum sqlite3 || return 1
    run sqlite-fts5 sqlite3 :memory: 'CREATE VIRTUAL TABLE probe USING fts5(body,content="",contentless_delete=1);' || return 1
    run code-index-native bash code-index/build-native.sh || return 1
  elif [ "$tool" = durable-js ]; then
    need cc make ar shasum curl tar || return 1
    run durable-js-native bash durable-js/build-native.sh || return 1
  fi
  pushd "$tool" >/dev/null || return 1
  if grep -q 'LockedDep' package.lock && ! run "$tool-fetch" blood pkg fetch; then
    popd >/dev/null
    return 1
  fi
  local compiler=(blood build -o "$tool")
  if [[ $tool == desk ]]; then compiler=(bash ./build.sh); fi
  if ! run "$tool-build" "${compiler[@]}" || [ ! -x "./$tool" ]; then
    echo "No usable build of $tool" >&2
    popd >/dev/null
    return 1
  fi
  popd >/dev/null
  built+="$tool "
}
suite() {
  local part=$1 tool file
  case "$part" in
    core|checkout|agent|issues|relay|browser|desktop|extended)
      need lsof || return 1
      git --version | awk -F '[ .]' '$3 > 2 || ($3 == 2 && $4 >= 50) { ok=1 } END { exit !ok }' ||
        { echo "checkout needs Git 2.50+" >&2; return 1; }
      build checkout || return 1
      if [[ $part == checkout || $part == core ]]; then
        if [[ ${BLOOD_TEST_NFS_ROOT:-0} == 1 ]]; then
          # Only this suite needs mount(8) as root. The remaining files
          # exercise user permissions and must run as the normal guest user.
          local files=()
          for file in checkout/*.test.mjs; do
            [[ $file == checkout/options.test.mjs ]] || files+=("./${file#checkout/}")
          done
          (cd checkout && run checkout node --test --test-reporter="$reporter" --test-concurrency=1 "${files[@]}") || failed=1
          (cd checkout && run checkout-options sudo -n env PATH="$PATH" USER=root \
            "$(command -v node)" --test --test-reporter="$reporter" ./options.test.mjs) || failed=1
        else
          (cd checkout && run checkout node --test --test-reporter="$reporter" --test-concurrency=1 ./*.test.mjs) || failed=1
        fi
        [[ $part == checkout ]] && return 0
      fi
      # A container can have Bubblewrap installed but disallow namespace creation.
      # Check before the long agent build. Never run these tests unconfined.
      if ! run agent-sandbox /usr/bin/bwrap --die-with-parent --unshare-all \
          --ro-bind / / --dev /dev --proc /proc -- /bin/true; then
        echo "Agent tests require Bubblewrap with working user namespaces. See $logs/agent-sandbox.log" >&2
        return 1
      fi
      build code-index && build agent || return 1
      if [[ $part == agent || $part == core ]]; then
        (cd agent && run agent-cli node --test --test-reporter="$reporter" cli.test.mjs) || failed=1
        [[ $part == agent ]] && return 0
      fi
      case "$part" in
        issues|core)
          build issues || return 1
          (cd issues && run issues node --test --test-reporter="$reporter" --test-concurrency=1 ./*.test.mjs) || failed=1
          return 0 ;;
        relay)
          need "${CHROMIUM_BIN:-chromium}" || return 1
          (cd agent && run agent-browser-relay node --test --test-reporter="$reporter" --test-timeout=120000 browser-relay.test.mjs) || return 1
          return 0 ;;
        browser) need "${CHROMIUM_BIN:-chromium}" Xvfb tmux || return 1 ;;
        desktop)
          need Xvfb xdotool xclip import tesseract ffmpeg pulseaudio dbus-daemon xrandr || return 1
          run desktop-gi python3 -c 'import gi; gi.require_version("Gtk", "3.0"); gi.require_version("Atspi", "2.0")' || return 1 ;;
      esac
      for file in agent/*.test.mjs; do
        file=${file#agent/}
        case "$file" in
          cli.test.mjs) continue ;;
          browser*.test.mjs) tool=browser ;;
          desktop*.test.mjs) tool=desktop ;;
          *) tool=extended ;;
        esac
        [ "$part" = "$tool" ] || continue
        if [[ $file == project.test.mjs ]]; then
          build issues && build flywheel || return 1
        fi
        (cd agent && run "agent-${file%.test.mjs}" node --test --test-reporter="$reporter" "$file") || failed=1
      done ;;
    *)
      if [ "$part" = flywheel ]; then need python3 || return 1; fi
      build "$part" || return 1
      (cd "$part" && run "$part" node --test --test-reporter="$reporter" --test-concurrency=1 ./*.test.mjs) || return 1 ;;
  esac
}
for part; do suite "$part" || failed=1; done
exit "$failed"
