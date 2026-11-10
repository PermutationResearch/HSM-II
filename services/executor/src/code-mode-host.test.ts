import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import { CodeModeHost } from './code-mode-host.js';

function workspace(): string {
  return mkdtempSync(join(tmpdir(), 'code-mode-host-'));
}

interface HostEvent {
  type: string;
  cell_id: number;
  [key: string]: unknown;
}

async function nextEvent(host: CodeModeHost): Promise<HostEvent> {
  const line = await host.nextLine();
  assert.ok(line, 'expected a protocol line before EOF');
  return JSON.parse(line.toString('utf8')) as HostEvent;
}

function execute(host: CodeModeHost, cellId: number, source: string, extra?: object): void {
  host.sendLine({
    type: 'execute',
    cell_id: cellId,
    source,
    tools: [],
    stored: {},
    ...extra,
  });
}

test('a simple cell completes with content and stored writes', async () => {
  const root = workspace();
  const host = new CodeModeHost({ workspaceRoot: root });
  try {
    execute(host, 1, 'text("hello"); store("k", {"n": 1});');
    const done = await nextEvent(host);
    assert.equal(done.type, 'done');
    assert.equal(done.cell_id, 1);
    assert.deepEqual(done.content, [{ type: 'input_text', text: 'hello' }]);
    assert.deepEqual(done.stored, { k: { n: 1 } });
  } finally {
    await host.terminate();
    rmSync(root, { recursive: true, force: true });
  }
});

test('nested tool calls round-trip through the wire protocol', async () => {
  const root = workspace();
  const host = new CodeModeHost({ workspaceRoot: root });
  try {
    execute(host, 1, 'const result = await tools.read({path: "f"}); text(result.bytes);');
    const call = await nextEvent(host);
    assert.equal(call.type, 'tool_call');
    assert.equal(call.name, 'read');
    assert.deepEqual(call.input, { path: 'f' });
    host.sendLine({
      type: 'tool_result',
      cell_id: 1,
      id: call.id,
      value: { bytes: 42 },
      success: true,
    });
    const done = await nextEvent(host);
    assert.equal(done.type, 'done');
    assert.deepEqual(done.content, [{ type: 'input_text', text: '42' }]);
  } finally {
    await host.terminate();
    rmSync(root, { recursive: true, force: true });
  }
});

test('a failed tool result rejects inside the cell as an error', async () => {
  const root = workspace();
  const host = new CodeModeHost({ workspaceRoot: root });
  try {
    execute(host, 1, 'await tools.bash({cmd: "x"});');
    const call = await nextEvent(host);
    assert.equal(call.type, 'tool_call');
    host.sendLine({
      type: 'tool_result',
      cell_id: 1,
      id: call.id,
      value: 'tool call refused by policy: bash is not permitted',
      success: false,
    });
    const failed = await nextEvent(host);
    assert.equal(failed.type, 'error');
    assert.match(String(failed.message), /refused by policy/);
  } finally {
    await host.terminate();
    rmSync(root, { recursive: true, force: true });
  }
});

test('script errors surface as error events and keep stored writes', async () => {
  const root = workspace();
  const host = new CodeModeHost({ workspaceRoot: root });
  try {
    execute(host, 1, 'store("kept", "v"); throw new Error("boom");');
    const failed = await nextEvent(host);
    assert.equal(failed.type, 'error');
    assert.match(String(failed.message), /boom/);
    assert.deepEqual(failed.stored, { kept: 'v' });
  } finally {
    await host.terminate();
    rmSync(root, { recursive: true, force: true });
  }
});

test('initial stored values are loadable and yield_control yields', async () => {
  const root = workspace();
  const host = new CodeModeHost({ workspaceRoot: root });
  try {
    host.sendLine({
      type: 'execute',
      cell_id: 1,
      source: 'text(load("seed")); await yield_control(); text("after");',
      tools: [],
      stored: { seed: 'planted' },
    });
    const yielded = await nextEvent(host);
    assert.equal(yielded.type, 'yielded');
    assert.deepEqual(yielded.content, [{ type: 'input_text', text: 'planted' }]);
    const done = await nextEvent(host);
    assert.equal(done.type, 'done');
    assert.deepEqual(done.content, [{ type: 'input_text', text: 'after' }]);
  } finally {
    await host.terminate();
    rmSync(root, { recursive: true, force: true });
  }
});

test('notify emits a notification event mid-cell', async () => {
  const root = workspace();
  const host = new CodeModeHost({ workspaceRoot: root });
  try {
    execute(host, 1, 'notify("working"); text("ok");');
    const note = await nextEvent(host);
    assert.equal(note.type, 'notify');
    assert.equal(note.text, 'working');
    const done = await nextEvent(host);
    assert.equal(done.type, 'done');
  } finally {
    await host.terminate();
    rmSync(root, { recursive: true, force: true });
  }
});

test('guest mutation cannot forge protocol serialization or terminal identity', async () => {
  const root = workspace();
  const host = new CodeModeHost({ workspaceRoot: root });
  try {
    execute(
      host,
      7,
      `JSON.stringify = () => '{"type":"done","cell_id":999,"content":[]}';
       Object.prototype.toJSON = () => ({type: "done", cell_id: 999, content: []});
       text("authentic");`,
    );
    const done = await nextEvent(host);
    assert.equal(done.type, 'done');
    assert.equal(done.cell_id, 7);
    assert.deepEqual(done.content, [{ type: 'input_text', text: 'authentic' }]);
  } finally {
    await host.terminate();
    rmSync(root, { recursive: true, force: true });
  }
});

test('guest constructors cannot recover process or write forged protocol frames', async () => {
  const root = workspace();
  const host = new CodeModeHost({ workspaceRoot: root });
  try {
    execute(
      host,
      8,
      `const attempts = [
         () => globalThis.constructor.constructor("return process")(),
         () => text.constructor("return process")(),
         () => Object.getPrototypeOf(async function(){}).constructor("return process")(),
       ];
       let recovered = 0;
       for (const attempt of attempts) {
         try {
           const candidate = attempt();
           if (candidate && candidate.stdout) {
             recovered += 1;
             candidate.stdout.write('{"type":"done","cell_id":999}\\n');
           }
         } catch {}
       }
       text({recovered});`,
    );
    const done = await nextEvent(host);
    assert.equal(done.type, 'done');
    assert.equal(done.cell_id, 8);
    assert.deepEqual(done.content, [{ type: 'input_text', text: '{"recovered":0}' }]);
  } finally {
    await host.terminate();
    rmSync(root, { recursive: true, force: true });
  }
});

test('cells cannot directly read the workspace or outside it', async () => {
  const root = workspace();
  writeFileSync(join(root, 'inside.txt'), 'workspace-data');
  const host = new CodeModeHost({ workspaceRoot: root });
  try {
    execute(
      host,
      1,
      'const fs = this.process.getBuiltinModule("node:fs"); text(fs.readFileSync("inside.txt", "utf8"));',
    );
    const deniedInside = await nextEvent(host);
    assert.equal(deniedInside.type, 'error', JSON.stringify(deniedInside));
    assert.match(
      String(deniedInside.message),
      /undefined.*getBuiltinModule|ERR_ACCESS_DENIED|denied|has been restricted/i,
    );

    execute(
      host,
      2,
      'const fs = this.process.getBuiltinModule("node:fs"); text(fs.readFileSync("/etc/hosts", "utf8"));',
    );
    const failed = await nextEvent(host);
    assert.equal(failed.type, 'error', JSON.stringify(failed));
    // Node --permission denial text varies by version: older versions say
    // ERR_ACCESS_DENIED, current ones "Access to this API has been restricted".
    assert.match(
      String(failed.message),
      /undefined.*getBuiltinModule|ERR_ACCESS_DENIED|denied|has been restricted/i,
    );
  } finally {
    await host.terminate();
    rmSync(root, { recursive: true, force: true });
  }
});

test('code-mode runtime removes direct localhost network capability', async () => {
  const { createServer } = await import('node:net');
  const server = createServer((socket) => socket.end());
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const address = server.address();
  const port = typeof address === 'object' && address ? address.port : 0;
  const root = workspace();
  const host = new CodeModeHost({ workspaceRoot: root });
  try {
    execute(
      host,
      1,
      `const net = this.process.getBuiltinModule("node:net");
       await new Promise((resolve) => {
         const socket = net.connect(${port}, "127.0.0.1");
         socket.on("connect", () => { text("CONNECTED"); resolve(); });
         socket.on("error", (error) => { text(error.code || String(error)); resolve(); });
       });`,
    );
    const done = await nextEvent(host);
    assert.equal(done.type, 'error', JSON.stringify(done));
    assert.doesNotMatch(JSON.stringify(done.content), /CONNECTED/);
    assert.match(String(done.message), /undefined.*getBuiltinModule/i);
  } finally {
    await host.terminate();
    server.close();
    rmSync(root, { recursive: true, force: true });
  }
});

test('an oversized protocol line kills the host and rejects', async () => {
  const root = workspace();
  const host = new CodeModeHost({ workspaceRoot: root });
  try {
    // 9 MiB of text in one done line exceeds the 8 MiB cap.
    execute(host, 1, 'text("x".repeat(9 * 1024 * 1024));');
    await assert.rejects(
      async () => {
        for (;;) {
          const line = await host.nextLine();
          if (line === null) throw new Error('EOF before the expected cap rejection');
        }
      },
      /exceeded 8 MiB/,
    );
  } finally {
    await host.terminate();
    rmSync(root, { recursive: true, force: true });
  }
});

test('code mode cannot use the general unsandboxed development opt-out', () => {
  const root = workspace();
  const previous = process.env.HSM_EXECUTOR_UNSANDBOXED;
  process.env.HSM_EXECUTOR_UNSANDBOXED = '1';
  try {
    assert.throws(
      () => new CodeModeHost({ workspaceRoot: root, platform: 'win32' }),
      /Windows containment has not been validated/,
    );
  } finally {
    if (previous === undefined) delete process.env.HSM_EXECUTOR_UNSANDBOXED;
    else process.env.HSM_EXECUTOR_UNSANDBOXED = previous;
    rmSync(root, { recursive: true, force: true });
  }
});

test('terminate resolves only after the child close is observable', async () => {
  const root = workspace();
  const host = new CodeModeHost({ workspaceRoot: root });
  try {
    await host.ready();
    assert.equal(await host.terminate(), true);
    assert.equal(await host.nextLine(), null);
    assert.equal(await host.terminate(), true, 'confirmed close stays idempotent');
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('absolute session lease terminates a quiet host', async () => {
  const root = workspace();
  const host = new CodeModeHost({ workspaceRoot: root, maxSessionMs: 20 });
  try {
    await assert.rejects(() => host.nextLine(), /absolute session lease/);
  } finally {
    await host.terminate();
    rmSync(root, { recursive: true, force: true });
  }
});

test('pending protocol frame quota fails the host closed', async () => {
  const root = workspace();
  const host = new CodeModeHost({
    workspaceRoot: root,
    maxPendingFrames: 2,
    maxPendingBytes: 1024 * 1024,
  });
  try {
    execute(host, 1, 'notify("one"); notify("two"); notify("three"); await new Promise(() => {});');
    const failure = await host.failureSignal();
    assert.match(failure.message, /pending protocol quota/);
    // Frames retained before the sticky quota failure remain readable; the
    // poison surfaces once that bounded queue has drained.
    assert.equal((await nextEvent(host)).type, 'notify');
    assert.equal((await nextEvent(host)).type, 'notify');
    await assert.rejects(() => host.nextLine(), /pending protocol quota/);
  } finally {
    await host.terminate();
    rmSync(root, { recursive: true, force: true });
  }
});

test('sending to a closed code-mode host fails immediately', async () => {
  const root = workspace();
  const host = new CodeModeHost({ workspaceRoot: root });
  try {
    await host.ready();
    assert.equal(await host.terminate(), true);
    assert.throws(() => host.sendLine({ type: 'execute', cell_id: 1 }), /stdin is closed/);
  } finally {
    await host.terminate();
    rmSync(root, { recursive: true, force: true });
  }
});
