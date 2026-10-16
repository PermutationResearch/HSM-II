import assert from "node:assert/strict";
import test from "node:test";
import { parseEffectcraftPlan, applyEffectcraftPlan } from "../app/lib/effectcraft-plan.ts";

const plan = { title: "Company update", subtitle: "A clearer next step", background: "#112233", foreground: "#ffffff", duration: 8, fadeIn: 1, summary: "White titles fade in over a dark background." };

test("invalid model output cannot create editor work", async () => {
  let executions = 0;
  const editor = { execute: async () => { executions++; }, renderFrame: async () => ({ png: "AAAA" }) };
  for (const invalid of [{ ...plan, script: "alert(1)" }, { ...plan, duration: Infinity }, { ...plan, background: "url(https://example.com)" }, { ...plan, title: "" }, { ...plan, fadeIn: 8 }]) {
    await assert.rejects(applyEffectcraftPlan(editor, invalid));
  }
  assert.equal(executions, 0);
});

test("a reviewed plan creates separate editable title layers and returns its frame", async () => {
  const commands = [];
  let layer = 0;
  const editor = {
    execute: async (command, params) => { commands.push({ command, params }); return command === "comp.new" ? { comp: 17 } : { layer: ++layer }; },
    renderFrame: async (params) => { assert.equal(params.comp, 17); assert.equal(params.time, 1); return { png: "AAAA" }; },
  };
  const result = await applyEffectcraftPlan(editor, plan);
  assert.equal(result.comp, 17);
  assert.equal(result.preview, "data:image/png;base64,AAAA");
  const titles = commands.filter(({ command }) => command === "layer.newText");
  assert.deepEqual(titles.map(({ params }) => params.text), [plan.title, plan.subtitle]);
  assert.equal(commands.filter(({ command }) => command === "prop.addKey").length, 4);
});

test("editor failure is reported instead of claiming a completed composition", async () => {
  const editor = { execute: async () => { throw new Error("Editor unavailable"); }, renderFrame: async () => ({ png: "AAAA" }) };
  await assert.rejects(applyEffectcraftPlan(editor, plan), /Editor unavailable/);
  assert.deepEqual(parseEffectcraftPlan(plan), plan);
});
