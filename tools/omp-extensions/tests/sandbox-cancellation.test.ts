import { expect, mock, test } from "bun:test";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

let wrap: (command: string) => Promise<string> = async command => command;
mock.module("@anthropic-ai/sandbox-runtime", () => ({ SandboxManager: {
 initialize: async () => {}, reset: async () => {}, wrapWithSandbox: (command: string) => wrap(command),
} }));
mock.module("@earendil-works/pi-coding-agent", () => ({
 CONFIG_DIR_NAME: ".pi", getAgentDir: () => "/tmp/hsm-no-sandbox-config",
 createBashTool: (cwd: string, options?: {operations: {exec: Function}}) => ({name: "bash", execute: async (_id: string, params: {command: string}, signal?: AbortSignal) => {
   if (!options) throw new Error("unexpected local fallback");
   return options.operations.exec(params.command, cwd, {signal, onData() {}});
 }}),
}));
const { default: register } = await import("../extensions/sandbox/index");
async function fixture(directory: string) {
 const handlers = new Map<string, Function>();
 let tool: {execute: (id: string, params: {command: string}, signal: AbortSignal) => Promise<unknown>};
 register({registerFlag() {}, getFlag: () => false, registerCommand() {},
 registerTool: (value: typeof tool) => {tool = value;}, on: (name: string, value: Function) => handlers.set(name, value)} as never);
 await handlers.get("session_start")!({}, {cwd: directory, ui: {notify() {}, setStatus() {}, theme: {fg: (_: string, s: string) => s}}});
 return {execute: (signal: AbortSignal) => tool.execute("fixture", {command: `printf executed > '${join(directory, "effect")}'`}, signal), shutdown: () => handlers.get("session_shutdown")!()};
}
test("an already cancelled shell request cannot execute an effect", async () => {
 const directory = mkdtempSync(join(tmpdir(), "hsm-sandbox-cancel-"));
 const f = await fixture(directory); const controller = new AbortController(); controller.abort();
 try {
   await expect(f.execute(controller.signal)).rejects.toThrow("aborted");
   expect(existsSync(join(directory, "effect"))).toBe(false);
 } finally { await f.shutdown(); rmSync(directory, {recursive:true, force:true}); }
});
test("cancellation while sandbox wrapping is pending prevents execution", async () => {
 const directory = mkdtempSync(join(tmpdir(), "hsm-sandbox-wrap-"));
 const f = await fixture(directory); const controller = new AbortController();
 let release: (command: string) => void; let entered: () => void;
 const wrapping = new Promise<void>(resolve => {entered = resolve;});
 wrap = () => new Promise<string>(resolve => {release = resolve; entered();});
 const operation = f.execute(controller.signal);
 try {
   await wrapping; controller.abort(); release!( `printf executed > '${join(directory, "effect")}'` );
   await expect(operation).rejects.toThrow("aborted");
   expect(existsSync(join(directory, "effect"))).toBe(false);
 } finally { await operation.catch(() => {}); wrap = async command => command; await f.shutdown(); rmSync(directory, {recursive:true, force:true}); }
});
