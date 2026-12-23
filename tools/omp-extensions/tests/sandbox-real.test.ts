// Runs the extension's bash tool against the real sandbox-runtime.
import { afterAll, beforeAll, expect, mock, test } from "bun:test";
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

const packageDir = join(import.meta.dir, "..");
const workspace = realpathSync(mkdtempSync(join(packageDir, "sandbox-real-")));
const outside = join(homedir(), `hsm-sandbox-real-${process.pid}`);
const originalCwd = process.cwd();

mock.module("@earendil-works/pi-coding-agent", () => ({
  CONFIG_DIR_NAME: ".pi",
  getAgentDir: () => join(workspace, "no-global-config"),
  createBashTool: (cwd: string, options?: any) => ({
    name: "bash",
    execute: async (_id: string, params: { command: string }, signal?: AbortSignal) => {
      let output = "";
      const { exitCode } = await options.operations.exec(params.command, cwd, {
        onData: (chunk: Buffer) => (output += chunk),
        signal,
      });
      return { exitCode, output };
    },
  }),
}));

const handlers = new Map<string, Function>();
const notices: string[] = [];
let tool: any;
const bash = (command: string) => tool.execute("real", { command });

beforeAll(async () => {
  mkdirSync(join(workspace, ".pi"));
  writeFileSync(join(workspace, "secret.txt"), "dummy-secret");
  writeFileSync(
    join(workspace, ".pi", "sandbox.json"),
    JSON.stringify({ filesystem: { denyRead: [join(workspace, "secret.txt")] } }),
  );
  process.chdir(workspace);
  const { default: register } = await import("../extensions/sandbox/index");
  register({
    registerFlag() {},
    getFlag: () => false,
    registerTool: (value: unknown) => (tool = value),
    on: (name: string, value: Function) => handlers.set(name, value),
    registerCommand() {},
  } as never);
  await handlers.get("session_start")!(
    {},
    {
      cwd: workspace,
      ui: {
        notify: (text: string) => notices.push(text),
        setStatus() {},
        theme: { fg: (_: string, text: string) => text },
      },
    },
  );
}, 30_000);

afterAll(async () => {
  await handlers.get("session_shutdown")?.();
  process.chdir(originalCwd);
  rmSync(workspace, { recursive: true, force: true });
  rmSync(outside, { force: true });
});

test("the real sandbox initializes", () => {
  expect(notices).toEqual(["Sandbox initialized"]);
});

test("output, quoting and exit code reach the caller", async () => {
  expect(await bash(`printf '[%s]' "a  b" '$HOME'; exit 7`)).toEqual({
    exitCode: 7,
    output: "[a  b][$HOME]",
  });
});

test("the workspace is writable and the home folder is not", async () => {
  expect((await bash("echo ok > made && cat made")).output).toBe("ok\n");
  expect((await bash(`touch '${outside}'`)).exitCode).not.toBe(0);
  expect(existsSync(outside)).toBe(false);
});

test("denied reads and protected writes are refused", async () => {
  const read = await bash("cat secret.txt");
  expect(read.exitCode).not.toBe(0);
  expect(read.output).not.toContain("dummy-secret");
  for (const name of [".env", ".env.local", "server.pem", "server.key"]) {
    await bash(`echo x > ${name}`);
    expect(existsSync(join(workspace, name)), name).toBe(false);
  }
});

test("a host outside the allowed list is refused by the proxy", async () => {
  const { output } = await bash(
    "curl -s -m 10 -o /dev/null -w '%{http_connect}' https://example.com",
  );
  expect(output).toBe("403");
});
