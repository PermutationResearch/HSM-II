import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { resolveFirstRunExecution } from "../app/lib/first-run-execution.ts";

test("companion installs stay UI-only and point to the host-managed execution path", () => {
  const result = resolveFirstRunExecution("openrouter", {
    label: "Company OS runtime",
    worker: null,
  });

  assert.equal(result.canRun, false);
  assert.equal(result.mode, "ui-only");
  assert.match(result.nextAction, /Codex or Claude/i);
});

test("the selected provider enables first-run execution only when the runtime proves it active", () => {
  const result = resolveFirstRunExecution("openrouter", {
    label: "Worker · OpenRouter · openai/gpt-oss-120b:free",
    worker: {
      primary_provider: "openrouter",
      ollama_model: "openai/gpt-oss-120b:free",
      llm_providers: ["openrouter"],
    },
  });

  assert.equal(result.canRun, true);
  assert.equal(result.mode, "openrouter");
  assert.equal(result.nextAction, null);
});

test("a provider mismatch fails closed before governed work is created", () => {
  const result = resolveFirstRunExecution("openrouter", {
    label: "Worker · Ollama · qwen2.5:3b",
    worker: {
      primary_provider: "ollama",
      ollama_model: "qwen2.5:3b",
      llm_providers: ["ollama"],
    },
  });

  assert.equal(result.canRun, false);
  assert.equal(result.mode, "ui-only");
  assert.match(result.nextAction, /Local/i);
});

test("UI-only mode never dispatches even when a worker is available", () => {
  const result = resolveFirstRunExecution("ui-only", {
    label: "Worker · OpenRouter · openai/gpt-oss-120b:free",
    worker: {
      primary_provider: "openrouter",
      ollama_model: "openai/gpt-oss-120b:free",
      llm_providers: ["openrouter"],
    },
  });

  assert.equal(result.canRun, false);
  assert.equal(result.mode, "ui-only");
  assert.equal(result.nextAction, null);
});

test("configured providers without an active primary provider remain fail-closed", () => {
  const result = resolveFirstRunExecution("openrouter", {
    worker: { llm_providers: ["openrouter"] },
  });

  assert.equal(result.canRun, false);
  assert.equal(result.mode, "ui-only");
});

test("both first-run actions are gated and runtime validation precedes task creation", () => {
  const component = readFileSync(
    resolve(import.meta.dirname, "../app/components/workspace/FirstRunOnboarding.tsx"),
    "utf8",
  );
  const runStart = component.indexOf("async function runProofDemo");
  const runEnd = component.indexOf("return (", runStart);
  const runProof = component.slice(runStart, runEnd);
  const validation = runProof.indexOf("resolveFirstRunExecution(modelChoice, runtimeSnapshot)");
  const rejection = runProof.indexOf("if (!decision.canRun)", validation);
  const taskCreation = runProof.indexOf("/tasks`,", rejection);

  assert.ok(validation >= 0, "run path must resolve execution against a fresh runtime snapshot");
  assert.ok(rejection > validation, "failed provider validation must stop the run path");
  assert.ok(taskCreation > rejection, "provider validation must happen before the task POST");
  assert.match(component, /disabled=\{busy !== null \|\| !canRun\}[^>]*data-testid="company-wedge-run"/);
  assert.match(component, /disabled=\{busy !== null \|\| !execution\.canRun \|\| !samplePrompt\.trim\(\)\}/);
});
