import test from "node:test";
import assert from "node:assert/strict";

import {
  artifactSchemaForMode,
  contextBudgetForMode,
  gradeArtifactOutput,
  repeatedSuccessPromotionGate,
  resolveWorkMode,
} from "../app/lib/work-mode-policy.mjs";

test("resolves practical work modes from signals and text", () => {
  assert.equal(resolveWorkMode("find the bug in src/company_os/http_worker.rs", { coding: true }, "repo-intel"), "repo_diagnosis");
  assert.equal(resolveWorkMode("extract fields from this PDF", {}, ""), "document_extract");
  assert.equal(resolveWorkMode("should we choose BaseLayer or browser-use?", {}, ""), "decision_memo");
  assert.equal(
    resolveWorkMode(
      "Research three competitors and create a launch memo with supporting evidence, risks, and a next-step plan.",
      { actionable: true },
      "",
    ),
    "research_brief",
  );
});

test("context budgets and schemas are mode-specific", () => {
  assert.equal(contextBudgetForMode("repo_diagnosis").maxToolCalls, 8);
  assert.equal(artifactSchemaForMode("decision_memo").kind, "decision_memo");
});

test("promotion requires repeated cheap-graded success", () => {
  assert.equal(repeatedSuccessPromotionGate({ mode: "research_brief", successCount: 2, cheapGradePass: true }).promote_eligible, false);
  assert.equal(repeatedSuccessPromotionGate({ mode: "research_brief", successCount: 3, cheapGradePass: true }).promote_eligible, true);
});

test("cheap artifact grader checks schema, evidence, and terminal outcome", () => {
  const pass = gradeArtifactOutput({
    mode: "decision_memo",
    outputText: JSON.stringify({
      kind: "decision_memo",
      recommendation: "Ship native ReAct as default.",
      options: ["native", "multi-lane"],
      risks: ["lane sprawl"],
      evidence: ["turn_plan has work_mode", "retrieval tool registered"],
      terminal_outcome: "success",
    }),
    status: "success",
    evidenceArtifactSeen: true,
  });
  assert.equal(pass.passed, true);

  const fail = gradeArtifactOutput({
    mode: "repo_diagnosis",
    outputText: "Looks good.",
    status: "success",
  });
  assert.equal(fail.passed, false);
  assert.ok(fail.reasons.some((r) => String(r).includes("missing_required")));
});

test("cheap artifact grader extracts the final artifact from noisy worker logs", () => {
  const outputText = [
    'rlm step 1: {"id":"tool-call","result":{"ok":true}}',
    "worker reply:",
    JSON.stringify({
      kind: "repo_diagnosis",
      finding: "Power Mode routes are visible.",
      file_references: ["web/company-console/app/lib/power-mode.ts"],
      evidence: ["runtime console returned optional lanes", "Power Mode nav rendered"],
      fix_status: "verified",
      terminal_outcome: "success",
    }),
    "rlm_repl step=2: terminal DONE marker",
  ].join("\n");
  const grade = gradeArtifactOutput({
    mode: "repo_diagnosis",
    outputText,
    status: "success",
    evidenceItemCount: 2,
    evidenceArtifactSeen: true,
    fileReferencesSeen: true,
  });
  assert.equal(grade.passed, true);
  assert.equal(grade.terminal_outcome, "success");
  assert.deepEqual(grade.required_missing, []);
});
