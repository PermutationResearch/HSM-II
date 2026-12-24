// Drives the page in a real browser, against the stand-in server.
import assert from "node:assert/strict";
import { chromium } from "playwright";

const url = process.env.E2B_API_URL;
const browser = await chromium.launch();
const page = await browser.newPage();
const errors = [];
page.on("pageerror", (e) => errors.push(e.message));
page.on("dialog", (d) => d.accept(d.type() === "prompt" ? "/tmp/renamed.txt" : undefined));
let failed = 0;

async function step(name, run) {
  try {
    await run();
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}: ${String(e.message).replaceAll("\n", " ").slice(0, 300)}`);
  }
}

const row = () => page.locator("#list tr").first();
const seen = (selector, text) =>
  page.locator(selector, { hasText: text }).first().waitFor({ timeout: 15_000 });

await step("sign in and start a sandbox", async () => {
  await page.goto(url);
  await page.fill("#key", process.env.E2B_API_KEY);
  await page.click("#key-form button");
  await page.selectOption("#template", "base");
  await page.click("#new-form button");
  await row().waitFor();
});
await step("filter by state", async () => {
  await page.selectOption("#state", "paused");
  await page.click("#filter-form button");
  await page.locator("#none").waitFor();
  await page.selectOption("#state", "");
  await page.click("#filter-form button");
  await row().waitFor();
});
await step("a list that is short says which servers are silent", async () => {
  // The header a cluster puts on an answer that lacks a server's part.
  await page.route("**/v2/sandboxes*", async (route) => {
    const real = await route.fetch();
    await route.fulfill({
      response: real,
      headers: { ...real.headers(), "x-microvm-missing": "n2,n3" },
    });
  });
  await page.click("#filter-form button");
  await seen("#missing", "these servers did not answer: n2, n3.");
  await page.unroute("**/v2/sandboxes*");
  await page.click("#filter-form button");
  await page.locator("#missing").waitFor({ state: "hidden" });
});
await step("open it and set its end", async () => {
  await row().locator("button").first().click();
  await page.fill("#timeout", "90");
  await page.click("#timeout-form button");
  await page.waitForTimeout(1000);
  assert.equal(await page.textContent("#trouble"), "");
});
await step("charts of what was started and what it uses", async () => {
  await seen("#started-chart figcaption", "started in the last 24 hours: 1");
  assert.ok((await page.locator("#started-chart path.bar").count()) >= 1);
  await seen("#memory-chart figcaption", "Memory, now");
  // Another look comes by itself, and the line has two points.
  await page.locator("#cpu-chart circle").nth(1).waitFor({ state: "attached", timeout: 15_000 });
  await page.locator("#disk-chart summary").click();
  await seen("#disk-chart td", "MB");
  await page.screenshot({ path: "/tmp/page.png", fullPage: true });
  assert.equal(await page.textContent("#trouble"), "");
});
await step("add, look at, rename and delete a file", async () => {
  await page.fill("#folder", "/tmp");
  await page.click("#files-form button");
  await page.setInputFiles("#upload", {
    name: "from-page.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("hello from the page\n"),
  });
  await page.getByRole("button", { name: "from-page.txt" }).click();
  await seen("#preview", "hello from the page");
  const item = (name) => page.locator("#files li", { hasText: name });
  await item("from-page.txt").getByRole("button", { name: "Rename" }).click();
  await item("renamed.txt").waitFor();
  await item("renamed.txt").getByRole("button", { name: "Delete" }).click();
  await item("renamed.txt").waitFor({ state: "detached" });
});
await step("a terminal", async () => {
  await page.click("#open");
  await page.waitForTimeout(1500);
  await page.locator("#screen").pressSequentially("echo $((6*7))");
  await page.keyboard.press("Enter");
  await seen("#screen", "42");
});
await step("pause and resume", async () => {
  await row().getByRole("button", { name: "Pause" }).click();
  await row().getByRole("button", { name: "Resume" }).click();
  await row().getByRole("button", { name: "Pause" }).waitFor({ timeout: 15_000 });
  assert.equal(await page.textContent("#trouble"), "");
});
await step("the operator drains and stops everything", async () => {
  await page.fill("#admin-key", process.env.ADMIN_KEY);
  await page.click("#admin-form button");
  await seen("#node", "ready");
  await page.click("#drain");
  await seen("#node", "draining");
  await page.click("#drain");
  await seen("#node", "ready");
  const team = (name) => page.locator("#teams li", { hasText: name });
  await seen("#teams li", "local: 1 running");
  await team("local").getByRole("button", { name: "Stop its sandboxes" }).click();
  await page.locator("#none").waitFor();
  await team("acme").getByRole("button", { name: "Delete team" }).click();
  await team("acme").waitFor({ state: "detached" });
});
assert.deepEqual(errors, []);
await browser.close();
console.log(`${failed} failed`);
process.exit(failed ? 1 : 0);
