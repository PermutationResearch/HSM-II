#!/usr/bin/env node
// Real browser proof. Fixture credentials enter through an owner-only file,
// never browser JavaScript, stdout, reports, or a mocked network response.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { cp, lstat, mkdir, mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { createServer } from "node:net";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const consoleRoot = path.join(root, "web/company-console");
const requireConsole = createRequire(path.join(consoleRoot, "package.json"));
const { chromium } = requireConsole("playwright");
const arg = (name, fallback = "") => { const i = process.argv.indexOf(name); return i < 0 ? fallback : process.argv[i + 1] ?? fallback; };
const fixturePath = arg("--fixture");
const phase = arg("--phase", "create");
const reportPath = arg("--report");
if (!fixturePath || !["create", "verify"].includes(phase)) throw new Error("Use --fixture private.json --phase create|verify [--report report.json]");
const metadata = await lstat(fixturePath);
assert(metadata.isFile() && !metadata.isSymbolicLink() && (metadata.mode & 0o077) === 0, "fixture must be a private regular file");
assert(metadata.size <= 64 * 1024, "fixture exceeds 64 KiB");
if (process.getuid) assert.equal(metadata.uid, process.getuid(), "fixture owner mismatch");
const fixture = JSON.parse(await readFile(fixturePath, "utf8"));
const upstream = new URL(fixture.upstreamUrl);
assert(upstream.protocol === "http:" && ["127.0.0.1", "localhost"].includes(upstream.hostname), "fixture host must be loopback");
assert(typeof fixture.transportBearer === "string" && typeof fixture.principalToken === "string" && fixture.capabilityToken?.companyId === fixture.companyId, "fixture lacks scoped authority");
const work = await mkdtemp("/private/tmp/company-application-browser-");
const snapshot = path.join(work, "console");
let child;
let browser;
let stage = "source preparation";
const responses = [];
const failures = [];
const result = { schema: "company_os.application_browser_proof.v1", phase, pass: false, route: "/workspace/applications" };

try {
  await cp(consoleRoot, snapshot, { recursive: true, filter: source => {
    const relative = path.relative(consoleRoot, source);
    return !relative.split(path.sep).some(part => ["node_modules", ".next", ".git", "test-results", "playwright-report"].includes(part) || part.startsWith(".env"));
  } });
  await symlink(path.join(consoleRoot, "node_modules"), path.join(snapshot, "node_modules"), "dir");
  const tokenFile = path.join(work, "application-authority.json");
  await writeFile(tokenFile, JSON.stringify(fixture.capabilityToken), { mode: 0o600 });
  const socket = createServer();
  await new Promise(resolve => socket.listen(0, "127.0.0.1", resolve));
  const port = socket.address().port;
  await new Promise(resolve => socket.close(resolve));
  const base = `http://127.0.0.1:${port}`;
  const operator = randomUUID();
  const environment = Object.fromEntries(Object.entries(process.env).filter(([key]) => !/API_KEY|TOKEN|SECRET|^NEXT_PUBLIC_|^HSM_/i.test(key)));
  Object.assign(environment, { NODE_ENV: "development", OPERATOR_SECRET: operator, HSM_CONSOLE_URL: fixture.upstreamUrl,
    HSM_COMPANY_API_BEARER_TOKEN: fixture.transportBearer, HSM_COMPANY_OS_APPLICATION_TOKEN_FILE: tokenFile,
    HSM_DEVICE_IDENTITY_BACKEND: "file", HSM_COMPANY_OS_AUTH_HOME: path.join(work, "auth"),
    NEXT_TELEMETRY_DISABLED: "1", HSM_COMPANY_CONSOLE_PORT: String(port) });
  child = spawn(process.execPath, [path.join(snapshot, "node_modules/next/dist/bin/next"), "dev", "--webpack", "--hostname", "127.0.0.1", "--port", String(port)], { cwd: snapshot, env: environment, stdio: "ignore", detached: process.platform !== "win32" });
  const deadline = Date.now() + 120_000;
  stage = "Next startup";
  while (true) {
    if (child.exitCode !== null) throw new Error("Next exited");
    try { const response = await fetch(`${base}/api/operator-session`, { headers: { authorization: `Bearer ${operator}` }, signal: AbortSignal.timeout(2500) }); if (response.ok) break; } catch { /* wait for actual server */ }
    if (Date.now() > deadline) throw new Error("Next startup timeout");
    await new Promise(resolve => setTimeout(resolve, 500));
  }
  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1280, height: 1000 } });
  await context.addCookies([
    { name: "op_token", value: operator, url: base, httpOnly: true, sameSite: "Strict" },
    { name: "hsm_principal_token", value: fixture.principalToken, url: base, httpOnly: true, sameSite: "Strict" },
    { name: "hsm_principal_company_id", value: fixture.companyId, url: base, httpOnly: true, sameSite: "Strict" },
  ]);
  stage = "signed device bootstrap";
  let response = await context.request.post(`${base}/api/human-session`, { data: { displayName: "Application proof operator" } });
  result.deviceSessionStatus = response.status();
  assert.equal(response.status(), 200, "device bootstrap refused");
  stage = "company membership binding";
  response = await context.request.post(`${base}/api/company-session`, { data: { companyId: fixture.companyId } });
  result.companySessionStatus = response.status();
  assert.equal(response.status(), 200, "company binding refused");
  const requestIdentity = { companyId: fixture.companyId, namespace: fixture.namespace ?? "applications", applicationId: fixture.applicationId ?? "customer-tracker" };
  async function inspectWorld() {
    const response = await context.request.post(`${base}/api/applications`, { data: requestIdentity });
    assert.equal(response.status(), 200, "readback refused");
    return response.json();
  }
  const initial = await inspectWorld();
  const initialWorld = initial.entry.value;
  const program = initialWorld.revisions[initialWorld.active].program;
  const customerForm = program.screens.find(screen => screen.kind === "form" && screen.fields.includes("email"));
  assert(customerForm, "customer intake screen missing");
  const customerTable = program.screens.find(screen => screen.kind === "table" && screen.model === customerForm.model);
  assert(customerTable, "customer table screen missing");
  const page = await context.newPage();
  page.on("pageerror", () => failures.push("pageerror"));
  page.on("console", message => { if (message.type() === "error" && /hydration|did not match|server rendered/i.test(message.text())) failures.push("hydration"); });
  page.on("response", response => { if (response.url().includes("/api/applications")) responses.push(response.status()); });
  stage = "generated application screens";
  await page.goto(`${base}/workspace/applications`, { waitUntil: "domcontentloaded", timeout: 120_000 });
  await page.getByLabel("Namespace", { exact: true }).fill(requestIdentity.namespace);
  await page.getByLabel("Application", { exact: true }).fill(requestIdentity.applicationId);
  await page.getByRole("button", { name: "Open / refresh", exact: true }).click();
  const section = screen => page.locator("section").filter({ has: page.getByRole("heading", { name: screen.title, exact: true }) });
  const form = section(customerForm).locator("form");
  await form.waitFor({ state: "visible", timeout: 60_000 });
  assert.equal(await form.count(), 1, "customer form ambiguous");
  const record = fixture.record ?? { id: "customer-proof", name: "Ada Example", email: "ada@example.test" };
  async function save(form) {
    await form.getByRole("button", { name: "Save", exact: true }).click();
    await page.getByRole("status").filter({ hasText: "Saved." }).waitFor({ state: "visible", timeout: 45_000 });
  }
  if (phase === "create") {
    stage = "generated form persistence";
    await form.locator('input[name="id"]').fill(record.id);
    await form.locator('input[name="name"]').fill(record.name);
    await form.locator('input[name="email"]').fill(record.email);
    await save(form);
  }
  stage = "retained customer table";
  const emailCell = section(customerTable).getByRole("cell", { name: record.email, exact: true });
  await emailCell.waitFor({ state: "visible", timeout: 45_000 });
  assert.equal(await emailCell.count(), 1, "customer table record ambiguous");
  let reminderModel;
  if (phase === "verify") {
    stage = "generated reminder relationship screen";
    const reminderForm = program.screens.find(screen => screen.kind === "form" && Object.values(program.models[screen.model].fields).some(field => field.kind === "reference" && field.references === customerForm.model));
    assert(reminderForm, "reminder intake screen missing");
    reminderModel = reminderForm.model;
    assert(program.screens.some(screen => screen.kind === "table" && screen.model === reminderModel), "reminder table missing");
    const reminder = section(reminderForm).locator("form");
    await reminder.waitFor({ state: "visible", timeout: 45_000 });
    assert.equal(await reminder.count(), 1, "reminder form ambiguous");
    await reminder.locator('input[name="id"]').fill("reminder-proof");
    for (const name of reminderForm.fields.filter(name => name !== "id")) {
      const field = program.models[reminderModel].fields[name];
      const control = reminder.locator(`[name="${name}"]`);
      if (field.kind === "reference") {
        const target = field.references === customerForm.model ? record.id : initialWorld.state.records?.[field.references]?.[0]?.id;
        if (!target) { assert(!field.required, "required reference has no records"); continue; }
        assert.equal(await control.locator(`option[value="${target}"]`).count(), 1, "relationship option missing");
        await control.selectOption(target);
      } else if (field.kind === "boolean") await control.selectOption("true");
      else await control.fill(field.kind === "number" ? "1" : /due|date/i.test(name) ? "2026-10-15" : "Follow up with Ada");
    }
    stage = "generated reminder form persistence";
    await save(reminder);
  }
  stage = "independent retained-record API readback";
  const inspected = await inspectWorld();
  const world = inspected.entry?.value;
  const rows = Object.values(world?.state?.records ?? {}).flat();
  assert(rows.some(row => row.id === record.id && row.name === record.name && row.email === record.email), "stored customer missing");
  if (reminderModel) {
    const reminder = world.state.records[reminderModel].find(row => row.id === "reminder-proof");
    assert(reminder, "stored reminder missing");
    const reference = Object.entries(program.models[reminderModel].fields).find(([, field]) => field.kind === "reference" && field.references === customerForm.model);
    assert.equal(reminder[reference[0]], record.id, "reminder relationship missing");
    result.reminderId = reminder.id;
  }
  assert(responses.length >= 1 && responses.every(status => status >= 200 && status < 300), "application HTTP failure");
  assert.equal(failures.length, 0, "browser runtime error");
  Object.assign(result, { pass: true, stateVersion: inspected.entry?.valueVersion, applicationResponses: responses, recordId: record.id });
  if (reportPath) { await mkdir(path.dirname(reportPath), { recursive: true }); await page.screenshot({ path: `${reportPath}.png`, fullPage: true }); }
} catch {
  Object.assign(result, { failedStage: stage, applicationResponses: responses, browserErrors: failures.length });
} finally {
  if (browser) await browser.close();
  if (child?.pid) {
    const stop = signal => { try { if (process.platform === "win32") child.kill(signal); else process.kill(-child.pid, signal); } catch (error) { if (error.code !== "ESRCH") throw error; } };
    stop("SIGTERM");
    if (child.exitCode === null) await Promise.race([new Promise(resolve => child.once("exit", resolve)), new Promise(resolve => setTimeout(resolve, 5000))]);
    stop("SIGKILL");
    if (child.exitCode === null) await new Promise(resolve => child.once("exit", resolve));
  }
  await rm(work, { recursive: true, force: true });
}
if (reportPath) await writeFile(reportPath, `${JSON.stringify(result, null, 2)}\n`, { mode: 0o600 });
console.log(JSON.stringify(result));
if (!result.pass) process.exitCode = 1;
