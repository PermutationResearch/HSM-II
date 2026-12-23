import test from "node:test";
import assert from "node:assert/strict";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { loadCompanyRecords, CompanyRecords } from "../app/components/workspace/CompanyRecords.tsx";

const companyId = "aaaaaaa1-aaaa-4aaa-aaaa-aaaaaaaaaaaa";
const query = "Why delay maintenance & inspection?";
const record = {
  task: { id: "task-42", title: "Repair roof", state: "blocked" },
  entities: { project_id: "p42", project: "Tower", goal: "Winter readiness" },
  documents: [
    { id: "doc1", title: "Inspection notes", source: "external", revision: 2, sha256: "doc-hash" },
  ],
  decisions: [
    {
      id: "d1",
      question: "Which contractor?",
      dri: "Ops lead",
      digest: "decision-hash",
      events: [
        {
          sequence: 3,
          kind: "outcome_observed",
          digest: "e3",
          body: { summary: "Inspection passed" },
        },
        {
          sequence: 2,
          kind: "decision_resolved",
          digest: "e2",
          body: { option_key: "team-b", decided_by: "Ada" },
        },
        {
          sequence: 1,
          kind: "human_intervention_recorded",
          digest: "e1",
          body: { rationale: "Faster response" },
        },
      ],
    },
  ],
};
const answer = {
  company_id: companyId,
  records: [record],
  per_relation_limit: 10,
  can_read_decisions: true,
};

async function search(signal) {
  const data = await loadCompanyRecords(companyId, query, signal);
  return renderToStaticMarkup(React.createElement(CompanyRecords, { data }));
}

test("the signed-in company search links task and project with document and decision evidence", async (t) => {
  const { signal } = new AbortController();
  t.mock.method(globalThis, "fetch", async (url, init) => {
    assert.equal(
      url,
      `/api/company/companies/${companyId}/schema-catalog/ask?${new URLSearchParams({ q: query })}`,
    );
    assert.equal(init.credentials, "same-origin");
    assert.equal(init.cache, "no-store");
    assert.equal(init.signal, signal);
    return Response.json(answer);
  });
  const html = await search(signal);
  for (const value of [
    "/workspace/issues?focus=task-42",
    "Repair roof",
    "blocked",
    "/workspace/issues?project=p42",
    "Tower",
    "Winter readiness",
    "Inspection notes",
    "doc-hash",
    "Which contractor?",
    "Ops lead",
    "Faster response",
    "team-b",
    "Ada",
    "Inspection passed",
    "decision-hash",
  ]) {
    assert.ok(html.includes(value), `missing ${value}`);
  }
});

test("shared search drops decision evidence without explicit permission", async (t) => {
  t.mock.method(globalThis, "fetch", async () =>
    Response.json({ ...answer, can_read_decisions: false }),
  );
  const html = await search();
  assert.match(html, /Inspection notes/);
  assert.match(html, /decisions are restricted/i);
  assert.doesNotMatch(html, /contractor|decision-hash|team-b|Faster response|Inspection passed/);
});

test("a response from a different company must not render", async (t) => {
  t.mock.method(globalThis, "fetch", async () => Response.json({ ...answer, company_id: "other" }));
  await assert.rejects(search(), /company/i);
});

test("an access denial is distinct from no records", async (t) => {
  t.mock.method(globalThis, "fetch", async () => Response.json({}, { status: 403 }));
  await assert.rejects(search(), /access/i);
});

test("an empty result does not claim an answer", async (t) => {
  t.mock.method(globalThis, "fetch", async () => Response.json({ ...answer, records: [] }));
  assert.match(await search(), /No linked tasks/i);
});

const memory = {
  kind: "memory",
  id: "mem-17",
  title: "Maintenance handoff",
  quote: "Inspect the <roof> before winter.\nWork starts Tuesday.",
  updated_at: "2026-11-29T13:15:00Z",
  revision: null,
  sha256: null,
  task_id: null,
};
const documentSource = {
  ...memory,
  kind: "document",
  id: "doc-18",
  title: "Roof survey",
  quote: "Inspection completed on Tuesday.",
  revision: 4,
  sha256: "sha256:survey-digest",
  task_id: "19999999-aaaa-4aaa-aaaa-aaaaaaaaaaaa",
};

test("a memory without a task appears as attributed untrusted plain text", async (t) => {
  t.mock.method(globalThis, "fetch", async () =>
    Response.json({ ...answer, records: [], sources: [memory], can_read_decisions: false }),
  );
  const html = await search();
  assert.match(html, /untrusted/i);
  assert.match(
    html,
    /<blockquote[^>]*>Inspect the &lt;roof&gt; before winter.\nWork starts Tuesday.<\/blockquote>/,
  );
  for (const value of [memory.title, memory.id, memory.updated_at, "Memory"]) {
    assert.ok(html.includes(value), `missing ${value}`);
  }
  assert.doesNotMatch(html, /<roof>|revision null|\/workspace\/issues|No linked tasks/);
});

test("document quotes retain their revision, digest and linked task beside task results", async (t) => {
  t.mock.method(globalThis, "fetch", async () =>
    Response.json({ ...answer, sources: [documentSource] }),
  );
  const html = await search();
  for (const value of [
    documentSource.title,
    documentSource.id,
    documentSource.quote,
    "revision 4",
    documentSource.sha256,
    `/workspace/issues?focus=${documentSource.task_id}`,
    record.task.title,
  ]) {
    assert.ok(html.includes(value), `missing ${value}`);
  }
});

test("a quote without a source identifier fails validation", async (t) => {
  t.mock.method(globalThis, "fetch", async () =>
    Response.json({ ...answer, sources: [{ ...memory, id: "" }] }),
  );
  await assert.rejects(search(), /source/i);
});
