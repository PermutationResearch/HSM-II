import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { OutsideAgentGrantCard } from "../app/outside-agents/OutsideAgents.tsx";

const grant = { id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", client_name: "Example agent", mode: "read_only", project_ids: null, revoked_at: null };
const render = (fields) => renderToStaticMarkup(React.createElement(OutsideAgentGrantCard, { grant: { ...grant, ...fields }, busy: false, onRevoke() { assert.fail("render must not mutate"); } }));

test("lapsed authority displays inactive without claiming explicit revocation or offering revoke", () => {
  const html = render({ active: false });
  assert.match(html, /Inactive/);
  assert.doesNotMatch(html, /Revoked|Revoke access/);
  assert.match(html, /Read only/);
});

test("an explicit revocation retains its distinct label", () => {
  const html = render({ active: false, revoked_at: "2026-10-13T00:00:00Z" });
  assert.match(html, /Revoked/);
  assert.doesNotMatch(html, /Inactive|Revoke access/);
});

test("active and legacy grant projections retain the revoke control", () => {
  for (const fields of [{ active: true }, {}]) assert.match(render(fields), /Revoke access/);
});
