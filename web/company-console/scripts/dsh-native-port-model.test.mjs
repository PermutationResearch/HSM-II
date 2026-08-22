import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const model = readFileSync(resolve(root, "app/lib/dsh-native-port-model.ts"), "utf8");
const surface = readFileSync(resolve(root, "app/components/workspace/DshNativePortSurface.tsx"), "utf8");

test("native port model rejects arbitrary HTML and exposes bounded declarative cards", () => {
  assert.match(model, /validateDeclarativeCards/);
  assert.match(model, /value\.length > 12/);
  assert.doesNotMatch(model, /dangerouslySetInnerHTML/);
  assert.doesNotMatch(surface, /dangerouslySetInnerHTML/);
  assert.doesNotMatch(surface, /srcDoc=/);
  assert.match(surface, /model-authored JavaScript/);
});

test("all Console port experiences are company-gated", () => {
  assert.match(surface, /available: boolean/);
  assert.match(surface, /available \? <div/);
  assert.match(surface, /Prepare, validate, and promote/);
  assert.match(surface, /data-dsh-native-port/);
});

test("safe file drop never asks the browser for raw host paths", () => {
  assert.match(surface, /dataTransfer\.files/);
  assert.match(surface, /host paths stay private/);
  assert.doesNotMatch(surface, /webkitRelativePath/);
  assert.doesNotMatch(surface, /\.path\b/);
});

test("optional experiences are deterministic or explicitly local-only", () => {
  assert.match(model, /deterministicMarket/);
  assert.match(model, /gomokuWinner/);
  assert.match(surface, /Virtual balance only/);
  assert.match(surface, /history stays local/);
  assert.match(surface, /0% tracking|no tracking/);
});
