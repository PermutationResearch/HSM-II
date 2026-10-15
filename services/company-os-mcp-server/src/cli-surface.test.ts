import assert from "node:assert/strict";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { CompanyOsMcpClient, createCompanyOsToolHandlers } from "./client.js";
import { skillMarkdown, skillPath } from "./cli-agent.js";
import { cachedIdLister, completeWords, completionCachePath, completionScript, formatCandidates } from "./cli-completions.js";
import { cliSchema, findCommand, helpFor, parseCommandLine, rootHelp } from "./cli-parse.js";
import { COMMANDS, validateApiPath, type CommandEffect } from "./cli-spec.js";

/** Split an example line like a shell would for the quoting the examples use. */
function words(line: string): string[] {
  const out: string[] = [];
  const pattern = /"([^"]*)"|'([^']*)'|(\S+)/g;
  for (const match of line.matchAll(pattern)) out.push(match[1] ?? match[2] ?? match[3]);
  return out;
}

test("every command path and alias resolves to exactly its spec", () => {
  const seen = new Set<string>();
  for (const command of COMMANDS) {
    for (const path of [command.path, ...(command.aliases ?? [])]) {
      const key = path.join(" ");
      assert.ok(!seen.has(key), `${key} is defined twice`);
      seen.add(key);
      assert.equal(findCommand(path), command, `${key} must resolve to ${command.id}`);
    }
  }
});

test("every documented example parses against the real parser", () => {
  for (const command of COMMANDS) {
    for (const example of command.examples ?? []) {
      if (example.includes(">")) continue; // install redirections, not CLI words
      const argv = words(example);
      assert.equal(argv[0], "company-os", `example must start with company-os: ${example}`);
      // Global output flags are removed before parsing, as main() does.
      const filtered: string[] = [];
      for (let index = 1; index < argv.length; index += 1) {
        if (["--json", "--table", "--quiet", "--all"].includes(argv[index])) continue;
        if (argv[index] === "--fields") {
          index += 1;
          continue;
        }
        filtered.push(argv[index]);
      }
      assert.doesNotThrow(() => parseCommandLine(filtered, {}), `example for ${command.id} must parse: ${example}`);
    }
  }
});

test("every command has help, and the root help lists every visible command", () => {
  const root = rootHelp();
  for (const command of COMMANDS) {
    const help = helpFor(command.path);
    assert.match(help, new RegExp(`company-os ${command.path.join(" ")} — `), `${command.id} help names the command`);
    if (!command.hidden) assert.ok(root.includes(command.path.join(" ")), `root help lists ${command.id}`);
    for (const flag of command.flags ?? []) assert.ok(help.includes(`--${flag.name}`), `${command.id} help documents --${flag.name}`);
  }
  assert.match(helpFor(["task"]), /task run/, "a group topic lists its commands");
  assert.throws(() => helpFor(["nope"]), /no help topic nope/);
});

test("--help after a command asks for that command's help instead of running it", () => {
  assert.deepEqual(parseCommandLine(["task", "cancel", "task-1", "--confirm", "--help"], {}), { kind: "help", topic: ["task", "cancel"] });
  assert.deepEqual(parseCommandLine(["ps", "-h"], {}), { kind: "help", topic: ["run", "list"] }, "an alias shows the canonical command's help");
  assert.deepEqual(parseCommandLine(["task", "--help"], {}), { kind: "help", topic: ["task"] });
  assert.deepEqual(parseCommandLine(["action", "invoke", "x", "--", "--help"], {}), { kind: "action", args: ["invoke", "x", "--", "--help"] });
});

test("the schema is offline, versioned JSON covering every visible command, flag, and exit code", () => {
  const schema = cliSchema() as {
    schema: string;
    version: string;
    exit_codes: Array<{ kind: string; code: number }>;
    commands: Array<{ id: string; effect: CommandEffect; flags: Array<{ name: string }>; mutation?: unknown }>;
  };
  assert.equal(schema.schema, "company_os.cli.schema.v1");
  assert.match(schema.version, /^\d+\.\d+\.\d+/);
  assert.deepEqual(schema.exit_codes.map((entry) => entry.code), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
  const ids = new Set(schema.commands.map((command) => command.id));
  for (const command of COMMANDS) assert.equal(ids.has(command.id), !command.hidden, command.id);
  for (const command of schema.commands) {
    if (command.effect === "write" && command.mutation) {
      const flags = command.flags.map((flag) => flag.name);
      assert.ok(flags.includes("dry-run"), `${command.id} write must accept --dry-run`);
      assert.ok(flags.includes("confirm"), `${command.id} write must accept --confirm`);
    }
  }
  assert.deepEqual((cliSchema(["task", "run"]) as { commands: Array<{ id: string }> }).commands.map((command) => command.id), ["task.run"]);
  assert.ok((cliSchema(["run"]) as { commands: unknown[] }).commands.length > 5, "a group topic returns its commands");
  JSON.parse(JSON.stringify(schema));
});

test("every spec handler exists on the shared Company OS tool handlers", () => {
  const handlers = createCompanyOsToolHandlers(new CompanyOsMcpClient({ apiBase: "http://company.test", fetchImpl: async () => new Response("{}") }));
  for (const command of COMMANDS) {
    if (command.tool) assert.equal(typeof (handlers as Record<string, unknown>)[command.tool], "function", `${command.id} calls ${command.tool}`);
  }
});

type Disposition = "ReadOnly" | "Governed" | "PreviewOnly" | "Unsupported";

function rustVocabulary(): Map<string, Disposition> {
  const source = readFileSync(new URL("../../../crates/company-os-api/src/operator.rs", import.meta.url), "utf8");
  const body = source.slice(source.indexOf("pub fn operator_vocabulary()"));
  const verbs = new Map<string, Disposition>();
  for (const match of body.matchAll(/OperatorVerb::(\w+),\s*(ReadOnly|Governed|PreviewOnly|Unsupported),/g)) {
    verbs.set(match[1].toLowerCase(), match[2] as Disposition);
  }
  return verbs;
}

/**
 * A ReadOnly verb must be a read; Governed and PreviewOnly verbs are writes.
 * An Unsupported verb may stay on the CLI only when the command says so up
 * front in its `hostCaveat` (help and schema both show it), so nobody mistakes
 * the host's refusal for a CLI bug.
 */
test("CLI verbs agree with the Rust operator vocabulary's dispositions", () => {
  const vocabulary = rustVocabulary();
  assert.ok(vocabulary.size >= 10, "operator.rs vocabulary entries must parse");
  const drift = new Map<string, string>();
  for (const command of COMMANDS) {
    for (const verb of command.verbs ?? []) {
      const disposition = vocabulary.get(verb);
      assert.ok(disposition, `${command.id} claims verb ${verb}, which operator.rs does not define`);
      const compatible = disposition === "ReadOnly"
        ? command.effect === "read" || command.effect === "stream"
        : disposition === "Unsupported"
          ? command.hostCaveat !== undefined && command.effect === "write"
          : command.effect === "write";
      if (!compatible) drift.set(verb, `${command.id} is ${command.effect} but operator.rs says ${disposition}`);
      if (command.hostCaveat !== undefined && disposition !== "Unsupported") {
        drift.set(verb, `${command.id} carries a host caveat but operator.rs now says ${disposition}; drop the caveat`);
      }
    }
  }
  assert.deepEqual(Object.fromEntries(drift), {}, "CLI verbs and operator.rs dispositions disagree");
  const pause = COMMANDS.find((command) => command.id === "run.pause");
  assert.ok(pause?.hostCaveat && helpFor(pause.path).includes(pause.hostCaveat), "run pause help states the host refusal");
});

test("completion scripts delegate to the CLI and register every binary name", () => {
  for (const shell of ["bash", "zsh", "fish"] as const) {
    const script = completionScript(shell);
    assert.match(script, /__complete/, `${shell} asks the CLI for candidates`);
    for (const name of ["company-os", "companyos", "cos"]) assert.ok(script.includes(name), `${shell} registers ${name}`);
    assert.match(script, /:file/, `${shell} handles the file directive`);
  }
  assert.match(completionScript("zsh"), /^#compdef company-os companyos cos/);
});

test("completion candidates come from the spec, enums, and cached host ids", async () => {
  const fetched: string[] = [];
  const list = async (resource: string) => {
    fetched.push(resource);
    return resource === "run" ? [{ value: "run-1", description: "Nightly sync" }, { value: "run-2" }] : [];
  };
  const values = async (typed: string[]) => {
    const result = await completeWords(typed, list as never);
    return result === "file" ? "file" : result.map((candidate) => candidate.value);
  };
  assert.ok((await values([""])).includes("today"));
  assert.deepEqual(await values(["ta"]), ["task"], "aliases (tasks) stay out of command lists");
  assert.ok((await values(["task", ""])).includes("run"));
  assert.ok(!(await values(["task", ""])).includes("tasks"), "aliases stay out of subcommand lists");
  assert.ok((await values(["task", "run", "task-1", "--"])).includes("--idempotency-key"));
  assert.deepEqual(await values(["approval", "decide", "a-1", "--decision", ""]), ["approved", "rejected"]);
  assert.deepEqual(await values(["run", "show", "run-"]), ["run-1", "run-2"]);
  assert.deepEqual(await values(["inspect", ""]), ["run-1", "run-2"], "aliases complete like their command");
  assert.equal(await values(["company", "profile", "set", "--file", ""]), "file");
  assert.deepEqual(await values(["completion", "f"]), ["fish"]);
  assert.deepEqual(fetched, ["run", "run"]);
  assert.equal(formatCandidates([{ value: "run-1", description: "Nightly\tsync" }, { value: "x" }]), "run-1\tNightly sync\nx");
  assert.equal(formatCandidates("file"), ":file");
});

test("cached id lookups reuse a fresh cache and swallow failures", async () => {
  const env = { XDG_CACHE_HOME: mkdtempSync(join(tmpdir(), "cos-complete-")) };
  let now = 1_000_000;
  let calls = 0;
  const lister = cachedIdLister(async () => {
    calls += 1;
    return [{ value: `task-${calls}` }];
  }, env, () => now);
  assert.deepEqual(await lister("task"), [{ value: "task-1" }]);
  assert.deepEqual(await lister("task"), [{ value: "task-1" }], "a fresh cache answers without the host");
  now += 61_000;
  assert.deepEqual(await lister("task"), [{ value: "task-2" }], "a stale cache refetches");
  assert.ok(completionCachePath("task", env).startsWith(env.XDG_CACHE_HOME));
  const failing = cachedIdLister(async () => {
    throw new Error("Not logged in");
  }, env, () => now);
  assert.deepEqual(await failing("run"), []);
});

test("api paths stay under /api/ with no traversal, query strings, or control characters", () => {
  assert.equal(validateApiPath("/api/company/operator-vocabulary"), "/api/company/operator-vocabulary");
  for (const bad of ["/healthz", "api/company", "/api/../admin", "/api/%2e%2e/admin", "/api/a%2Fb", "/api/x?y=1", "/api/x#y", "/api/a b", "/api/\u0007"]) {
    assert.throws(() => validateApiPath(bad), /api path/, bad);
  }
});

test("the agent skill is generated from the spec and lands in the agent's skills directory", () => {
  const skill = skillMarkdown();
  assert.match(skill, /^---\nname: company-os\ndescription: /);
  assert.match(skill, /company-os today/);
  assert.match(skill, /--dry-run/);
  assert.match(skill, /Never decide an approval/);
  assert.ok(skill.length < 8_000, "the skill stays short enough to load on demand");
  const env = { home: "/home/op", claudeConfigDir: undefined, codexHome: undefined };
  assert.equal(skillPath("claude-code", env), "/home/op/.claude/skills/company-os/SKILL.md");
  assert.equal(skillPath("codex", env), "/home/op/.codex/skills/company-os/SKILL.md");
  assert.equal(skillPath("cursor", env), undefined);
});
