import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("partner workspace is a first-class, plain-language navigation surface", () => {
  const pagePath = "app/workspace/together/page.tsx";
  assert.equal(existsSync(resolve(root, pagePath)), true);
  const page = read(pagePath);
  const shell = read("app/components/console/ConsoleAppShell.tsx");

  assert.match(shell, /href:\s*["']\/workspace\/together["']/);
  assert.match(shell, /label:\s*["']Together["']/);
  assert.match(page, /Shared work/);
  assert.match(page, /Needs a look/);
  assert.match(page, /In motion/);
  assert.match(page, /Up next/);
  assert.doesNotMatch(page, /\b(?:worktree|rebase|merge conflict|pull request|git checkout)\b/i);
});

test("owners can create an approval-bound project link and copy it", () => {
  const page = read("app/workspace/together/page.tsx");

  assert.match(page, /workspace\/together\?project=/);
  assert.match(page, /requestCompanyAccess\(accessProject/);
  assert.match(page, /The project owner will approve your request/);
  assert.match(page, /human-access\/requests\/\$\{request\.id\}\/decision/);
  assert.match(page, /Let them in/);
  assert.match(page, /navigator\.clipboard\.writeText\(inviteLink\)/);
  assert.match(page, /acceptCompanyInvitation\(invitationCode\)/);
  assert.match(page, /\["127\.0\.0\.1", "localhost", "::1"\]\.includes\(window\.location\.hostname\)/);
  assert.match(page, /only available on this computer/);
  assert.doesNotMatch(page, /targetEmail|expiresInHours/);
});

test("the no-project state always offers clear create, choose, and join actions", () => {
  const page = read("app/workspace/together/page.tsx");

  assert.match(page, /function NoProjectState/);
  assert.match(page, /companiesLoading/);
  assert.match(page, /setCompanyId\(company\.id\)/);
  assert.match(page, /data-testid=["']no-project-create-action["']/);
  assert.match(page, /data-testid=["']no-project-join-action["']/);
  assert.match(page, /Paste the link or invitation code/);
  assert.match(page, /requestCompanyAccess\(projectLocator/);
  assert.match(page, /acceptCompanyInvitation\(invitationCode\)/);
});

test("invitation destination survives operator sign-in without allowing an external redirect", () => {
  const context = read("app/context/WorkspaceContext.tsx");
  const login = read("app/operator-login/OperatorLoginForm.tsx");

  assert.match(context, /operator-login\?next=/);
  assert.match(login, /candidate\.startsWith\(["']\/workspace\/["']\)/);
  assert.match(login, /!candidate\.startsWith\(["']\/\/["']\)/);
  assert.match(login, /destinationAfterSignIn\(\)/);
});

test("an older signed-in device is repaired before memberships are loaded", () => {
  const context = read("app/context/WorkspaceContext.tsx");

  assert.match(context, /response\.status === 401 && body\.error === ["']This device needs authorization["']/);
  assert.match(context, /fetch\(["']\/api\/human-session["']/);
  assert.match(context, /method:\s*["']POST["']/);
  assert.match(context, /response = await fetch\(["']\/api\/human-access\/memberships["']/);
});
