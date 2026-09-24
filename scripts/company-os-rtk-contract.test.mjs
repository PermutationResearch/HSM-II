import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("Company OS image contains a checksum-pinned RTK binary and license", () => {
  const dockerfile = read("infrastructure/docker/Dockerfile");
  const builderStageStart = dockerfile.indexOf(" AS rust-builder");
  const runtimeStageStart = dockerfile.indexOf(" AS runtime");
  assert.ok(builderStageStart >= 0, "rust-builder stage must exist");
  assert.ok(runtimeStageStart > builderStageStart, "runtime stage must follow the builder stage");
  const builderStage = dockerfile.slice(builderStageStart, runtimeStageStart);
  const runtimeStage = dockerfile.slice(runtimeStageStart);

  // amd64: the upstream static musl release, verified by SHA-256.
  assert.match(builderStage, /releases\/download\/v0\.49\.0\/rtk-x86_64-unknown-linux-musl\.tar\.gz/);
  assert.match(
    builderStage,
    /7278231dfd7e6a730a4ab7f847b195bcf02289c2d57622b0dab75a6411100c8f {2}\/tmp\/rtk\.tar\.gz' \\\s*\| sha256sum --check --strict/,
  );
  // arm64: no usable upstream release, so the tagged source is pinned to its commit and lockfile.
  assert.match(builderStage, /rev-parse HEAD\)" = b1c0dc00649c50fbe8930f849c800d4d6ca12091/);
  assert.match(builderStage, /cargo install --quiet --locked --path \/tmp\/rtk-src/);
  // Both paths: verified license and version.
  assert.match(
    builderStage,
    /4044ade9c21d8b084d3d16a03375cf3b7e166b946a327bb37a3fbbdb53287cfd {2}\/opt\/rtk\/licenses\/LICENSE' \\\s*\| sha256sum --check --strict/,
  );
  assert.match(builderStage, /\/opt\/rtk\/bin\/rtk --version \| grep -F 'rtk 0\.49\.0'/);

  // The runtime stage copies the verified artifact and never downloads RTK itself.
  assert.match(runtimeStage, /COPY --from=rust-builder \/opt\/rtk\/bin\/rtk \/usr\/local\/bin\/rtk/);
  assert.match(runtimeStage, /COPY --from=rust-builder \/opt\/rtk\/licenses\/LICENSE \/usr\/share\/licenses\/rtk\/LICENSE/);
  assert.doesNotMatch(runtimeStage, /github\.com\/rtk-ai\/rtk/);
  assert.match(runtimeStage, /rtk --version \| grep -F 'rtk 0\.49\.0'/);
  assert.match(runtimeStage, /RTK_TELEMETRY_DISABLED=1/);
});

test("Company OS enables RTK auto mode with a private recall store", () => {
  const compose = read("docker-compose.company-os.yml");
  const launcher = read("scripts/company-os-up.sh");
  const installer = read("install.sh");

  assert.match(compose, /HSM_RTK_MODE: \$\{HSM_RTK_MODE:-auto\}/);
  assert.match(compose, /HSM_RTK_RECALL_DB: \/app\/data\/rtk\/recall\.db/);
  assert.match(launcher, /export HSM_RTK_MODE="\$\{HSM_RTK_MODE:-auto\}"/);
  assert.match(launcher, /export RTK_TELEMETRY_DISABLED=1/);
  assert.match(installer, /^HSM_RTK_MODE=auto$/m);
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
