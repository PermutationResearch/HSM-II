// The release proposal is an overlay on the 542-migration snapshot from the
// same recovery packet. Never publish the overlay into the real checkout.
import { spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const packet = "tasks/session-integration-recovery-01a134ae";
const proposal = `${packet}/legacy-profile/proposed`;
const verifier = "infrastructure/docker/verify-legacy493-release.test.mjs";

function replayRelease() {
  const cwd = mkdtempSync(join(tmpdir(), "hsm-recovery-release-"));
  try {
    cpSync(`${packet}/human-inventory/fixture/migrations`, join(cwd, "migrations"), {
      recursive: true,
    });
    for (const path of ["migration_profiles", "infrastructure/docker"]) {
      cpSync(join(proposal, path), join(cwd, path), { recursive: true });
    }
    const child = spawnSync(process.execPath, ["--test", verifier], { cwd, stdio: "inherit" });
    if (child.error) throw child.error;
    return child.status ?? 1;
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
}

const inputs = process.argv.slice(2);
if (inputs.length === 1 && inputs[0] === `${proposal}/${verifier}`) {
  process.exitCode = replayRelease();
} else {
  const { replayHuman } = await import("./ci-recovery-human.mjs");
  await replayHuman(inputs);
}
