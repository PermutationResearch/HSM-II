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
      // An acknowledgement leaves the last title in place until the next
      // postMessage arrives. Wait for an actual transition before reading it.
      const events = [];
      for (let i = 0; i < 20; i++) {
        const lastId = events.at(-1)?.id ?? 0;
        await page.waitForFunction((previous) => {
          const prefix = "zeron:openui:";
          const title = window.document.title;
          return title.startsWith(prefix) && JSON.parse(title.slice(prefix.length)).id > previous;
        }, lastId);
        const event = JSON.parse((await page.title()).slice("zeron:openui:".length));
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
