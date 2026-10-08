import { expect, mock, test } from "bun:test";
let localExecutions = 0;
mock.module("@anthropic-ai/sandbox-runtime", () => ({ SandboxManager: {
 initialize: async () => { throw new Error("fixture unavailable"); }, reset: async () => {},
} }));
mock.module("@earendil-works/pi-coding-agent", () => ({
 CONFIG_DIR_NAME: ".pi", getAgentDir: () => "/tmp/hsm-no-sandbox-config",
 createBashTool: () => ({name: "bash", execute: async () => { localExecutions++; return "local"; }}),
}));
const { default: register } = await import("../extensions/sandbox/index");
function fixture(bypass = false) {
 const handlers = new Map<string, Function>(); let tool: any;
 register({ registerFlag() {}, getFlag: () => bypass, registerTool: (value: any) => { tool = value; },
 on: (name: string, value: Function) => handlers.set(name, value), registerCommand() {} } as never);
 const context = { cwd: "/tmp/hsm-no-sandbox-config", ui: {notify() {}, setStatus() {}, theme: {fg: (_: string, s: string) => s}} };
 return {handlers, context, execute: () => tool.execute("fixture", {command: "true"})};
}
test("initialization failure blocks tool and user bash without local execution", async () => {
 const f = fixture(); const before = localExecutions;
 await f.handlers.get("session_start")!({}, f.context);
 await expect(f.execute()).rejects.toThrow("Sandbox");
 const user = f.handlers.get("user_bash")!({});
 expect(user?.operations).toBeDefined();
 await expect(user.operations.exec("true", "/tmp", {})).rejects.toThrow("Sandbox");
 expect(localExecutions).toBe(before);
});
test("bash blocks before initialization", async () => { await expect(fixture().execute()).rejects.toThrow("Sandbox"); });
test("explicit operator bypass allows local execution", async () => {
 const f = fixture(true); await f.handlers.get("session_start")!({}, f.context);
 expect(await f.execute()).toBe("local");
});
