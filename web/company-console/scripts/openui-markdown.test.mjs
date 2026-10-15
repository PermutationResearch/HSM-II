import test from "node:test";
import assert from "node:assert/strict";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { WorkspaceMarkdownBody } from "../app/components/console/WorkspaceMarkdownBody.tsx";
import { MarkdownWithSourceFootnotes } from "../app/components/console/MarkdownWithSourceFootnotes.tsx";
import { openuiFrameDocument } from "../app/lib/openui-document.ts";

const reply = 'Revenue comparison.\n\n```openui\nroot = Stack([Text("Measured revenue")])\n```\n\nEvidence follows.';
test("assistant visual fences coexist with prose and ordinary source fences", () => {
  const html = renderToStaticMarkup(React.createElement(WorkspaceMarkdownBody, { text: reply + '\n\n```js\nconst x = 1;\n```' }));
  assert.match(html, /data-testid="openui-visual"/);
  assert.match(html, /Revenue comparison/);
  assert.match(html, /Evidence follows/);
  assert.match(html, /language-js/);
  assert.doesNotMatch(html, /<pre[^>]*><figure/);
});
test("user messages do not activate the visual renderer", () => {
  const html = renderToStaticMarkup(React.createElement(WorkspaceMarkdownBody, { text: reply, allowVisuals: false }));
  assert.doesNotMatch(html, /data-testid="openui-visual"/);
  assert.match(html, /language-openui/);
});
test("the Console capability can be disabled while keeping visual source readable", () => {
  const previous = process.env.NEXT_PUBLIC_COMPANY_OPENUI;
  try {
    process.env.NEXT_PUBLIC_COMPANY_OPENUI = "0";
    const html = renderToStaticMarkup(React.createElement(WorkspaceMarkdownBody, { text: reply }));
    assert.doesNotMatch(html, /data-testid="openui-visual"/);
    assert.match(html, /language-openui/);
  } finally {
    if (previous === undefined) delete process.env.NEXT_PUBLIC_COMPANY_OPENUI;
    else process.env.NEXT_PUBLIC_COMPANY_OPENUI = previous;
  }
});
test("notebook citation rendering retains visual support", () => {
  const html = renderToStaticMarkup(React.createElement(MarkdownWithSourceFootnotes, { text: reply, isStreaming: true }));
  assert.match(html, /data-testid="openui-visual"/);
  assert.match(html, /Agent visual · generating/);
});
test("renderer document has no network or host authority and escapes script terminators", () => {
  const doc = openuiFrameDocument('window.marker="</ScRiPt><img src=https://attacker.invalid>";');
  assert.match(doc, /connect-src 'none'/);
  assert.match(doc, /frame-src 'none'/);
  assert.match(doc, /event.source !== parent/);
  assert.equal((doc.match(/<\/script>/gi) ?? []).length, 2);
  assert.doesNotMatch(doc, /allow-same-origin|eval\(/);
});

test("OpenUI preserves existing visualization fences in the same assistant reply", () => {
  const mixed = reply + '\n\n```viz-html\n<h1>Existing visual</h1>\n```';
  const html = renderToStaticMarkup(React.createElement(WorkspaceMarkdownBody, { text: mixed }));
  assert.match(html, /data-testid="openui-visual"/);
  assert.match(html, /viz-root/);
  assert.doesNotMatch(html, /language-viz-html/);
});
