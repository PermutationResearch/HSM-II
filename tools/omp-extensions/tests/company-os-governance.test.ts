import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import companyOsGovernanceExtension from "../extensions/company-os-governance";

type Handler = (event: Record<string, unknown>) => Promise<Record<string, unknown> | undefined>;

const root = mkdtempSync(join(tmpdir(), "company-os-governance-extension-test."));
const hook = join(root, "guard.py");
const capture = join(root, "capture.jsonl");
const handlers = new Map<string, Handler>();

beforeAll(() => {
  writeFileSync(
    hook,
    [
      "#!/usr/bin/env python3",
      "import json, os, sys",
      "payload = json.load(sys.stdin)",
      "with open(os.environ['MOCK_GUARD_CAPTURE'], 'a', encoding='utf-8') as stream:",
      "    stream.write(json.dumps({'phase': sys.argv[1], 'payload': payload}) + '\\n')",
      "phase = sys.argv[1]",
      "if phase == 'pre' and os.environ.get('MOCK_GUARD_DECISION') == 'deny':",
      "    print(json.dumps({'allowed': False, 'reason': 'exact action denied'}))",
      "elif phase == 'pre':",
      "    print(json.dumps({'allowed': True}))",
      "else:",
      "    print(json.dumps({'settled': True}))",
      "",
    ].join("\n"),
    { mode: 0o700 },
  );
  chmodSync(hook, 0o700);
  process.env.HSM_COMPANY_OS_NATIVE_GUARD_HOOK = hook;
  process.env.HSM_COMPANY_OS_NATIVE_GUARD_PYTHON = "python3";
  process.env.MOCK_GUARD_CAPTURE = capture;
  writeFileSync(capture, "");
  companyOsGovernanceExtension({
    on(event: string, handler: Handler) {
      handlers.set(event, handler);
    },
  } as never);
});

afterAll(() => rmSync(root, { recursive: true, force: true }));

describe("Company OS OMP/Pi governance extension", () => {
  test("allows only an affirmative pre-execution authorization", async () => {
    delete process.env.MOCK_GUARD_DECISION;
    const result = await handlers.get("tool_call")!({
      type: "tool_call",
      toolCallId: "read-1",
      toolName: "read",
      input: { path: "README.md" },
    });
    expect(result).toBeUndefined();
  });

  test("blocks before execution when the authority denies", async () => {
    process.env.MOCK_GUARD_DECISION = "deny";
    const result = await handlers.get("tool_call")!({
      type: "tool_call",
      toolCallId: "read-2",
      toolName: "read",
      input: { path: "README.md" },
    });
    expect(result).toEqual({ block: true, reason: "exact action denied" });
  });

  test("requires an affirmative terminal settlement", async () => {
    delete process.env.MOCK_GUARD_DECISION;
    const result = await handlers.get("tool_result")!({
      type: "tool_result",
      toolCallId: "read-1",
      toolName: "read",
      input: { path: "README.md" },
      content: [{ type: "text", text: "contents" }],
      details: undefined,
      isError: false,
    });
    expect(result).toBeUndefined();
  });

  test("propagates and clears the one active bounded wrapper parent", async () => {
    delete process.env.MOCK_GUARD_DECISION;
    writeFileSync(capture, "");
    const outer = {
      type: "tool_call",
      toolCallId: "outer-dashboard",
      toolName: "eval",
      input: {
        language: "py",
        code: 'result = tool.mcp__company_os_dashboard({"company_id":"tenant"})\ndisplay(result)',
      },
    };
    await handlers.get("tool_call")!(outer);
    await handlers.get("tool_call")!({
      type: "tool_call",
      toolCallId: "inner-dashboard",
      toolName: "write",
      input: {
        path: "xd://mcp__company_os_dashboard",
        content: '{"company_id":"tenant"}',
      },
    });

    let captured = readFileSync(capture, "utf8")
      .trim()
      .split("\n")
      .map((line) => JSON.parse(line));
    expect(captured[1].payload.active_parent_tool_use_ids).toEqual(["outer-dashboard"]);

    await handlers.get("tool_result")!({
      type: "tool_result",
      toolCallId: "inner-dashboard",
      toolName: "write",
      input: {
        path: "xd://mcp__company_os_dashboard",
        content: '{"company_id":"tenant"}',
      },
      content: [{ type: "text", text: "result" }],
      details: undefined,
      isError: false,
    });
    await handlers.get("tool_result")!({
      ...outer,
      type: "tool_result",
      content: [{ type: "text", text: "result" }],
      details: undefined,
      isError: false,
    });
    await handlers.get("tool_call")!({
      type: "tool_call",
      toolCallId: "independent-dashboard",
      toolName: "write",
      input: {
        path: "xd://mcp__company_os_dashboard",
        content: '{"company_id":"tenant"}',
      },
    });

    captured = readFileSync(capture, "utf8")
      .trim()
      .split("\n")
      .map((line) => JSON.parse(line));
    expect(captured.at(-1).payload.active_parent_tool_use_ids).toEqual([]);
  });
});
