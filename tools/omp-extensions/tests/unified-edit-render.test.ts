import { expect, mock, test } from "bun:test";

// Stand-in for the host's diff painter: prefix each row so the test can see it was used.
mock.module("@oh-my-pi/pi-tui/text/diff", () => ({
  renderDiff: (text: string) => text.split("\n").map((line) => `R:${line}`),
}));

type Rows = { render(width: number): readonly string[] };
type Theme = { fg(token: string, text: string): string; bold(text: string): string };
type ToolDef = {
  renderCall(args: unknown, options: unknown, theme: Theme): Rows | undefined;
  renderResult(result: unknown, options: unknown, theme: Theme, args?: unknown): Rows | undefined;
};

const theme: Theme = { fg: (_token, text) => text, bold: (text) => text };
const options = { expanded: false, isPartial: false };

// Dynamic on purpose: the host-module mock must be registered before the extension loads.
const mod = await import("../extensions/unified-edit.ts");
let tool: ToolDef | undefined;
(mod.default as (pi: { registerTool(definition: ToolDef): void }) => void)({
  registerTool(definition) {
    tool = definition;
  },
});

test("registers the edit tool", () => {
  expect(tool).toBeDefined();
});

test("renderCall draws the header and the edited path", () => {
  const rendered = tool!.renderCall({ text: "[src/a.ts]\n@replace\n-old\n+new" }, options, theme);
  const rows = rendered!.render(40).join("\n");
  expect(rows).toContain("edit");
  expect(rows).toContain("src/a.ts");
});

test("renderResult paints the details diff through the host renderer", () => {
  const rendered = tool!.renderResult(
    {
      content: [{ type: "text", text: "edited 1 file" }],
      details: {
        diff: "@@ -1 +1 @@\n-old\n+new",
        files: [{ path: "src/a.ts" }],
        firstChangedLine: 1,
      },
    },
    options,
    theme,
  );
  const rows = rendered!.render(40);
  expect(rows[0]).toBe("R:@@ -1 +1 @@");
  expect(rows.length).toBe(3);
});

test("renderResult shows an error as the host error colour", () => {
  const rendered = tool!.renderResult(
    { content: [{ type: "text", text: "boom" }] },
    options,
    theme,
  );
  expect(rendered!.render(40)).toEqual(["boom"]);
});

test("renderResult stays silent when a successful edit carries no diff", () => {
  const rendered = tool!.renderResult(
    { content: [{ type: "text", text: "no changes" }], details: { diff: "", files: [] } },
    options,
    theme,
  );
  expect(rendered).toBeUndefined();
});
