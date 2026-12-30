// Drives the page in a real browser, against the stand-in server: every view,
// and that what a person or a sandbox wrote is never taken for HTML.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { chromium } from "playwright";

const url = process.env.E2B_API_URL;
const admin = process.env.ADMIN_KEY;
const teamKey = process.env.E2B_API_KEY;
// Markup that would run, or at least be seen as a picture, if taken for HTML.
const BAD = "<img src=x onerror=window.pwned=1>";

const browser = await chromium.launch();
const page = await browser.newPage({ acceptDownloads: true });
const errors = [];
const addresses = [];
let typed;
page.on("pageerror", (e) => errors.push(e.message));
page.on("request", (r) => addresses.push(r.url()));
page.on("dialog", (d) => d.accept(d.type() === "prompt" ? typed : undefined));
let failed = 0;

async function step(name, run) {
  try {
    await run();
    await harmless();
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}: ${String(e.message).replaceAll("\n", " ").slice(0, 1500)}`);
  }
}

/** Nothing that was said as text became an element or ran. */
async function harmless() {
  assert.equal(
    await page.locator('img[src="x"], [onerror]').count(),
    0,
    "markup became an element",
  );
  assert.equal(await page.evaluate(() => window.pwned), undefined, "markup ran");
}

const seen = (selector, text) =>
  page.locator(selector, { hasText: text }).first().waitFor({ timeout: 15_000 });
const go = async (hash, selector) => {
  await page.evaluate((h) => (location.hash = h), hash);
  if (selector) await page.locator(selector).first().waitFor({ timeout: 15_000 });
};
const press = (scope, name) =>
  page.locator(scope).first().getByRole("button", { name, exact: true }).click();
const quiet = async () => assert.equal(await page.textContent("#trouble"), "");

/** Changes what the server answers, for text that it would not itself take. */
async function altered(pattern, change, run) {
  await page.route(pattern, async (route) => {
    const real = await route.fetch();
    const { json, headers = {}, status } = change(await real.json(), real);
    await route.fulfill({
      status: status ?? real.status(),
      headers: { ...real.headers(), ...headers },
      contentType: "application/json",
      body: JSON.stringify(json),
    });
  });
  try {
    await run();
  } finally {
    await page.unrouteAll({ behavior: "wait" });
  }
}

const signIn = async (key) => {
  await page.fill("#key", key);
  await page.click("#key-form button");
};

/** Waits for the list to be empty, and says what it shows if it is not. */
const none = () =>
  page
    .locator("#none")
    .waitFor({ timeout: 15_000 })
    .catch(async (e) => {
      const said = await page.textContent("#view");
      throw new Error(`${e.message} :: ${await page.textContent("#trouble")} :: ${said}`);
    });
let sandbox;

await step("a wrong key is refused", async () => {
  await page.goto(url);
  await signIn("not-a-key");
  await seen("#trouble", "That key was not accepted.");
  assert.equal(await page.locator("#nav").isVisible(), false);
  assert.equal(await page.evaluate(() => sessionStorage.length), 0);
});
await step("sign in with the operator's key: the overview", async () => {
  await signIn(admin);
  await seen(".stat", "Running sandboxes");
  await seen("#members td", "alive");
  await seen("#running-chart figcaption", "Running sandboxes, now");
  await seen("#vcpu-chart figcaption", "dashed: capacity");
  await page.locator("#memory-chart polyline.against").waitFor({ state: "attached" });
  await page.getByRole("radio", { name: "1 hour" }).check();
  assert.equal(await page.locator("#range input:checked").inputValue(), "3600");
  assert.equal(await page.locator("nav [aria-current]").innerText(), "Overview");
  await page.locator("#starts-chart summary").click();
  await quiet();
});
await step("the key stays in this tab", async () => {
  const kept = await page.evaluate(() => ({
    tab: sessionStorage.getItem("key"),
    kept: sessionStorage.length,
    device: localStorage.length,
    cookies: document.cookie,
    address: location.href,
  }));
  assert.ok(kept.tab === admin && kept.kept === 1, "the tab does not hold just the key");
  assert.equal(kept.device, 0);
  assert.equal(kept.cookies, "");
  assert.ok(!kept.address.includes(admin));
});
await step("a label of markup, at creation and in the list", async () => {
  await go("#/sandboxes", "#new-sandbox");
  assert.equal(await page.locator("#new-form").isVisible(), false);
  await page.click("#new-sandbox");
  assert.equal(await page.evaluate(() => document.activeElement.id), "template");
  await page.keyboard.press("Escape");
  assert.equal(await page.locator("dialog[open]").count(), 0);
  await page.click("#new-sandbox");
  await page.locator("#template-names option").first().waitFor({ state: "attached" });
  await page.selectOption("#new-team", "local");
  await page.fill("#new-metadata", `name=${BAD}`);
  await page.click("#new-form button");
  await seen("#one-facts", BAD);
  await page.getByRole("button", { name: "Copy template ID" }).waitFor();
  sandbox = decodeURIComponent(page.url().split("#/sandboxes/")[1]);
  await page.locator('#one-facts a[href="#/sandboxes?team=local"]').click();
  await seen("#list td", BAD);
  assert.equal(await page.inputValue("#team"), "local");
  await page.selectOption("#team", "");
});
await step("the phone layout keeps the sandbox actions on screen", async () => {
  const viewport = page.viewportSize();
  try {
    await page.setViewportSize({ width: 390, height: 844 });
    const trigger = page.getByRole("button", { name: `Actions for ${sandbox}`, exact: true });
    await trigger.waitFor();
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 390);
    assert.ok(
      await trigger.evaluate((button) => button.getBoundingClientRect().right <= window.innerWidth),
    );
    await trigger.click();
    await seen("#actions-title", sandbox);
    await page.keyboard.press("Escape");
  } finally {
    await page.setViewportSize(viewport);
  }
});
await step("find, and filter by state and team", async () => {
  const host = await page.locator('#list a[href="#/nodes/local"]').innerText();
  await page.fill("#words", host);
  await seen("#count", "1 shown");
  await page.locator('#list a[href="#/sandboxes?team=local"]').click();
  await page.waitForFunction(() => document.querySelector("#team")?.value === "local");
  assert.equal(await page.inputValue("#words"), "");
  await page.selectOption("#team", "");
  await page.fill("#words", "name=<img");
  await seen("#count", "1 shown");
  await page.fill("#words", "nothing like it");
  await seen("#count", "0 shown");
  await page.fill("#words", "");
  await page.getByRole("radio", { name: "Paused" }).check();
  await none();
  await page.getByRole("radio", { name: "All", exact: true }).check();
  await page.selectOption("#team", process.env.TEAM_ID);
  await none();
  await page.selectOption("#team", "");
  await seen("#count", "1 shown");
});
await step("a list that is short says which servers are silent", async () => {
  await altered(
    "**/admin/sandboxes*",
    (json) => ({ json, headers: { "x-microvm-missing": `n2,${BAD}` } }),
    async () => {
      await seen("#missing", `these servers did not answer: n2, ${BAD}.`);
    },
  );
  await page.locator("#missing").waitFor({ state: "hidden" });
});
await step("template, alias and team names of markup in the list and the form", async () => {
  await altered(
    "**/admin/sandboxes*",
    (all) => ({ json: all.map((s) => ({ ...s, alias: BAD, teamName: BAD, templateID: BAD })) }),
    async () => {
      await seen("#list td", BAD);
      await harmless();
    },
  );
  await altered(
    "**/templates",
    (all) => ({ json: [{ templateID: BAD, names: [BAD] }, ...all] }),
    async () => {
      await go("#/");
      await go("#/sandboxes", "#new-sandbox");
      await page.click("#new-sandbox");
      await page.locator(`#template-names option[value="${BAD}"]`).waitFor({ state: "attached" });
    },
  );
});
await step("an error that holds markup is said as it is", async () => {
  await altered(
    "**/admin/sandboxes*",
    () => ({ status: 500, json: { code: 500, message: BAD } }),
    async () => {
      await seen("#trouble", BAD);
    },
  );
  await go("#/");
});
await step("the sandbox: its facts and how long it lives", async () => {
  await go(`#/sandboxes/${sandbox}/metrics`, "#one-facts");
  await seen("#one", "running");
  const before = await page.textContent("#one-facts");
  await press("#one-acts", "End in 8 hours");
  await page.waitForFunction((b) => document.querySelector("#one-facts").textContent !== b, before);
  await quiet();
});
await step("metrics: tiles and charts", async () => {
  await seen(".stat", "Memory");
  await seen("#memory-chart figcaption", "dashed: total");
  await page.locator("#cpu-chart circle").nth(1).waitFor({ state: "attached", timeout: 20_000 });
  await page.locator("#disk-chart summary").click();
  await seen("#disk-chart td", "MiB");
  await page.selectOption("#range", "0");
  await quiet();
});
await step("a terminal, and as root", async () => {
  await go(`#/sandboxes/${sandbox}/terminal`);
  await seen("#phase", "Connected");
  await page.locator("#screen").pressSequentially(`echo $((6*7)) '${BAD}'`);
  await page.keyboard.press("Enter");
  await seen("#screen", `42 ${BAD}`).catch(async (e) => {
    throw new Error(`screen: ${JSON.stringify(await page.textContent("#screen"))} ${e.message}`);
  });
  await page.selectOption("#user", "root");
  await seen("#phase", "Connected");
  await page.locator("#screen").pressSequentially("echo uid=$(id -u)x");
  await page.keyboard.press("Backspace");
  await page.locator("#screen").pressSequentially(".");
  await page.keyboard.press("Enter");
  await seen("#screen", "uid=0.");
  await page.locator("#screen").pressSequentially("printf '\\033[31mCOLOUR%s\\033[0m\\n' ED");
  await page.keyboard.press("Enter");
  const red = page.locator("#screen span", { hasText: /^COLOURED$/ }).first();
  await red.waitFor({ timeout: 15_000 });
  assert.equal(await red.evaluate((span) => span.style.color), "rgb(239, 108, 113)");
  const viewport = page.viewportSize();
  const resized = page.waitForResponse((r) => r.url().endsWith("/process.Process/Update"), {
    timeout: 15_000,
  });
  await page.setViewportSize({ width: 800, height: 560 });
  const response = await resized;
  assert.equal(response.status(), 200);
  const { rows, cols } = response.request().postDataJSON().pty.size;
  await page.locator("#screen").pressSequentially("echo size=$(stty size)");
  await page.keyboard.press("Enter");
  await seen("#screen", `size=${rows} ${cols}`);
  await page.setViewportSize(viewport);
});
await step("files: a folder, a file of markup, preview, rename, download, delete", async () => {
  await go(`#/sandboxes/${sandbox}/files`, "#files-form");
  await page.fill("#folder", "/tmp");
  await press("#files-form", "List");
  await page.locator("#crumbs button", { hasText: "tmp" }).waitFor();
  typed = "made-here";
  await press("#files-form", "New folder");
  await page.getByRole("button", { name: "made-here/" }).click();
  await seen("#files p", "This folder is empty.");
  await page.setInputFiles("#upload", {
    name: BAD,
    mimeType: "text/plain",
    buffer: Buffer.from(`hello from the page ${BAD}\n`),
  });
  const item = (name) => page.locator("#files tbody tr", { hasText: name });
  await item(BAD).getByRole("button", { name: BAD, exact: true }).click();
  await seen("#preview pre", `hello from the page ${BAD}`);
  const saved = page.waitForEvent("download");
  await item(BAD).getByRole("button", { name: "Download" }).click();
  assert.match(readFileSync(await (await saved).path(), "utf8"), /^hello from the page/);
  typed = "renamed.txt";
  await item(BAD).getByRole("button", { name: "Rename" }).click();
  await item("renamed.txt").waitFor();
  await item("renamed.txt").getByRole("button", { name: "Delete" }).click();
  await item("renamed.txt").waitFor({ state: "detached" });
  await press("#files-form", "Parent");
  await item("made-here").waitFor();
  await quiet();
});
await step("files: pictures are shown, long files in part, binary files not", async () => {
  const dot =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
  await page.setInputFiles("#upload", [
    { name: "dot.png", mimeType: "image/png", buffer: Buffer.from(dot, "base64") },
    { name: "long.txt", mimeType: "text/plain", buffer: Buffer.alloc(300_000, "a") },
    { name: "zeros", mimeType: "application/octet-stream", buffer: Buffer.alloc(100) },
  ]);
  await page.getByRole("button", { name: "dot.png", exact: true }).click();
  await page.waitForFunction(() => document.querySelector("#preview img")?.naturalWidth === 1);
  await page.getByRole("button", { name: "long.txt", exact: true }).click();
  await seen("#preview p", "Showing the first 256 KiB.");
  await page.getByRole("button", { name: "zeros", exact: true }).click();
  await seen("#preview p", "This looks like a binary file.");
  await press("#preview", "Close");
});
await step("log lines of markup, searched and by level", async () => {
  await altered(
    "**/v2/sandboxes/*/logs*",
    () => ({
      json: { logs: [{ timestamp: "t", level: BAD, message: BAD, fields: { [BAD]: BAD } }] },
    }),
    async () => {
      await go(`#/sandboxes/${sandbox}/logs`);
      await seen("#logs", `t  ${BAD}  ${BAD}  ${BAD}=${BAD}`);
      await harmless();
    },
  );
  const asked = page.waitForRequest((r) => r.url().includes("level=error&search=zz"));
  await page.selectOption("#level", "error");
  await page.fill("#search", "zz");
  await asked;
  await seen("#logs", "No log lines.");
});
await step("pause, the paused view, and resume", async () => {
  await go(`#/sandboxes/${sandbox}/files`, "#one-acts");
  await press("#one-acts", "Pause");
  await seen("#paused", "This sandbox is paused.");
  await press("#paused", "Resume sandbox");
  await page.locator("#files-form").waitFor({ timeout: 15_000 });
  await go("#/sandboxes", "#list table");
  await page.locator("#list button").first().click();
  await press("#actions", "Pause");
  await seen("#list td", "paused");
  await page.locator("#list button").first().click();
  await press("#actions", "Resume");
  await seen("#list td", "running");
  await page.locator("#list button").first().click();
  await seen("#actions button", "Pause");
  await page.keyboard.press("Escape");
  await quiet();
});
await step("nodes: drain, ready, unhealthy, and one node", async () => {
  await go("#/nodes", "#nodes tbody tr");
  await press("#nodes", "Drain");
  await seen("#nodes td", "draining");
  await press("#nodes", "Mark ready");
  await seen("#nodes td", "ready");
  await press("#nodes", "Mark unhealthy");
  await seen("#nodes td", "unhealthy");
  await press("#nodes", "Mark ready");
  await page.locator("#nodes a").first().click();
  await seen("#node", "Sandboxes on this node");
  await seen("#node td", sandbox);
  await quiet();
});
await step("a server's name, address and state of markup", async () => {
  await altered(
    "**/admin/cluster",
    (c) => ({
      json: {
        ...c,
        members: c.members.map((m) => ({
          ...m,
          hostname: BAD,
          state: BAD,
          version: BAD,
          clusterURL: BAD,
          addrs: [BAD],
          node: { ...m.node, status: BAD, cpuModel: BAD, features: [BAD], os: BAD },
        })),
      },
    }),
    async () => {
      for (const [hash, at] of [
        ["#/", "#members td"],
        ["#/nodes", "#nodes td"],
        [`#/nodes/local`, "#node dd"],
      ]) {
        await go(hash);
        await seen(at, BAD);
        await harmless();
      }
    },
  );
});
await step("teams: a name of markup, find, view, kill all, delete", async () => {
  // Made with the program itself, as an operator would.
  const run = (...args) =>
    execFileSync("sudo", [
      "env",
      `MICROVM_HOME=${process.env.MICROVM_HOME}`,
      process.env.MICROVM_BIN,
      ...args,
    ]);
  const made = String(run("team", "create", BAD, "3")).trim();
  await go("#/teams", "#teams table");
  await seen("#teams strong", BAD);
  await page.fill("#team-words", "onerror");
  await page.waitForFunction(() => document.querySelectorAll("#teams tbody tr").length === 1);
  await press("#teams", "View sandboxes");
  await page.locator("#new-sandbox").waitFor();
  assert.equal(await page.locator("#new-form").isVisible(), false);
  await page.click("#new-sandbox");
  assert.equal(await page.inputValue("#team"), made);
  await page.locator("#new-team option", { hasText: BAD }).waitFor({ state: "attached" });
  await page.keyboard.press("Escape");
  await page.selectOption("#team", "");
  await go("#/teams", "#teams table");
  const row = (name) => page.locator("#teams tbody tr", { hasText: name });
  // The operator's own team, which has the sandbox.
  await row("local").getByRole("button", { name: "Kill all sandboxes" }).click();
  await row(BAD).getByRole("button", { name: "Delete team" }).click();
  await row(BAD).waitFor({ state: "detached" });
  await go("#/sandboxes");
  await none();
  await quiet();
});
await step("a team's key sees its sandboxes and no more", async () => {
  await page.click("#sign-out");
  assert.equal(await page.evaluate(() => sessionStorage.length), 0);
  assert.equal(await page.locator("#view *").count(), 0);
  await signIn(teamKey);
  await page.locator("#new-sandbox").waitFor();
  assert.equal(await page.locator("#new-form").isVisible(), false);
  await page.click("#new-sandbox");
  assert.equal(await page.locator("nav a:visible").count(), 1);
  await page.locator("#new-form button").click();
  await page.locator("#one-facts").waitFor({ timeout: 15_000 });
  await seen("#one", "running");
  await page.getByRole("link", { name: "Sandboxes", exact: true }).click();
  await seen("#started-chart figcaption", "started in the last 24 hours:");
  await page.locator("#list button").first().click();
  await press("#actions", "Kill");
  await page.locator("#none").waitFor({ timeout: 15_000 });
  await quiet();
});
await step("no key was ever in an address", async () => {
  for (const key of [admin, teamKey]) {
    assert.deepEqual(
      addresses.filter((a) => a.includes(key)),
      [],
    );
  }
});
assert.deepEqual(errors, []);
await browser.close();
console.log(`${failed} failed`);
process.exit(failed ? 1 : 0);
