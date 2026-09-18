import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { join } from 'node:path';

const root = process.cwd();
const read = (path) => readFileSync(join(root, path), 'utf8');

test('device installer verifies a pinned signing key before installation', () => {
  const install = read('packaging/companyos/install.sh');
  assert.match(install, /COMPANYOS_RELEASE_KEY_SHA256/);
  assert.match(install, /openssl dgst -sha256 -verify/);
  assert.match(install, /sha256sum -c/);
  assert.match(install, /--bundle PATH/);
  assert.match(install, /--org SLUG/);
});

test('device policy defaults visibly to local mode with telemetry off', () => {
  const policy = read('packaging/companyos/defaults/policy.yaml');
  assert.match(policy, /schema: companyos\.device-policy\.v1/);
  assert.match(policy, /level: off/);
  assert.match(policy, /sync: local/);
});

test('packaging uses product-specific service and binary names', () => {
  const unit = read('packaging/companyos/services/companyos-daemon.service');
  const plist = read('packaging/companyos/services/com.companyos.daemon.plist');
  assert.match(unit, /__COMPANYOS_DAEMON__/);
  assert.match(plist, /com\.companyos\.daemon/);
  assert.doesNotMatch(unit, /company-os-desktop/);
});

test('macOS native app owns the Company OS bundle and protocol identities', () => {
  const plist = read('packaging/companyos/macos/Info.plist');
  const source = read('native/companyos_desktop/Sources/CompanyOSDesktopApp/CompanyOSDesktopApp.swift');
  assert.match(plist, /com\.companyos\.desktop/);
  assert.match(plist, /<string>companyos<\/string>/);
  assert.match(source, /WindowGroup\("Company OS"\)/);
  assert.match(source, /MenuBarExtra\(\s*"Company OS"/);
});
