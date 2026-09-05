import assert from "node:assert/strict";
import test from "node:test";

import {
  companyOsResultJson,
  companyOsResultNextAction,
  companyOsResultVerification,
  normalizeCompanyOsResult,
  parseCompanyOsResult,
} from "../app/lib/company-os-result-model.ts";

function envelope(overrides = {}) {
  return {
    schema: "hsm.company_os.result.v1",
    kind: "task_list",
    outcome: { state: "succeeded" },
    subject: {
      company_id: "company-1",
      type: "task_list",
      task_id: null,
      run_id: null,
    },
    presentation: {
      title: "Task list",
      summary: "One task is available.",
      status_label: "Succeeded",
      highlights: [{ label: "Count", value: "1" }],
    },
    data: {
      schema: "hsm.company_os.task_list.v1",
      verified: true,
      tasks: [{ id: "task-1", title: "Prepare the brief" }],
    },
    authority: {
      source: "company_os",
      payload_schema: "hsm.company_os.task_list.v1",
      observed_at: "2026-09-03T12:00:00.000Z",
      snapshot: null,
      watermark: "event-4",
      evidence_refs: [{ kind: "task_event", id: "event-4", event_seq: 4 }],
    },
    governance: {
      disposition: "read_only",
      result_withheld: false,
    },
    bounds: {
      payload_bytes: 512,
      max_bytes: 262144,
      truncated: false,
      returned: 1,
      total: 1,
      limit: 50,
      next_cursor: null,
      omissions: [],
    },
    links: [
      {
        rel: "console",
        label: "Open in Company OS Console",
        href: "https://console.example.test/workspace/issues",
      },
    ],
    ...overrides,
  };
}

test("normalizes a valid envelope and keeps bounded presentation fields safe", () => {
  const normalized = normalizeCompanyOsResult(envelope({
    presentation: {
      ...envelope().presentation,
      title: "Task\u0000 list",
    },
  }));

  assert.ok(normalized);
  assert.equal(normalized.presentation.title, "Task  list");
  assert.equal(normalized.authority.evidence_refs[0]?.id, "event-4");
  assert.equal(normalized.links[0]?.href, "https://console.example.test/workspace/issues");
});

test("finds nested structuredContent envelopes in MCP-shaped responses", () => {
  const parsed = parseCompanyOsResult({
    content: [{ type: "text", text: "The operator result is attached." }],
    structuredContent: envelope(),
  });

  assert.equal(parsed?.schema, "hsm.company_os.result.v1");
  assert.equal(parsed?.kind, "task_list");
});

test("extracts fenced JSON and embedded assistant-text envelopes", () => {
  const fenced = parseCompanyOsResult(`Result:\n\`\`\`json\n${JSON.stringify(envelope())}\n\`\`\``);
  const embedded = parseCompanyOsResult(`Company OS response: ${JSON.stringify(envelope())}`);

  assert.equal(fenced?.subject.company_id, "company-1");
  assert.equal(embedded?.presentation.status_label, "Succeeded");
});

test("rejects an invalid schema and drops unsafe or non-HTTPS links", () => {
  assert.equal(normalizeCompanyOsResult(envelope({ schema: "hsm.other.result.v1" })), null);
  assert.equal(normalizeCompanyOsResult(envelope({
    authority: { ...envelope().authority, source: "untrusted_adapter" },
  })), null);

  const normalized = normalizeCompanyOsResult(envelope({
    links: [
      { rel: "console", label: "Unsafe", href: "javascript:alert(1)" },
      { rel: "task", label: "HTTP", href: "http://console.example.test/task-1" },
    ],
  }));
  assert.ok(normalized);
  assert.deepEqual(normalized.links, []);
});

test("keeps verification and truncation explicit", () => {
  const notVerified = normalizeCompanyOsResult(envelope({
    data: { schema: "hsm.company_os.task_list.v1", verified: false },
  }));
  assert.ok(notVerified);
  assert.equal(companyOsResultVerification(notVerified).state, "not_verified");
  assert.match(companyOsResultNextAction(notVerified), /evidence|verification/i);

  const bounded = normalizeCompanyOsResult(envelope({
    data: null,
    bounds: {
      payload_bytes: 262145,
      max_bytes: 262144,
      truncated: true,
      returned: null,
      total: null,
      limit: null,
      next_cursor: "cursor-1",
      omissions: ["canonical payload omitted"],
    },
  }));
  assert.ok(bounded);
  assert.match(companyOsResultJson(bounded), /payload omitted/i);
});
