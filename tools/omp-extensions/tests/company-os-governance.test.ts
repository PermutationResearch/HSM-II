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
      "    print(json.dumps({'allowed': False, 'reason': 'exact action denied', 'denial_ref': {'schema': 'hsm.company_os.native_action_denial_ref.v1', 'decision': 'deny', 'company_id': 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', 'run_id': 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb', 'action_id': 'cccccccc-cccc-4ccc-8ccc-cccccccccccc', 'binding_digest': 'sha256:' + ('d' * 64), 'receipt_event_id': 'eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee'}}))",
      "elif os.environ.get('MOCK_GUARD_NESTED'):",
      "    outcome = os.environ['MOCK_GUARD_NESTED']",
      "    print(json.dumps({'allowed': True, 'settled': True, 'action_id': 'bound', 'authorization_receipt_id': 'authorization', 'receipt_event_id': 'receipt', 'nested_transport': True, 'server_transport': outcome == 'server', 'tool_name': 'company_os_health', 'outcome': 'error' if outcome == 'error' else 'success'}))",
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
    writeFileSync(capture, "");
    const result = await handlers.get("tool_call")!({
      type: "tool_call",
      toolCallId: "read-2",
      toolName: "read",
      input: { path: "README.md" },
    });
    expect(result?.block).toBe(true);
    expect(result?.reason).toStartWith("exact action denied\nCompany-OS-Denial-Ref: ");
    const encoded = String(result?.reason).split("Company-OS-Denial-Ref: ")[1];
    expect(JSON.parse(encoded)).toEqual({
      schema: "hsm.company_os.native_action_denial_ref.v1",
      decision: "deny",
      company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
      run_id: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
      action_id: "cccccccc-cccc-4ccc-8ccc-cccccccccccc",
      binding_digest: `sha256:${"d".repeat(64)}`,
      receipt_event_id: "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee",
    });
    const terminal = await handlers.get("tool_result")!({
      type: "tool_result",
      toolCallId: "read-2",
      toolName: "read",
      input: { path: "README.md" },
      content: [{ type: "text", text: String(result?.reason) }],
      details: undefined,
      isError: true,
    });
    expect(terminal).toBeUndefined();
    const captured = readFileSync(capture, "utf8")
      .trim()
      .split("\n")
      .map((line) => JSON.parse(line));
    expect(captured.map((entry) => entry.phase)).toEqual(["pre"]);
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

  test("gates pi-fff extension tools identically, with no name-based bypass", async () => {
    // pi-fff registers additive tools (find_files, fff_multi_grep) AND overrides
    // the built-in names grep/read. Admission fires on the tool name before any
    // implementation executes, so every one of these must pass the same gate.
    const fffCalls: Array<[string, Record<string, unknown>]> = [
      ["find_files", { query: "agent hooks admission" }],
      ["fff_multi_grep", { queries: ["insert_agent_hook_event"] }],
      ["grep", { pattern: "refusal_receipt_id", mode: "fuzzy" }],
    ];
    for (const [toolName, input] of fffCalls) {
      process.env.MOCK_GUARD_DECISION = "deny";
      writeFileSync(capture, "");
      const blocked = await handlers.get("tool_call")!({
        type: "tool_call",
        toolCallId: `fff-${toolName}-deny`,
        toolName,
        input,
      });
      expect(blocked?.block).toBe(true);
      expect(blocked?.reason).toStartWith("exact action denied\nCompany-OS-Denial-Ref: ");
      const terminal = await handlers.get("tool_result")!({
        type: "tool_result",
        toolCallId: `fff-${toolName}-deny`,
        toolName,
        input,
        content: [{ type: "text", text: String(blocked?.reason) }],
        details: undefined,
        isError: true,
      });
      expect(terminal).toBeUndefined();
      let captured = readFileSync(capture, "utf8")
        .trim()
        .split("\n")
        .map((line) => JSON.parse(line));
      expect(captured.map((entry) => entry.phase)).toEqual(["pre"]);
      expect(captured[0].payload.tool_name).toBe(toolName);
      expect(captured[0].payload.tool_input).toEqual(input);

      delete process.env.MOCK_GUARD_DECISION;
      writeFileSync(capture, "");
      const allowed = await handlers.get("tool_call")!({
        type: "tool_call",
        toolCallId: `fff-${toolName}-allow`,
        toolName,
        input,
      });
      expect(allowed).toBeUndefined();
      const settled = await handlers.get("tool_result")!({
        type: "tool_result",
        toolCallId: `fff-${toolName}-allow`,
        toolName,
        input,
        content: [{ type: "text", text: "results" }],
        details: undefined,
        isError: false,
      });
      expect(settled).toBeUndefined();
      captured = readFileSync(capture, "utf8")
        .trim()
        .split("\n")
        .map((line) => JSON.parse(line));
      expect(captured.map((entry) => entry.phase)).toEqual(["pre", "post"]);
    }
  });

  const health = "result = await company_os.health({})\nprint(result)";
  test("refuses a completed wrapper without a transport receipt", async () => {
    const event = {
      toolCallId: "missing-transport",
      toolName: "eval",
      input: { language: "py", code: health },
    };
    expect(await handlers.get("tool_call")!(event)).toBeUndefined();
    const reply = await handlers.get("tool_result")!({ ...event, content: [], isError: false });
    expect(reply?.isError).toBe(true);
  });

  for (const outcome of ["error", "success", "server"]) {
    test("the nested " + outcome + " produces one canonical TUI tool event", async () => {
      const env = {
        HSM_COMPANY_OS_TUI_EVIDENCE: "1",
        HSM_COMPANY_ID: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        HSM_COMPANY_OS_RUN_ID: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
        HSM_COMPANY_OS_RUN_GRANT: "fixture",
        HSM_COMPANY_OS_RUN_GRANT_SIGNATURE: "fixture",
        HSM_COMPANY_OS_RUN_GRANT_FILE: "",
        MOCK_GUARD_NESTED: outcome,
      };
      const saved = Object.keys(env).map((key) => [key, process.env[key]] as const);
      const originalFetch = globalThis.fetch;
      const receipts: Record<string, unknown>[] = [];
      try {
        Object.assign(process.env, env);
        globalThis.fetch = (async (_url, init) => {
          receipts.push(JSON.parse(String(init?.body)));
          return Response.json({ receipt_event_id: "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee" });
        }) as typeof fetch;
        const outer = {
          toolCallId: "eval-" + outcome,
          toolName: "eval",
          input: { language: "py", code: health },
        };
        const inner = {
          toolCallId: "write-" + outcome,
          toolName: "write",
          input: { path: "xd://mcp__company_os_health", content: "{}" },
        };
        expect(await handlers.get("tool_call")!(outer)).toBeUndefined();
        if (outcome !== "server") {
          expect(await handlers.get("tool_call")!(inner)).toBeUndefined();
          await handlers.get("tool_result")!({
            ...inner,
            content: [],
            isError: outcome === "error",
          });
        }
        const reply = await handlers.get("tool_result")!({ ...outer, content: [], isError: false });
        expect(reply?.isError ?? false).toBe(outcome === "error");
        expect(receipts).toHaveLength(1);
        expect(receipts[0]).toMatchObject({
          name: "company_os_health",
          phase: outcome === "error" ? "failed" : "completed",
          authorization_receipt_id: "authorization",
          settlement_receipt_id: "receipt",
        });
      } finally {
        globalThis.fetch = originalFetch;
        for (const [key, value] of saved) {
          if (value === undefined) delete process.env[key];
          else process.env[key] = value;
        }
      }
    });
  }

  for (const [name, code, expected, extra] of [
    ["awaited company health call", health, ["outer-health"]],
    [
      "awaited session tool",
      "result = await tool.mcp__company_os_health({})\nprint(result)",
      ["outer-health"],
    ],
    [
      "dynamic session arguments",
      "result = await tool.mcp__company_os_health(dict())\nprint(result)",
      [],
    ],
    ["additional cell", health, [], { cells: [{ language: "py", code: "print('other')" }] }],
    ["missing await", "result = company_os.health({})\nprint(result)", []],
    ["foreign namespace", "result = await other.health({})\nprint(result)", []],
    ["dynamic arguments", "result = await company_os.health(dict())\nprint(result)", []],
    ["unrelated output", "result = await company_os.health({})\nprint(other)", []],
    [
      "additional statement",
      "result = await company_os.health({})\nprint(result)\nprint('extra')",
      [],
    ],
    ["private attribute", "result = await company_os.__dir__({})\nprint(result)", []],
  ] as const) {
    test("OMP parent propagation for " + name, async () => {
      delete process.env.MOCK_GUARD_DECISION;
      writeFileSync(capture, "");
      const outer = {
        type: "tool_call",
        toolCallId: "outer-health",
        toolName: "eval",
        input: { language: "py", code, ...extra },
      };
      const inner = {
        type: "tool_call",
        toolCallId: "inner-health",
        toolName: "mcp__company_os_health",
        input: {},
      };
      await handlers.get("tool_call")!(outer);
      await handlers.get("tool_call")!(inner);
      const nested = JSON.parse(readFileSync(capture, "utf8").trim().split("\n")[1]);
      for (const event of [inner, outer]) {
        await handlers.get("tool_result")!({
          ...event,
          type: "tool_result",
          content: [],
          isError: false,
        });
      }
      expect(nested.payload.active_parent_tool_use_ids).toEqual(expected);
    });
  }

  test("tracks only the exact generated guarded Company OS wrapper", async () => {
    delete process.env.MOCK_GUARD_DECISION;
    writeFileSync(capture, "");
    const guarded = {
      type: "tool_call",
      toolCallId: "outer-health-guarded",
      toolName: "eval",
      input: {
        language: "py",
        code: [
          "try:",
          "    res = tool.mcp__company_os_health()",
          "    display(res)",
          "except Exception as e:",
          '    print("mcp__company_os_health unavailable:", type(e).__name__, str(e)[:300])',
        ].join("\n"),
      },
    };
    await handlers.get("tool_call")!(guarded);
    await handlers.get("tool_call")!({
      type: "tool_call",
      toolCallId: "inner-health-guarded",
      toolName: "write",
      input: { path: "xd://mcp__company_os_health", content: "{}" },
    });

    const captured = readFileSync(capture, "utf8")
      .trim()
      .split("\n")
      .map((line) => JSON.parse(line));
    expect(captured[1].payload.active_parent_tool_use_ids).toEqual(["outer-health-guarded"]);

    await handlers.get("tool_result")!({
      ...guarded,
      type: "tool_result",
      content: [{ type: "text", text: "result" }],
      details: undefined,
      isError: false,
    });
    for (const [index, code] of [
      guarded.input.code.replace("    display(res)", "    print('extra')\n    display(res)"),
      guarded.input.code.replace("health()", "health(dict())"),
      guarded.input.code.replace("display(res)", "display(other)"),
      guarded.input.code.replace(
        'print("mcp__company_os_health unavailable:", type(e).__name__, str(e)[:300])',
        'print("changed", type(e).__name__, str(e)[:300])',
      ),
    ].entries()) {
      const malformedId = `outer-health-malformed-${index}`;
      await handlers.get("tool_call")!({
        ...guarded,
        toolCallId: malformedId,
        input: { language: "py", code },
      });
      await handlers.get("tool_call")!({
        type: "tool_call",
        toolCallId: `inner-health-malformed-${index}`,
        toolName: "write",
        input: { path: "xd://mcp__company_os_health", content: "{}" },
      });
      const latest = readFileSync(capture, "utf8")
        .trim()
        .split("\n")
        .map((line) => JSON.parse(line));
      expect(latest.at(-1).payload.active_parent_tool_use_ids).toEqual([]);
      await handlers.get("tool_result")!({
        ...guarded,
        toolCallId: malformedId,
        type: "tool_result",
        content: [{ type: "text", text: "result" }],
        details: undefined,
        isError: false,
      });
    }
  });
});
