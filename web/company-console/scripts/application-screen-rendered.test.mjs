import test from "node:test";
import assert from "node:assert/strict";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { InstalledApplicationScreen } from "../app/components/console/InstalledApplicationScreen.tsx";

test("installed customer and reminder forms render real field and relationship choices", () => {
  const view = { version: 2, revision: 2, models: {
    reminders: { fields: { customer: { kind: "reference", required: true, references: "customers" }, due_at: { kind: "string", required: true } } },
  }, screens: [], records: { customers: [{ id: "c1", name: "Ada <script>" }], reminders: [{ id: "r1", customer: "c1", due_at: "2026-10-09" }] } };
  const screen = { id: "follow-up", title: "Follow-up reminders", kind: "form", model: "reminders", fields: ["customer", "due_at"], submit_function: "save_reminder" };
  const html = renderToStaticMarkup(React.createElement(InstalledApplicationScreen, { view, screen, busy: false, onSubmit() {} }));
  assert.match(html, /name="customer" required=""/);
  assert.match(html, /value="c1">Ada &lt;script&gt;/);
  assert.match(html, /name="due_at"/);
  assert.match(html, /2026-10-09/);
  assert.doesNotMatch(html, /<script>/);
});
