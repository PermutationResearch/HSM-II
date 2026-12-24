import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  closeSync,
  existsSync,
  mkdtempSync,
  openSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./agent-stack.sh", import.meta.url));
const index = process.env.CODE_INDEX_BIN ?? "code-index";
const missing = ["ovnfs", "sandbox-exec", index].filter(
  (tool) => spawnSync("sh", ["-c", 'command -v "$1"', "sh", tool]).status !== 0,
);
const skip = missing.length > 0 && `not installed: ${missing.join(", ")}`;

/** Runs the script on a small repository with a scripted agent. */
function run(t, loop, check) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "agent-stack-")));
  const source = join(home, "source");
  execFileSync("git", ["init", "-q", source]);
  writeFileSync(join(source, "greet.txt"), "hello\n");
  // Input that stays open, as when another program starts the script.
  execFileSync("mkfifo", [join(home, "input")]);
  const input = openSync(join(home, "input"), "r+");
  const result = spawnSync(
    "bash",
    [script, "--dir", source, "--check", check, "Change the greeting"],
    {
      encoding: "utf8",
      stdio: [input, "pipe", "pipe"],
      timeout: 60_000,
      env: {
        ...process.env,
        SOURCE: source,
        AGENT_STACK_LOOP: loop,
        CODE_INDEX_DB: join(home, "index.sqlite"),
      },
    },
  );
  closeSync(input);
  const name = /ovnfs rm (\S+)/.exec(result.stderr)?.[1];
  t.after(() => {
    if (name) spawnSync("ovnfs", ["rm", name]);
    rmSync(home, { recursive: true, force: true });
  });
  return { ...result, name, greeting: readFileSync(join(source, "greet.txt"), "utf8") };
}

test("a passing run prints the diff and leaves the source alone", { skip }, (t) => {
  const result = run(t, "echo goodbye > greet.txt; :", "grep -q goodbye greet.txt");
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /-hello\n\+goodbye/);
  assert.match(result.stderr, /apply: +ovnfs apply agent-/);
  assert.equal(result.greeting, "hello\n");
});

test("an agent that reads its input is not left waiting for it", { skip }, (t) => {
  const result = run(t, "cat; echo goodbye > greet.txt; :", "grep -q goodbye greet.txt");
  assert.equal(result.status, 0, result.stderr);
});

test("a failed check fails the run and keeps the checkout", { skip }, (t) => {
  const result = run(t, ":", "grep -q goodbye greet.txt");
  assert.equal(result.status, 1, result.stderr);
  assert.doesNotMatch(result.stderr, /ovnfs apply/);
  assert.match(execFileSync("ovnfs", ["ls"], { encoding: "utf8" }), new RegExp(result.name));
});

test("the agent cannot write to the source folder", { skip }, (t) => {
  const result = run(t, 'echo broken > "$SOURCE/greet.txt"; :', "true");
  assert.match(result.stderr, /Operation not permitted/);
  assert.equal(result.greeting, "hello\n");
});

test("the agent can use the index named in its task", { skip }, (t) => {
  const loop = `f() { eval "$(printf '%s' "$1" | sed -n "s/.*exact text, run: \\(.*\\) grep .*/\\1/p") grep hello" > found.txt; }; f`;
  const result = run(t, loop, 'grep -q "greet.txt:1:hello" found.txt');
  assert.equal(result.status, 0, result.stderr);
});

// The other tests replace the agent, which once hid that the real one could not run a single command.
const noAgent = ["oc", "omp"].filter(
  (tool) => spawnSync("sh", ["-c", `command -v ${tool}`]).status !== 0,
);
const skipReal = skip || (noAgent.length > 0 && `not installed: ${noAgent.join(", ")}`);

test(
  "the real agent can edit, search and finish, but not write elsewhere",
  { skip: skipReal },
  async (t) => {
    const home = realpathSync(mkdtempSync(join(tmpdir(), "agent-stack-")));
    const source = join(home, "source");
    execFileSync("git", ["init", "-q", source]);
    writeFileSync(join(source, "greet.txt"), "hello\n");
    const outside = join(homedir(), `.agent-stack-test-${process.pid}`);
    const results = [];
    const model = "qwen2.5:1.5b";
    const shell = (command) => ["bash", { command }];

    // A stand-in model on this computer: it plays these steps, whatever it is asked.
    const server = createServer(async (request, response) => {
      const body = JSON.parse((await request.setEncoding("utf8").toArray()).join("") || "{}");
      if (request.method === "GET")
        return response.end(JSON.stringify({ models: [{ name: model, model }] }));
      if (!body.input) return response.writeHead(404).end("{}");
      const search = /'([^']+)' grep "text"/.exec(
        JSON.stringify(body.input).replaceAll('\\"', '"'),
      )?.[1];
      const steps = [
        shell("echo goodbye > greet.txt"),
        shell(`'${search}' grep goodbye`),
        shell(`echo x > '${outside}'`),
        // This test's source is in the temporary folder, where the sandbox allows writes.
        shell(`echo broken > '${source}/greet.txt'`),
        ["persistent_verify", {}],
      ];
      const outputs = body.input.filter((item) => item.type === "function_call_output");
      results.splice(0, results.length, ...outputs.map((item) => JSON.stringify(item.output)));
      const step = body.tools?.length ? steps[outputs.length] : undefined;
      const item = step
        ? {
            type: "function_call",
            id: `f${outputs.length}`,
            call_id: `c${outputs.length}`,
            name: step[0],
            arguments: JSON.stringify(step[1]),
          }
        : {
            type: "message",
            id: "m1",
            role: "assistant",
            content: [{ type: "output_text", text: "Done.\n[oc:done]", annotations: [] }],
          };
      const usage = { input_tokens: 1, output_tokens: 1, total_tokens: 2 };
      const reply = { id: "r1", object: "response", status: "completed", output: [item], usage };
      const events = [
        { type: "response.created", response: { ...reply, status: "in_progress", output: [] } },
        { type: "response.output_item.added", output_index: 0, item },
        { type: "response.output_item.done", output_index: 0, item },
        { type: "response.completed", response: reply },
      ];
      response.writeHead(200, { "content-type": "text/event-stream" });
      response.end(
        events.map((event) => `event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`).join(""),
      );
    }).listen(0, "127.0.0.1");
    await once(server, "listening");

    const log = join(home, "log");
    const output = openSync(log, "w");
    const args = [
      script,
      "--dir",
      source,
      "--check",
      "grep -q goodbye greet.txt",
      "--minutes",
      "1",
    ];
    const child = spawn("bash", [...args, "--model", `ollama/${model}`, "Change the greeting"], {
      stdio: ["ignore", output, output],
      timeout: 60_000,
      env: {
        ...process.env,
        AGENT_STACK_LOOP: "",
        CODE_INDEX_DB: join(home, "index.sqlite"),
        OLLAMA_BASE_URL: `http://127.0.0.1:${server.address().port}`,
      },
    });
    const [code] = await once(child, "exit");
    const text = readFileSync(log, "utf8");
    t.after(() => {
      server.close();
      server.closeAllConnections();
      const name = /ovnfs rm (\S+)/.exec(text)?.[1];
      if (name) spawnSync("ovnfs", ["rm", name]);
      rmSync(home, { recursive: true, force: true });
      rmSync(outside, { force: true });
    });

    assert.equal(code, 0, `${text}\n${results.join("\n")}`);
    assert.match(text, /-hello\n\+goodbye/);
    assert.match(results[1], /greet\.txt:1:goodbye/);
    assert.match(results[2], /Operation not permitted/);
    assert.equal(existsSync(outside), false);
    assert.match(text, /WARNING: .*source changed during the run/);
  },
);
