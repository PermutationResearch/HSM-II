import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";

import { EXTERNAL_IMAGE_BLOCKED_MARKER } from "../app/components/console/untrusted-markdown-components.ts";
import { VISUAL_MARKDOWN_COMPONENTS } from "../app/components/console/visual/visual-markdown-components.tsx";
import { VisualLinkProvider } from "../app/components/console/visual/visual-link.tsx";

// Renders model text the way WorkspaceMarkdownBody, MarkdownWithSourceFootnotes,
// and AgentWorkspacePanel do: remark-gfm plus the shared component map.
function render(text) {
  return renderToStaticMarkup(
    React.createElement(ReactMarkdown, { remarkPlugins: [remarkGfm], components: VISUAL_MARKDOWN_COMPONENTS }, text),
  );
}

const fence = (language, body) => `Here it is:\n\n\`\`\`${language}\n${body}\n\`\`\`\n`;

test("a viz fence renders console components, not a code block", () => {
  const html = render(
    fence(
      "viz",
      JSON.stringify({
        title: "Week in review",
        blocks: [
          { type: "metrics", items: [{ label: "Tasks closed", value: 18, delta: 4, deltaLabel: "vs last week" }] },
          { type: "table", columns: ["Owner", "Open"], rows: [["maya", 3]] },
        ],
      }),
    ),
  );
  assert.match(html, /class="viz-root/, html);
  assert.match(html, /Week in review/);
  assert.match(html, /Tasks closed/);
  assert.match(html, /▲ \+4/, "delta direction is shown with a glyph, not color alone");
  assert.match(html, /<th scope="col"[^>]*>Owner<\/th>/);
  assert.doesNotMatch(html, /<pre/, "the JSON is not shown as source");
});

test("spec labels are text, never markup", () => {
  const html = render(
    fence("viz", JSON.stringify({ type: "table", columns: ["<img src=x onerror=alert(1)>"], rows: [] })),
  );
  assert.doesNotMatch(html, /<img src=x/, html);
  assert.match(html, /&lt;img src=x onerror=alert\(1\)&gt;/);
});

test("a chart block offers a table view of the same data", () => {
  const html = render(fence("viz", JSON.stringify({ type: "bar", title: "Spend", categories: ["a"], series: [{ name: "s", values: [1] }] })));
  assert.match(html, /<figcaption[^>]*>Spend<\/figcaption>/);
  assert.match(html, /aria-pressed="false"[^>]*>Table<\/button>/, html);
});

test("an invalid viz spec explains the problem instead of drawing", () => {
  const html = render(fence("viz", JSON.stringify({ type: "bar", categories: ["a", "b"], series: [{ name: "s", values: [1] }] })));
  assert.match(html, /the spec did not validate/);
  assert.match(html, /spec\.blocks\[0\]\.series\[0\]\.values: expected 2 values/);
});

test("a viz-html fence is drawn with scripts off until the operator allows them", () => {
  const html = render(fence("viz-html", "<script>parent.document.title='x'</script><h1>Mockup</h1>"));
  assert.doesNotMatch(html, /allow-scripts/, html);
  assert.match(html, /HTML · scripts off, no network access/);
  assert.match(html, />Run scripts once<\/button>/);
  assert.doesNotMatch(html, /<script>parent/, "the agent page is not inlined into the console");
  assert.doesNotMatch(html, /Mockup/, "the server render does not draw the page; the frame does, in the browser");
});

test("the scripts-off Settings link uses the host's link component", () => {
  const text = fence("viz-html", "<h1>Mockup</h1>");
  assert.match(render(text), /<a href="\/workspace\/settings"[^>]*>Settings<\/a>/, "without a host link it is a plain anchor");
  const HostLink = ({ href, children }) => React.createElement("a", { href, "data-host-link": "" }, children);
  const html = renderToStaticMarkup(
    React.createElement(
      VisualLinkProvider,
      { value: HostLink },
      React.createElement(ReactMarkdown, { remarkPlugins: [remarkGfm], components: VISUAL_MARKDOWN_COMPONENTS }, text),
    ),
  );
  assert.match(html, /<a href="\/workspace\/settings" data-host-link="">Settings<\/a>/, html);
});

test("ordinary fences and the untrusted-markdown policy are unchanged", () => {
  const html = render(`${fence("json", '{"a":1}')}\n![x](https://attacker.example/p.png)`);
  assert.match(html, /<pre><code class="language-json">/, html);
  assert.match(html, new RegExp(EXTERNAL_IMAGE_BLOCKED_MARKER));
  assert.doesNotMatch(html, /viz-root/);
});
