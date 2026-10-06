import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("the Company OS image does not ship RTK its Docker-managed bash can never call", () => {
  const dockerfile = read("infrastructure/docker/Dockerfile");
  const compose = read("docker-compose.company-os.yml");
  const installer = read("install.sh");
  const bashTool = read("src/tools/shell_tools.rs");

  // Image shell runs only through the Docker bash wrapper, which skips RTK.
  assert.match(compose, /HSM_DOCKER_BASH: "1"/);
  assert.match(bashTool, /"status": "docker_managed"/);
  assert.doesNotMatch(dockerfile, /rtk-ai\/rtk|\/opt\/rtk|HSM_RTK_/);
  assert.doesNotMatch(compose, /HSM_RTK_|RTK_TELEMETRY/);
  assert.doesNotMatch(installer, /HSM_RTK_/);
});

test("the host launcher enables RTK auto mode with a private recall store", () => {
  const launcher = read("scripts/company-os-up.sh");

  assert.match(launcher, /export HSM_RTK_MODE="\$\{HSM_RTK_MODE:-auto\}"/);
  assert.match(launcher, /export HSM_DOCKER_BASH="\$\{HSM_DOCKER_BASH:-0\}"/);
  assert.match(launcher, /export RTK_TELEMETRY_DISABLED=1/);
});

test("the governed bash adapter retains explicit RTK projection metadata", () => {
  const adapter = read("src/tools/rtk_output.rs");
  const bashTool = read("src/tools/shell_tools.rs");

  assert.match(adapter, /company_os\.rtk_output_projection\.v1/);
  assert.match(adapter, /original_command_admitted/);
  assert.match(adapter, /validate_bash_command\(original, BashPolicy::Strict\)/);
  assert.match(adapter, /RTK_TELEMETRY_DISABLED/);
  assert.match(adapter, /RTK_DB_PATH/);
  assert.match(adapter, /estimated_saved_tokens/);
  assert.match(adapter, /rtk_private_history/);
  assert.match(bashTool, /with_rtk_metadata/);
});

test("Zeron bundles pinned RTK and hands its absolute path to Company OS", () => {
  const desktopMain = read("external/company-os-desktop/apps/zeron/src/main.rs");
  const fetchRtk = read("external/company-os-desktop/scripts/fetch-rtk.sh");
  const packageMacos = read("external/company-os-desktop/scripts/package-macos.sh");
  const packageLinux = read("external/company-os-desktop/scripts/package-linux.sh");
  const installer = read("scripts/install-company-os-desktop-app.sh");

  assert.match(desktopMain, /const COMPANY_OS_RTK_BIN_ENV: &str = "HSM_RTK_BIN"/);
  assert.match(desktopMain, /const COMPANY_OS_RTK_RECALL_DB_ENV: &str = "HSM_RTK_RECALL_DB"/);
  assert.match(desktopMain, /join\("Resources\/bin\/rtk"\)/);
  assert.match(desktopMain, /join\("lib\/company-os-desktop\/rtk"\)/);
  // Current Linux packages put rtk beside the binary in app/<version>/.
  assert.match(desktopMain, /executable_dir\.join\("rtk"\)/);
  assert.match(desktopMain, /data_dir\.join\("rtk\/recall\.db"\)/);

  assert.match(fetchRtk, /readonly RTK_VERSION="0\.49\.0"/);
  assert.match(fetchRtk, /bbbfebabb22686993a80da731aa4d5d35116fb8ae24abb00608efa028e13ae01/);
  assert.match(fetchRtk, /d297388f4a8a786e79abe5f55b80451725bfe8c5835b4736c05d7cff4d68f627/);
  assert.match(fetchRtk, /c8ea4b6560841e73157c134fd4a3293914c6ede42e786ee985cf491fde691ba7/);
  assert.match(fetchRtk, /7278231dfd7e6a730a4ab7f847b195bcf02289c2d57622b0dab75a6411100c8f/);
  assert.match(fetchRtk, /4044ade9c21d8b084d3d16a03375cf3b7e166b946a327bb37a3fbbdb53287cfd/);
  assert.match(fetchRtk, /"\$download_dir\/rtk" --version \| grep -F "rtk \$\{RTK_VERSION\}"/);

  assert.match(packageMacos, /scripts\/fetch-rtk\.sh/);
  assert.match(packageMacos, /Contents\/Resources\/bin\/rtk/);
  assert.match(packageMacos, /Contents\/Resources\/licenses\/rtk\/LICENSE/);
  assert.match(packageLinux, /scripts\/fetch-rtk\.sh/);
  assert.match(packageLinux, /install -m 755 "\$BIN" "\$STAGE\/company-os-desktop"/);
  assert.match(packageLinux, /scripts\/fetch-rtk\.sh" "\$STAGE\/rtk" "\$STAGE\/RTK-LICENSE"/);
  assert.match(installer, /Contents\/Resources\/bin\/rtk/);
  assert.match(installer, /Contents\/Resources\/licenses\/rtk\/LICENSE/);
  assert.match(installer, /rtk 0\.49\.0/);
});
