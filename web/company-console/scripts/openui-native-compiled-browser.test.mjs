import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { chromium } from "playwright";
import { compileVisual } from "../../../integrations/company-os-openui/compiler.mjs";

test(
  "native compiled document preserves drafts and queues isolated form events",
  { skip: !process.env.COMPANY_OS_OPENUI_COMPILED_DOCUMENT, timeout: 60000 },
  async () => {
    const html = await readFile(process.env.COMPANY_OS_OPENUI_COMPILED_DOCUMENT, "utf8");
    const browser = await chromium.launch({
      headless: true,
      channel: process.env.PLAYWRIGHT_CHROMIUM_CHANNEL,
    });
    try {
      const page = await browser.newPage();
      const errors = [];
      const requests = [];
      await page.goto("data:text/html,");
      page.on("pageerror", (e) => errors.push(e.message));
      page.on("request", (r) => requests.push(r.url()));
      await page.setContent(html);
      await page.waitForFunction(() => document.title.startsWith("zeron:openui:"));
      const source =
        'root = Stack([Form("profile","Profile",[{name:"name",label:"Name",type:"text",required:true}],"Review")])';
      const document = await compileVisual(source);
      const update = {
        type: "company-os:openui-compiled",
        document,
        state: { profile: { name: "Saved" } },
        canSubmit: true,
      };
      await page.evaluate((data) => window.zeronOpenUIUpdate(data), update);
      const frame = page.frameLocator("#visualization");
      await frame.getByLabel("Name").waitFor();
      assert.equal(await frame.getByLabel("Name").inputValue(), "Saved");
      await frame.getByLabel("Name").fill("Edited");
      await frame.getByRole("button", { name: "Review" }).click();
      const events = [];
      for (let i = 0; i < 20; i++) {
        // An empty queue leaves the last acknowledged title in place. The
        // iframe can post the submit after we have already drained the state.
        const next = await page.waitForFunction(
          (lastId) => {
            const prefix = "zeron:openui:";
            const title = document.title;
            if (!title.startsWith(prefix)) return false;
            const event = JSON.parse(title.slice(prefix.length));
            return event.id > lastId && event;
          },
          events.at(-1)?.id ?? 0,
          { timeout: 5000 },
        );
        const event = await next.jsonValue();
        await next.dispose();
        events.push(event);
        await page.evaluate((id) => window.zeronOpenUIAck(id), event.id);
        if (event.data.type === "company-os:openui-submit") break;
      }
      assert.ok(
        events.some(
          (e) =>
            e.data.type === "company-os:openui-state" && e.data.state.profile.name === "Edited",
        ),
      );
      assert.ok(
        events.some(
          (e) => e.data.type === "company-os:openui-submit" && e.data.values.name === "Edited",
        ),
      );
      const updatedDocument = await compileVisual(source.replace('"Profile"', '"Updated profile"'));
      await page.evaluate((data) => window.zeronOpenUIUpdate(data), {
        ...update,
        document: updatedDocument,
        state: { profile: { name: "Saved" } },
      });
      await frame.getByRole("heading", { name: "Updated profile" }).waitFor();
      assert.equal(await frame.getByLabel("Name").inputValue(), "Edited");
      assert.deepEqual(errors, []);
      assert.deepEqual(requests, []);
    } finally {
      await browser.close();
    }
  },
);
