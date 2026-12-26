import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "../../../integrations/company-os-openui/node_modules/esbuild/lib/main.js";
import { compileVisual } from "../../../integrations/company-os-openui/compiler.mjs";
import { validateFormValues } from "../../../integrations/company-os-openui/form-values.mjs";
import { chromium } from "playwright";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const launch = () =>
  chromium.launch({ headless: true, channel: process.env.PLAYWRIGHT_CHROMIUM_CHANNEL });
test(
  "real Console components stream and recover inside a network-isolated iframe",
  { timeout: 60000 },
  async () => {
    const { outputFiles } = await build({
      entryPoints: [path.join(root, "scripts/openui-browser-fixture.tsx")],
      bundle: true,
      write: false,
      format: "iife",
      jsx: "automatic",
      define: {
        "process.env.NODE_ENV": '"production"',
        "process.env.NEXT_PUBLIC_COMPANY_OPENUI": "undefined",
      },
      alias: { "@": root },
    });
    const runtime = await readFile(path.join(root, "public/vendor/openui/renderer.js"));
    let savedState = {};
    let savedRevision = 0;
    const operations = [];
    const formSource =
      'root = Stack([Form("profile", "Profile details", [{name:"name",label:"Name",type:"text",required:true},{name:"count",label:"Count",type:"number",min:1,max:5,initialValue:1},{name:"team",label:"Team",type:"select",options:["Research","Operations"]},{name:"consent",label:"Consent",type:"checkbox"}], "Send for review")])';
    const server = createServer(async (request, response) => {
      if (request.url === "/api/openui" && request.method === "POST") {
        try {
          let body = "";
          for await (const chunk of request) body += chunk;
          const input = JSON.parse(body);
          operations.push(input);
          const document = await compileVisual(
            input.operation === "compile" ? input.source : formSource,
            { isStreaming: input.isStreaming },
          );
          let result;
          if (input.operation === "compile") result = { document };
          else if (input.operation === "read")
            result = { document, state: savedState, surface: { revision: savedRevision } };
          else {
            if (input.expectedRevision !== savedRevision) {
              response.statusCode = 409;
              response.setHeader("content-type", "application/json");
              response.end(JSON.stringify({ error: "Surface revision conflict" }));
              return;
            }
            assert.match(input.idempotencyKey, /^[0-9a-f-]{36}$/);
            assert.equal(input.companyId, "fixture-company");
            assert.equal(input.surfaceId, "fixture-surface");
            assert.equal(input.formId, "profile");
            savedState = {
              profile: validateFormValues(document.root.props.children[0].props, input.values, {
                partial: input.operation === "save",
              }),
            };
            result = { revision: ++savedRevision };
          }
          response.setHeader("content-type", "application/json");
          response.end(JSON.stringify(result));
        } catch (error) {
          response.statusCode = 400;
          response.setHeader("content-type", "application/json");
          response.end(JSON.stringify({ error: error.message }));
        }
        return;
      }
      if (request.url === "/fixture.js") {
        response.setHeader("content-type", "text/javascript");
        response.end(outputFiles[0].contents);
      } else if (request.url === "/vendor/openui/renderer.js") {
        response.setHeader("content-type", "text/javascript");
        response.end(runtime);
      } else {
        response.setHeader("content-type", "text/html");
        response.end(
          '<!doctype html><html><body style="background:#101113"><div id="root"></div><script src="/fixture.js"></script></body></html>',
        );
      }
    });
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    let browser;
    try {
      browser = await launch();
      const page = await browser.newPage({ viewport: { width: 800, height: 900 } });
      const errors = [];
      const external = [];
      const requests = [];
      page.on("pageerror", (error) => errors.push(error.message));
      page.on("request", (request) => {
        requests.push(request.url());
        if (!request.url().startsWith("http://127.0.0.1:") && !request.url().startsWith("about:"))
          external.push(request.url());
      });
      await page.goto(`http://127.0.0.1:${server.address().port}/openui-fixture`);
      const frame = page.frameLocator('iframe[title="Agent-generated visual"]');
      await frame.getByRole("heading", { name: "Quarterly revenue" }).waitFor();
      assert.equal(
        await frame.getByRole("listitem", { name: /^Q[12]: / }).count(),
        2,
        "each bar renders as a labeled row",
      );
      assert.equal(await frame.getByText("$120k", { exact: true }).count(), 1);
      await frame.getByText("View chart data").click();
      assert.equal(await frame.getByRole("columnheader", { name: "Value" }).count(), 1);
      await page.getByText("Stream partial", { exact: true }).click();
      await frame.getByText("Streaming", { exact: true }).waitFor();
      await page.getByText("Finish reply", { exact: true }).click();
      await frame.getByRole("heading", { name: "Quarterly revenue" }).waitFor();
      await page.setViewportSize({ width: 390, height: 850 });
      const bounds = await page.locator("iframe").boundingBox();
      assert.ok(
        bounds.width <= 390 && bounds.height >= 100 && bounds.height <= 4000,
        JSON.stringify(bounds),
      );
      const screenshot = await page.screenshot({
        path: path.join(tmpdir(), "company-os-openui-console.png"),
        fullPage: true,
      });
      assert.ok(screenshot.length > 0, "Console screenshot must be nonempty");
      await page.getByText("Local calculator", { exact: true }).click();
      await frame.getByRole("heading", { name: "Team estimate" }).waitFor();
      await frame.getByText("$232.00", { exact: true }).waitFor();
      const requestsBefore = requests.length;
      const slider = frame.getByRole("slider", { name: "Seats" });
      await slider.focus();
      await slider.press("ArrowRight");
      await frame.getByText("$261.00", { exact: true }).waitFor();
      assert.equal(requests.length, requestsBefore, "local interaction made a network request");
      await page.getByText("Update calculator caption", { exact: true }).click();
      await frame.getByText("Illustrative monthly price updated", { exact: true }).waitFor();
      assert.equal(
        await slider.inputValue(),
        "9",
        "streamed updates must preserve the seat choice",
      );
      await page.getByText("Route explorer", { exact: true }).evaluate((button) => button.click());
      await frame.getByRole("heading", { name: "City walk" }).waitFor();
      await frame.getByRole("button", { name: "Show Museum" }).click();
      await frame.getByRole("button", { name: "Add to route" }).click();
      await frame.getByText("2 of 2 stops in your route").waitFor();
      await frame.getByRole("button", { name: "Outside" }).click();
      await frame.getByRole("heading", { name: "Park" }).waitFor({ timeout: 3000 });
      await frame.getByRole("button", { name: "All", exact: true }).click();
      await page
        .getByText("Update route caption", { exact: true })
        .evaluate((button) => button.click());
      await frame
        .getByText("Updated coordinate overview; connections are illustrative, not directions")
        .waitFor();
      assert.equal(
        await frame.getByText("2 of 2 stops in your route").count(),
        1,
        "route edit was lost on a streamed update",
      );
      await page.getByText("Formula tool", { exact: true }).evaluate((button) => button.click());
      await frame.getByRole("heading", { name: "Split a bill" }).waitFor();
      await frame.getByText("$20.00").waitFor();
      const bill = frame.getByRole("slider", { name: /Bill/ });
      await bill.focus();
      await bill.press("ArrowRight");
      await frame.getByText("$20.25").waitFor();
      await page.getByText("3D explainer", { exact: true }).evaluate((button) => button.click());
      await frame.getByRole("heading", { name: "Axes" }).waitFor();
      const originalX = await frame.locator("svg line").getAttribute("x2");
      const yaw = frame.getByRole("slider", { name: /Yaw/ });
      await yaw.focus();
      await yaw.press("ArrowRight");
      assert.notEqual(
        await frame.locator("svg line").getAttribute("x2"),
        originalX,
        "3D view did not rotate",
      );
      const isolation = await page.frames()[1].evaluate(() => {
        let denied = false;
        try {
          void parent.document.body;
        } catch {
          denied = true;
        }
        return {
          denied,
          csp: document.querySelector('meta[http-equiv="Content-Security-Policy"]').content,
        };
      });
      assert.equal(isolation.denied, true);
      assert.match(isolation.csp, /connect-src 'none'/);
      await page.getByText("General form", { exact: true }).click();
      await frame.getByRole("heading", { name: "Profile details" }).waitFor();
      const beforeForm = requests.length;
      await frame.getByLabel("Name", { exact: true }).fill("Ada");
      await frame.getByLabel("Count", { exact: true }).fill("3");
      await frame.getByLabel("Team", { exact: true }).selectOption("Research");
      await frame.getByLabel("Consent", { exact: true }).check();
      assert.equal(requests.length, beforeForm, "local form edits made requests");
      await page.getByText("Stream form update", { exact: true }).click();
      await frame.locator("button:disabled").waitFor();
      await page.getByText("Finish form update", { exact: true }).click();
      await frame.locator("button:not(:disabled)").waitFor();
      assert.equal(await frame.getByLabel("Name", { exact: true }).inputValue(), "Ada");
      await page.getByRole("button", { name: "Save draft" }).click();
      try {
        await page.getByText("Draft saved.", { exact: true }).waitFor({ timeout: 5000 });
      } catch (cause) {
        throw new Error(
          `${cause.message}\nMock operations: ${JSON.stringify(operations)}\nHost: ${await page.locator("body").innerText()}`,
        );
      }
      assert.deepEqual(savedState.profile, {
        name: "Ada",
        count: 3,
        team: "Research",
        consent: true,
      });
      await page.reload();
      await page.getByText("General form", { exact: true }).click();
      await frame.getByLabel("Name", { exact: true }).waitFor();
      assert.equal(
        await frame.getByLabel("Name", { exact: true }).inputValue(),
        "Ada",
        "mock persisted state restored after reload",
      );
      await frame.getByLabel("Count", { exact: true }).fill("6");
      await frame.getByRole("button", { name: "Send for review" }).click();
      await frame.getByRole("alert").waitFor();
      assert.equal(
        operations.filter((op) => op.operation === "submit").length,
        0,
        "invalid form crossed host bridge",
      );
      await frame.getByLabel("Count", { exact: true }).fill("3");
      savedRevision++; // Another writer advances the persisted surface.
      await frame.getByRole("button", { name: "Send for review" }).click();
      await page.getByText(/conflict|changed/i).waitFor({ timeout: 5000 });
      assert.equal(
        await frame.getByLabel("Name", { exact: true }).inputValue(),
        "Ada",
        "conflict erased the unsaved form",
      );
      const conflicted = operations.find((op) => op.operation === "submit");
      await frame.getByRole("button", { name: "Send for review" }).click();
      try {
        await page
          .getByText("Response queued for the agent.", { exact: true })
          .waitFor({ timeout: 5000 });
      } catch (cause) {
        throw new Error(
          `${cause.message}\nMock operations: ${JSON.stringify(operations)}\nHost: ${await page.locator("body").innerText()}\nFrame: ${await frame.locator("body").innerText()}\nValidity: ${JSON.stringify(await frame.locator("form").evaluate((form) => Array.from(form.elements).map((el) => ({ name: el.name, value: el.value, valid: el.validity?.valid, message: el.validationMessage }))))}\nErrors: ${JSON.stringify(errors)}`,
        );
      }
      const submissions = operations.filter((op) => op.operation === "submit");
      assert.equal(submissions.length, 2);
      assert.equal(submissions[1].expectedRevision, 2, "retry uses refreshed revision");
      assert.notEqual(
        submissions[1].idempotencyKey,
        conflicted.idempotencyKey,
        "conflict retry needs a new operation key",
      );
      await page.getByText("Unsupported component", { exact: true }).click();
      // Switch back to ephemeral rendering to exercise server admission failure.
      await page.getByText("Local calculator", { exact: true }).click();
      await frame.getByRole("heading", { name: "Team estimate" }).waitFor();
      await page.getByText("Unsupported component", { exact: true }).click();
      await page
        .getByText("Visual content is incomplete or contains unsupported components.", {
          exact: true,
        })
        .waitFor();
      assert.equal(await page.locator("iframe").count(), 0);

      assert.deepEqual(external, []);
      assert.deepEqual(errors, []);
    } finally {
      await browser?.close();
      await new Promise((resolve) => server.close(resolve));
    }
  },
);

test(
  "actual Zeron host document renders the same OpenUI fixture in its nested sandbox",
  { timeout: 30000, skip: !process.env.COMPANY_OS_OPENUI_NATIVE_DOCUMENT },
  async () => {
    const document = await readFile(process.env.COMPANY_OS_OPENUI_NATIVE_DOCUMENT, "utf8");
    const browser = await launch();
    try {
      const page = await browser.newPage({ viewport: { width: 800, height: 900 } });
      // Commit an opaque origin before Chrome creates the sandboxed child frame.
      await page.goto("data:text/html,");
      const errors = [];
      const finishedRequests = [];
      page.on("pageerror", (error) => errors.push(error.message));
      page.on("requestfinished", (request) => finishedRequests.push(request.url()));
      await page.setContent(document);
      const frame = page.frameLocator("iframe#visualization");
      await frame.getByRole("heading", { name: "Quarterly revenue" }).waitFor();
      // The pinned desktop renderer uses SVG bars with an accessible data table.
      const chart = frame.getByRole("figure", { name: "Illustrative data; USD thousands" });
      const graphic = chart.getByRole("img", { name: "Revenue. Illustrative data; USD thousands" });
      assert.deepEqual(await graphic.locator("text").allTextContents(), ["Q1", "Q2"]);
      assert.equal(await graphic.locator("rect").count(), 2);
      await chart.getByText("View chart data").click();
      assert.deepEqual(await chart.getByRole("cell").allTextContents(), ["Q1", "20", "Q2", "100"]);
      assert.equal(await frame.getByText("$120k", { exact: true }).count(), 1);
      assert.equal(
        await frame.getByText("</script><script>parent.postMessage", { exact: false }).count(),
        1,
      );
      await page.waitForFunction(() => document.title.startsWith("zeron-visual-height:"));
      const height = Number((await page.title()).split(":")[1]);
      assert.ok(height >= 120 && height <= 4000, String(height));
      assert.notEqual(height, 3999, "model source executed instead of rendering as text");
      const denied = await page.frames()[1].evaluate(async () => {
        let host = false,
          network = false;
        try {
          void parent.document.body;
        } catch {
          host = true;
        }
        try {
          await fetch("https://attacker.invalid/pixel");
        } catch {
          network = true;
        }
        return { host, network };
      });
      assert.deepEqual(denied, { host: true, network: true });
      assert.deepEqual(finishedRequests, []);
      assert.deepEqual(errors, []);
      const screenshot = await page.screenshot({
        path: path.join(tmpdir(), "company-os-openui-native.png"),
        fullPage: true,
      });
      assert.ok(screenshot.length > 0, "Native screenshot must be nonempty");
    } finally {
      await browser.close();
    }
  },
);

test(
  "actual Zeron compiled host runs map, calculator and 3D controls offline",
  { timeout: 30000, skip: !process.env.COMPANY_OS_OPENUI_INTERACTIVE_NATIVE_DOCUMENT },
  async () => {
    const document = await readFile(
      process.env.COMPANY_OS_OPENUI_INTERACTIVE_NATIVE_DOCUMENT,
      "utf8",
    );
    const source = await readFile(
      path.resolve(root, "../../integrations/company-os-openui/fixtures/interactive.openui"),
      "utf8",
    );
    const compiled = await compileVisual(source);
    const browser = await launch();
    try {
      const page = await browser.newPage({ viewport: { width: 800, height: 900 } });
      // Commit an opaque origin before Chrome creates the sandboxed child frame.
      await page.goto("data:text/html,");
      const external = [];
      page.on("request", (request) => external.push(request.url()));
      await page.setContent(document);
      await page.waitForFunction(
        () => "zeronOpenUIUpdate" in window && document.title.startsWith("zeron:openui:"),
      );
      await page.evaluate((data) => window.zeronOpenUIUpdate(data), {
        type: "company-os:openui-compiled",
        document: compiled,
        state: {},
        canSubmit: false,
      });
      const frame = page.frameLocator("iframe#visualization");
      await frame.getByRole("heading", { name: "City walk" }).waitFor();
      await frame.getByRole("button", { name: "Show Museum" }).click();
      await frame.getByRole("button", { name: "Add to route" }).click();
      await frame.getByText("2 of 2 stops in your route").waitFor();
      await frame.getByText("$20.00").waitFor();
      const bill = frame.getByRole("slider", { name: /Bill/ });
      await bill.focus();
      await bill.press("ArrowRight");
      await frame.getByText("$20.25").waitFor();
      const x = await frame.locator('svg[role="img"] line').getAttribute("x2");
      const yaw = frame.getByRole("slider", { name: /Yaw/ });
      await yaw.focus();
      await yaw.press("ArrowRight");
      assert.notEqual(await frame.locator('svg[role="img"] line').getAttribute("x2"), x);
      assert.deepEqual(external, []);
    } finally {
      await browser.close();
    }
  },
);
