import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("workspace selection follows only a verified governance session", () => {
  const context = read("app/context/WorkspaceContext.tsx");
  assert.match(context, /method:\s*["']PATCH["']/);
  assert.match(context, /verifiedCompanyId !== requestedCompanyId/);
  assert.match(context, /setCompanyId\(verifiedCompanyId\)/);
  assert.doesNotMatch(context, /fallbackCompanyId|authorisedCompanyId\s*\?\?\s*companies\[0\]/);
});

test("governance activation persists a private tenant binding only after upstream verification", () => {
  const route = read("app/api/governance-session/route.ts");
  const getHandler = route.slice(
    route.indexOf("export async function GET"),
    route.indexOf("export async function POST"),
  );
  assert.doesNotMatch(getHandler, /persistActiveCompanyBinding/);
  const validation = route.indexOf("const response = await validatedPayload(binding.companyId, binding.principalToken)");
  const persistence = route.indexOf("await persistActiveCompanyBinding(binding)", validation);
  const cookies = route.indexOf("setSessionCookies(response, binding.companyId, binding.principalToken)", persistence);
  assert.ok(validation >= 0 && persistence > validation && cookies > persistence);
  assert.match(route, /readStoredCompanyBinding\(requestedCompanyId\)/);
  assert.match(route, /This company has no verified principal binding on this PC/);
});

test("the workspace header makes verified and rejected tenant state visible", () => {
  const shell = read("app/components/console/ConsoleAppShell.tsx");
  assert.match(shell, /companySession/);
  assert.match(shell, />\s*Verified\s*</);
  assert.match(shell, />\s*Not authorized\s*</);
  assert.match(shell, /companySelectionPending/);
});
