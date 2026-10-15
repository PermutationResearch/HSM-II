import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";

import type { CompletionResource, CompletionShell } from "./cli-command.js";
import { findCommand } from "./cli-parse.js";
import { rowArray } from "./cli-render.js";
import { COMMANDS, type Completer, type CommandSpec, type FlagSpec } from "./cli-spec.js";
import { COMPANY_OS_HOSTS } from "./integration.js";
import { SETUP_AGENT_IDS } from "./setup.js";

/** A line the shell script turns into its own file completion. */
export const FILE_DIRECTIVE = ":file";

export type Candidate = { value: string; description?: string };

export type IdLister = (resource: CompletionResource) => Promise<Candidate[]>;

const RESOURCES = new Set<string>(["company", "task", "run", "approval", "receipt"]);
const GLOBAL_COMPLETION_FLAGS: Candidate[] = [
  { value: "--json", description: "canonical JSON output" },
  { value: "--format", description: "json, table, or ids" },
  { value: "--fields", description: "project these fields" },
  { value: "--help", description: "help for this command" },
];

/** Child words reachable after `prefix`: canonical paths only (aliases stay typeable but unlisted), with a summary for leaves. */
function childCandidates(prefix: readonly string[]): Candidate[] {
  const seen = new Map<string, Candidate>();
  for (const command of COMMANDS) {
    if (command.hidden) continue;
    const path = command.path;
    if (path.length <= prefix.length || !prefix.every((word, index) => path[index] === word)) continue;
    const word = path[prefix.length];
    if (seen.has(word)) continue;
    const leaf = path.length === prefix.length + 1;
    seen.set(word, { value: word, description: leaf ? command.summary : "commands" });
  }
  return [...seen.values()];
}

/** Longest prefix of `words` that names a command, and how many words it used. */
function resolveCompleted(words: readonly string[]): { command?: CommandSpec; depth: number } {
  for (let depth = words.length; depth > 0; depth -= 1) {
    const command = findCommand(words.slice(0, depth));
    if (command) return { command, depth };
  }
  return { depth: 0 };
}

async function valuesFor(completer: Completer | undefined, values: readonly string[] | undefined, list: IdLister): Promise<Candidate[] | "file"> {
  if (values) return values.map((value) => ({ value }));
  switch (completer) {
    case undefined:
      return [];
    case "file":
      return "file";
    case "shell":
      return ["bash", "zsh", "fish"].map((value) => ({ value }));
    case "client":
      return SETUP_AGENT_IDS.map((value) => ({ value }));
    case "host":
      return COMPANY_OS_HOSTS.map((value) => ({ value }));
    default:
      return RESOURCES.has(completer) ? await list(completer as CompletionResource) : [];
  }
}

function flagFor(command: CommandSpec, token: string): FlagSpec | undefined {
  if (!token.startsWith("-")) return undefined;
  const name = token.startsWith("--") ? token.slice(2) : undefined;
  return (command.flags ?? []).find((flag) =>
    name !== undefined ? flag.name === name || (flag.aliases ?? []).includes(name) : flag.short === token.slice(1));
}

/**
 * Candidates for the last word of `words` (the word being typed; may be "").
 * Pure apart from `list`, which fetches ids for resources.
 */
export async function completeWords(words: readonly string[], list: IdLister): Promise<Candidate[] | "file"> {
  const current = words.length ? words[words.length - 1] : "";
  const before = words.slice(0, -1);
  const { command, depth } = resolveCompleted(before);
  const filter = (candidates: Candidate[]) => candidates.filter((candidate) => candidate.value.startsWith(current));

  if (!command) {
    // Still choosing the command path: words so far must be a group prefix.
    return filter(childCandidates(before.map((word) => word.toLowerCase())));
  }
  if (command.passthrough && command.id !== "schema" && command.id !== "help") {
    return current.startsWith("-") ? filter(GLOBAL_COMPLETION_FLAGS) : [];
  }
  const after = before.slice(depth);
  const previous = after[after.length - 1];
  const previousFlag = previous ? flagFor(command, previous) : undefined;
  if (previousFlag && previousFlag.type !== "boolean" && !previous.includes("=")) {
    const values = await valuesFor(previousFlag.complete, previousFlag.values, list);
    return values === "file" ? "file" : filter(values);
  }
  if (current.startsWith("-")) {
    const flags = (command.flags ?? []).map((flag) => ({ value: `--${flag.name}`, description: flag.description }));
    return filter([...flags, ...GLOBAL_COMPLETION_FLAGS]);
  }
  // Positionals typed so far: words after the path that are neither flags nor flag values.
  let positional = 0;
  for (let index = 0; index < after.length; index += 1) {
    const token = after[index];
    const flag = flagFor(command, token);
    if (flag) {
      if (flag.type !== "boolean" && !token.includes("=")) index += 1;
      continue;
    }
    if (!token.startsWith("-")) positional += 1;
  }
  const children = positional === 0 ? childCandidates(command.path) : [];
  if (command.id === "schema" || command.id === "help") return filter(childCandidates(after));
  const spec = command.args?.[positional];
  const values = spec ? await valuesFor(spec.complete, undefined, list) : [];
  if (values === "file") return "file";
  return filter([...children, ...values]);
}

export function formatCandidates(result: Candidate[] | "file"): string {
  if (result === "file") return FILE_DIRECTIVE;
  return result
    .map((candidate) => {
      const description = candidate.description?.replace(/[\t\n\r]+/g, " ").slice(0, 80);
      return description ? `${candidate.value}\t${description}` : candidate.value;
    })
    .join("\n");
}

// ---------------------------------------------------------------------------
// Cached id lookups

const CACHE_TTL_MS = 60_000;
const LOOKUP_TIMEOUT_MS = 2_500;

export function completionCachePath(resource: CompletionResource, env: Record<string, string | undefined> = process.env): string {
  const base = env.XDG_CACHE_HOME || (process.platform === "darwin" ? join(homedir(), "Library", "Caches") : join(homedir(), ".cache"));
  return join(base, "companyos", `complete-${resource}.json`);
}

type CacheFile = { at: number; items: Candidate[] };

function readCache(path: string, now: number): Candidate[] | undefined {
  try {
    const parsed = JSON.parse(readFileSync(path, "utf8")) as CacheFile;
    if (typeof parsed.at === "number" && now - parsed.at < CACHE_TTL_MS && Array.isArray(parsed.items)) return parsed.items;
  } catch {
    // A missing or unreadable cache is a miss.
  }
  return undefined;
}

function writeCache(path: string, items: Candidate[], now: number): void {
  try {
    mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
    const temporary = `${path}.${process.pid}.tmp`;
    writeFileSync(temporary, JSON.stringify({ at: now, items } satisfies CacheFile), { mode: 0o600 });
    renameSync(temporary, path);
  } catch {
    // Completion must never fail because the cache is unwritable.
  }
}

const LABEL_KEYS = ["title", "name", "summary", "slug", "status", "state"];
const ID_KEYS = ["id", "run_id", "receipt_id", "approval_id", "task_id", "company_id"];

/** Rows of a list payload as id + short label. */
export function candidatesFromPayload(value: unknown): Candidate[] {
  const rows = rowArray(value) ?? [];
  const candidates: Candidate[] = [];
  for (const row of rows) {
    const id = ID_KEYS.map((key) => row[key]).find((candidate): candidate is string => typeof candidate === "string" && candidate.trim() !== "");
    if (!id) continue;
    const label = LABEL_KEYS.map((key) => row[key]).find((candidate): candidate is string => typeof candidate === "string" && candidate.trim() !== "");
    candidates.push(label ? { value: id, description: label } : { value: id });
  }
  return candidates.slice(0, 100);
}

/**
 * Ids for one resource: a fresh cache hit, else one bounded host read that
 * refreshes the cache. Any failure (signed out, host down, timeout) yields no
 * candidates; completion never prompts or prints an error.
 */
export function cachedIdLister(
  fetchIds: (resource: CompletionResource) => Promise<Candidate[]>,
  env: Record<string, string | undefined> = process.env,
  now: () => number = Date.now,
): IdLister {
  return async (resource) => {
    const path = completionCachePath(resource, env);
    const cached = readCache(path, now());
    if (cached) return cached;
    try {
      let timer: NodeJS.Timeout | undefined;
      const timeout = new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new Error("completion lookup timed out")), LOOKUP_TIMEOUT_MS);
      });
      const items = await Promise.race([fetchIds(resource), timeout]).finally(() => clearTimeout(timer));
      writeCache(path, items, now());
      return items;
    } catch {
      return [];
    }
  };
}

// ---------------------------------------------------------------------------
// Shell scripts. Each one asks the CLI itself (`__complete`) so the scripts
// never encode the command surface and cannot drift from it.

export function completionScript(shell: CompletionShell): string {
  if (shell === "bash") return bashScript();
  if (shell === "fish") return fishScript();
  return zshScript();
}

function bashScript(): string {
  return `# Company OS bash completion. Generated by \`company-os completion bash\`.
# Install: company-os completion bash > ~/.local/share/bash-completion/completions/company-os
_company_os_complete() {
  local cur="\${COMP_WORDS[COMP_CWORD]}"
  local out
  out="$("\${COMP_WORDS[0]}" __complete "\${COMP_WORDS[@]:1:COMP_CWORD}" 2>/dev/null)" || return 0
  if [[ "$out" == "${FILE_DIRECTIVE}" ]]; then
    mapfile -t COMPREPLY < <(compgen -f -- "$cur")
    return 0
  fi
  local IFS=$'\\n'
  mapfile -t COMPREPLY < <(compgen -W "$(printf '%s\\n' "$out" | cut -f1)" -- "$cur")
  if declare -F __ltrim_colon_completions >/dev/null; then __ltrim_colon_completions "$cur"; fi
}
complete -o default -F _company_os_complete company-os companyos cos
`;
}

function zshScript(): string {
  return `#compdef company-os companyos cos
# Company OS zsh completion. Generated by \`company-os completion zsh\`.
# Install: company-os completion zsh > "\${fpath[1]}/_company-os"  (or source it)
_company_os() {
  local -a lines candidates
  local line value desc
  lines=("\${(@f)$("\${words[1]}" __complete "\${(@)words[2,CURRENT]}" 2>/dev/null)}")
  if [[ "\${lines[1]}" == "${FILE_DIRECTIVE}" ]]; then
    _files
    return
  fi
  for line in "\${lines[@]}"; do
    [[ -z "$line" ]] && continue
    value="\${line%%$'\\t'*}"
    if [[ "$line" == *$'\\t'* ]]; then desc="\${line#*$'\\t'}"; else desc="$value"; fi
    candidates+=("\${value//:/\\\\:}:$desc")
  done
  _describe -t commands 'company-os' candidates
}
if [[ "\${funcstack[1]}" == "_company_os" ]]; then
  _company_os "$@"
else
  compdef _company_os company-os companyos cos
fi
`;
}

function fishScript(): string {
  return `# Company OS fish completion. Generated by \`company-os completion fish\`.
# Install: company-os completion fish > ~/.config/fish/completions/company-os.fish
function __company_os_complete
    set -l tokens (commandline -opc)
    set -l out ($tokens[1] __complete $tokens[2..-1] (commandline -ct) 2>/dev/null)
    if test "$out[1]" = "${FILE_DIRECTIVE}"
        __fish_complete_path (commandline -ct)
        return
    end
    printf '%s\\n' $out
end
for cmd in company-os companyos cos
    complete -c $cmd -f -a '(__company_os_complete)'
end
`;
}
