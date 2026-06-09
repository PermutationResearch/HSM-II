import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const repo = resolve(root, "..", "..");

function read(path) {
  return readFileSync(resolve(repo, path), "utf8");
}

test("voice intent contract preserves evidence and forbids autonomous mutation", () => {
  const contract = read("web/company-console/app/lib/voice-to-verified-task.ts");

  [
    "create_task",
    "add_note",
    "start_run",
    "record_approval_intent",
  ].forEach((action) => assert.match(contract, new RegExp(`["']${action}["']`), `missing ${action}`));

  assert.match(contract, /rawTranscript/);
  assert.match(contract, /cleanedTranscript/);
  assert.match(contract, /cleanupProvider/);
  assert.match(contract, /voice cannot apply mutations/i);
  assert.match(contract, /mutation firewall/i);
  assert.match(contract, /buildVoiceEvidenceNote/);
});

test("voice-to-verified-task panel is visible, review-first, and accessible", () => {
  const panel = read("web/company-console/app/components/workspace/VoiceToVerifiedTaskPanel.tsx");
  const route = read("web/company-console/app/workspace/voice/page.tsx");
  const shell = read("web/company-console/app/components/console/ConsoleAppShell.tsx");

  assert.match(route, /VoiceToVerifiedTaskPanel/);
  assert.match(shell, /\/workspace\/voice/);
  assert.match(panel, /useOperatorDictation/);
  assert.match(panel, /Raw transcript/);
  assert.match(panel, /Cleaned command/);
  assert.match(panel, /Review before sending/);
  assert.match(panel, /aria-live="polite"/);
  assert.match(panel, /Mutation firewall/);
  assert.match(panel, /Voice can record approval intent, but it cannot apply mutations/);
  assert.match(panel, /data-testid="voice-to-verified-task"/);
});

test("voice docs explain reviewed intent path and no required FreeFlow dependency", () => {
  const docs = read("config/FREEFLOW_COMPANY_OS.md");

  assert.match(docs, /Voice-to-Verified-Task/);
  assert.match(docs, /reviewed intent/i);
  assert.match(docs, /not a mutation bypass/i);
  assert.match(docs, /FreeFlow remains optional/i);
});
