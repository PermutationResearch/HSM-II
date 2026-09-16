#!/usr/bin/env bash
set -euo pipefail

readonly ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
test_tmp="$(mktemp -d /private/tmp/company-os-desktop-install-test.XXXXXX)"
trap 'rm -rf -- "$test_tmp"' EXIT

fake_bin="$test_tmp/bin"
apps="$test_tmp/Applications"
runtime_target="$test_tmp/runtime-target"
desktop_binary="$test_tmp/company-os-desktop"
console_binary="$test_tmp/hsm_console"
rtk_binary="$test_tmp/rtk"
rtk_license="$test_tmp/RTK-LICENSE"
mkdir -p "$fake_bin" "$apps"
printf '#!/bin/sh\nexit 0\n' >"$desktop_binary"
printf '#!/bin/sh\nexit 0\n' >"$console_binary"
printf '#!/bin/sh\nprintf "rtk 0.49.0\\n"\n' >"$rtk_binary"
printf 'Apache-2.0 fixture\n' >"$rtk_license"
chmod 755 "$desktop_binary" "$console_binary" "$rtk_binary"

for command in codesign plutil; do
  printf '#!/bin/sh\nexit 0\n' >"$fake_bin/$command"
  chmod 755 "$fake_bin/$command"
done

cat >"$fake_bin/sips" <<'SH'
#!/bin/sh
while [ "$#" -gt 0 ]; do
  if [ "$1" = "--out" ]; then
    : >"$2"
    exit 0
  fi
  shift
done
exit 1
SH
cat >"$fake_bin/iconutil" <<'SH'
#!/bin/sh
while [ "$#" -gt 0 ]; do
  if [ "$1" = "-o" ]; then
    : >"$2"
    exit 0
  fi
  shift
done
exit 1
SH
cat >"$fake_bin/ditto" <<'SH'
#!/bin/sh
cp -R "$1" "$2"
SH
chmod 755 "$fake_bin/sips" "$fake_bin/iconutil" "$fake_bin/ditto"

install_once() {
  PATH="$fake_bin:$PATH" \
    COMPANY_OS_DESKTOP_BINARY="$desktop_binary" \
    COMPANY_OS_CONSOLE_BINARY="$console_binary" \
    COMPANY_OS_RTK_BINARY="$rtk_binary" \
    COMPANY_OS_RTK_LICENSE="$rtk_license" \
    COMPANY_OS_USER_APPLICATIONS="$apps" \
    COMPANY_OS_RUNTIME_TARGET_DIR="$runtime_target" \
    bash "$ROOT/scripts/install-company-os-desktop-app.sh" >/dev/null
}

install_once
rm -rf -- "$apps/Company OS.app"
install_once

cmp "$console_binary" "$runtime_target/debug/hsm_console"
cmp "$rtk_binary" "$apps/Company OS.app/Contents/Resources/bin/rtk"
cmp "$rtk_license" "$apps/Company OS.app/Contents/Resources/licenses/rtk/LICENSE"
if find "$runtime_target" -maxdepth 1 -name '.install.*' -print -quit | grep -q .; then
  echo 'installer left a runtime staging directory behind' >&2
  exit 1
fi

echo 'Company OS desktop installer idempotency test passed'
