#!/usr/bin/env node
// Optional OMP_BIN adapter for Blood Agent. The launcher must be the normal
// guarded OMP executable. Delegate directly, keeping signals and standard I/O.
import { realpathSync } from "node:fs";
import { isAbsolute } from "node:path";
import { fileURLToPath } from "node:url";
import { endpoint } from "./project-prefix.js";
import { bloodPrompt } from "./blood-key.js";

const hook = fileURLToPath(new URL("./blood-key.js", import.meta.url));
const flags = [
  "--print",
  "--mode",
  "json",
  "--tools=",
  "--only-mcp",
  "agent",
  "--no-extensions",
  "--no-skills",
  "--no-rules",
  "--no-context-files",
  "--no-lsp",
  "--no-title",
  "--auto-approve",
  "--session-dir",
];

export function plan(args, env, cwd) {
  const {
    BLOOD_OMP_LAUNCHER: exe,
    BLOOD_OMP_MODEL: selected,
    BLOOD_OMP_ENDPOINT: base,
    ...child
  } = env;
  if (
    !exe ||
    !isAbsolute(exe) ||
    realpathSync(exe) === realpathSync(fileURLToPath(import.meta.url))
  ) {
    throw Error("Select the absolute path to your normal OMP launcher");
  }
  delete child.BLOOD_OMP_BINDING;
  child.OMP_BIN = exe;
  const result = { exe, args, env: child };
  // Only the exact guarded chat invocation can opt into tool selection.
  const optimized = env.BLOOD_OMP_OPTIMIZE === "1";
  // RPC receives prompts on stdin. Validate the same restricted tool set and
  // provider binding as print mode before attaching the trusted extension.
  const rpc = optimized && args[0] === "--mode" && args[1] === "rpc";
  const expected = rpc ? ["--mode", "rpc", ...flags.slice(3)] : flags;
  const keyed = !rpc && args.at(-3) === "--prompt-cache-key";
  if (!args.length || (!optimized && !keyed && !bloodPrompt(args.at(-1)))) return result;
  const key = keyed ? args.at(-2) : undefined;
  const url = endpoint(base);
  const n = expected.length;
  const model = selected ?? (keyed ? undefined : args[n + 6]);
  const keyIndex = args.length - (rpc ? 0 : keyed ? 3 : 1);
  const resumed = optimized && !keyed && args[keyIndex - 1] === "--continue";
  const optionsEnd = resumed ? keyIndex - 1 : keyIndex;
  const validShape =
    expected.every((flag, i) => flag === args[i]) &&
    args[n + 1] === "--system-prompt" &&
    args[n + 3] === "--max-cost" &&
    args[n + 5] === "--model" &&
    args[n + 6] === model &&
    (optionsEnd === n + 7 || (optionsEnd === n + 9 && args[n + 7] === "--thinking"));
  if (
    !validShape ||
    !/^[\w.-]+\/[\w./:-]+$/.test(model) ||
    (base && !url) ||
    (keyed && (!url || !/^hsm-[0-9a-f]{40}$/.test(key) || !bloodPrompt(args.at(-1))))
  ) {
    if (rpc) throw Error("Expected a scoped Blood RPC session");
    if (!keyed) return result;
    throw Error("Expected a scoped Blood project request and matching OMP model and endpoint");
  }
  child.BLOOD_OMP_BINDING = JSON.stringify({ root: realpathSync(cwd), model, url, key });
  // Remove the unscoped CLI hint. Only the allowlisted hook can attach it,
  // after OMP's model selection and wire format conversion.
  // The managed working directory holds OMP state, never project sources.
  // Walking it for context can trigger an unrelated model request.
  result.args = [
    ...args.slice(0, keyIndex),
    ...(rpc ? ["--no-prewalk"] : []),
    "--trusted-extension",
    hook,
    ...(rpc ? [] : [args.at(-1)]),
  ];
  return result;
}

if (import.meta.main) {
  try {
    const { exe, args, env } = plan(process.argv.slice(2), process.env, process.cwd());
    process.execve(exe, [exe, ...args], env);
  } catch {
    console.error("Blood OMP adapter could not validate or start the selected launcher.");
    process.exitCode = 1;
  }
}
