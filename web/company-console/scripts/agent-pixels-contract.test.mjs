import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");
const REPO = resolve(ROOT, "..", "..");

function read(path) {
  return readFileSync(resolve(REPO, path), "utf8");
}

test("Company OS Agent Pixels exposes a native agent operations map", () => {
  const model = read("web/company-console/app/lib/agent-pixels.ts");
  const page = read("web/company-console/app/workspace/pixels/page.tsx");
  const canvas = read("web/company-console/app/components/workspace/CompanyPixelOfficeCanvas.tsx");
  const layout = read("web/company-console/public/assets/company-os-pixels/company-office-layout.json");
  const source = read("web/company-console/public/assets/company-os-pixels/vendor/agent-pixels/SOURCE.json");
  const shell = read("web/company-console/app/components/console/ConsoleAppShell.tsx");
  const vendorRoot = resolve(REPO, "web/company-console/public/assets/company-os-pixels/vendor/agent-pixels");
  const characterRoot = resolve(vendorRoot, "characters");
  const furnitureRoot = resolve(vendorRoot, "furniture");

  assert.match(model, /export type AgentPixelLaneId/, "model must expose stable lane ids");
  for (const lane of ["ready", "running", "waiting_approval", "blocked", "learning"]) {
    assert.match(model, new RegExp(lane), `model missing ${lane} lane`);
    assert.match(`${page}\n${canvas}\n${layout}`, new RegExp(lane), `surface missing ${lane} lane`);
  }

  for (const concept of [
    "reputation",
    "security",
    "beads",
    "proof",
    "task ledger",
    "Company OS",
    "Agent Pixels",
  ]) {
    assert.match(`${model}\n${page}\n${canvas}\n${layout}`, new RegExp(concept, "i"), `missing ${concept} concept`);
  }

  assert.match(model, /buildAgentPixelScene/, "model must build a scene from Company OS rows");
  assert.match(model, /HsmCompanyAgentRow/, "model must consume Company OS agents");
  assert.match(model, /HsmTaskRow/, "model must consume Company OS tasks");
  assert.match(page, /useCompanyAgents/, "page must load live Company OS agents");
  assert.match(page, /useCompanyTasks/, "page must load live Company OS tasks");
  assert.match(page, /CompanyPixelOfficeCanvas/, "page must render the Company OS canvas camera");
  assert.match(canvas, /<canvas/, "CompanyPixelOfficeCanvas must use real canvas rendering");
  assert.match(canvas, /vendor\/agent-pixels/, "canvas must load copied Agent-Pixels binary assets");
  assert.match(canvas, /drawImage/, "canvas must render upstream sprite sheets when available");
  assert.match(canvas, /data-testid=["']agent-pixels-map["']/, "canvas must expose a stable map test id");
  assert.match(canvas, /company-office-layout\.json/, "canvas must load the Company OS pixel asset layout");
  assert.match(layout, /company_os\.pixel_office\.layout\.v1/, "asset folder must include the Company OS pixel layout schema");
  assert.match(source, /github\.com\/gcampton\/Agent-Pixels/, "vendor asset source must be documented");
  assert.match(page, /useEffect/, "page must gate browser/workspace state until after mount");
  assert.match(page, /if \(!mounted\)/, "page must keep SSR and first client paint deterministic");
  assert.match(page, /Loading the pixel operations floor/, "first paint must not depend on live API data");
  assert.ok(existsSync(resolve(characterRoot, "char_0.png")), "copied Agent-Pixels character sprites must exist");
  assert.ok(existsSync(resolve(furnitureRoot, "PC", "PC_FRONT_ON_1.png")), "copied Agent-Pixels furniture sprites must exist");
  assert.ok(readdirSync(characterRoot).filter((name) => name.endsWith(".png")).length >= 40, "character sprite pack must be copied");
  assert.match(page, /data-testid=["']agent-pixels-proof-panel["']/, "page must expose proof panel test id");
  assert.match(shell, /\/workspace\/pixels/, "workspace nav must expose Agent Pixels");
  assert.match(shell, /Agent Pixels/, "workspace breadcrumbs/nav must name Agent Pixels");
});
