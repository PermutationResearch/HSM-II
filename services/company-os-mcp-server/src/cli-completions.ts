export type CommandSurfaceEntry = {
  command: string;
  subcommands?: string[];
  flags: string[];
  /** An argv that must parse via parseCliArgs — the contract test keeps the surface honest. */
  sample: string[];
};

const OUTPUT_FLAGS = ["--table", "--quiet"];

export const COMMAND_SURFACE: CommandSurfaceEntry[] = [
  { command: "chat", flags: [], sample: ["chat"] },
  { command: "login", flags: ["--console-url", "--company", "--force", "--device", "--no-open"], sample: ["login", "--device"] },
  { command: "status", flags: [], sample: ["status"] },
  { command: "logout", flags: [], sample: ["logout"] },
  { command: "company", subcommands: ["list", "use", "profile", "invoice-format", "show", "set"], flags: ["--company-id", "--file", "--confirm", "--dry-run"], sample: ["company", "profile", "show"] },
  { command: "setup", flags: ["--agents", "--api-base", "--hsmii-home", "--yes", "--dry-run"], sample: ["setup", "--agents", "cursor,codex", "--dry-run"] },
  { command: "connect", subcommands: ["omp", "claude", "codex", "cursor", "windsurf", "gemini", "generic"], flags: ["--agent-dir", "--project-dir", "--api-base", "--install-dir", "--installer", "--no-start", "--open"], sample: ["connect", "codex", "--no-start"] },
  { command: "vocabulary", flags: [], sample: ["vocabulary"] },
  { command: "utilities", flags: [], sample: ["utilities"] },
  { command: "doctor", flags: ["--company-id", "--limit"], sample: ["doctor"] },
  { command: "operator-status", flags: ["--company-id", "--limit"], sample: ["operator-status"] },
  { command: "usage", flags: ["--company-id", "--limit"], sample: ["usage"] },
  { command: "cost", flags: ["--company-id", "--limit"], sample: ["cost"] },
  { command: "mcp", flags: ["--company-id", "--limit"], sample: ["mcp"] },
  { command: "context", flags: ["--company-id", "--run-id"], sample: ["context", "--run-id", "run-1"] },
  { command: "stats", flags: ["--company-id", "--limit"], sample: ["stats"] },
  { command: "memory", subcommands: ["search"], flags: ["--company-id", "--scope", "--latest-only", "--artifact-type"], sample: ["memory", "search", "pricing", "--latest-only"] },
  {
    command: "task",
    subcommands: ["list", "show", "assign", "create", "events", "run", "cancel"],
    flags: [
      "--company-id", "--state", "--agent", "--limit", "--offset", "--title", "--specification",
      "--owner", "--priority", "--idempotency-key", "--after-seq", "--prompt", "--skill", "--risk",
      "--backend", "--worker-lane", "--resume-if-stale", "--watch", "--reason", "--confirm", "--dry-run",
    ],
    sample: ["task", "create", "--title", "sample", "--idempotency-key", "k", "--dry-run"],
  },
  {
    command: "run",
    subcommands: ["pause", "resume"],
    flags: ["--company-id", "--reason", "--for", "--idempotency-key", "--confirm", "--dry-run"],
    sample: ["run", "pause", "run-1", "--reason", "hold", "--for", "2h", "--dry-run"],
  },
  { command: "events", flags: ["--company-id", "--after-seq", "--limit", "--follow", "--poll-ms"], sample: ["events", "run-1", "--follow"] },
  { command: "approvals", flags: ["--company-id", "--status", "--limit", "--offset"], sample: ["approvals"] },
  {
    command: "approval",
    subcommands: ["show", "decide", "approve", "reject"],
    flags: ["--company-id", "--decision", "--reason", "--confirm", "--dry-run"],
    sample: ["approval", "approve", "approval-1", "--reason", "sample", "--dry-run"],
  },
  { command: "receipt", subcommands: ["list", "show", "verify"], flags: ["--company-id"], sample: ["receipt", "list"] },
  { command: "verify", subcommands: ["task", "run"], flags: ["--company-id"], sample: ["verify", "task", "task-1"] },
  { command: "ps", flags: ["--company-id", "--task-id", "--status", "--limit", "--offset"], sample: ["ps"] },
  { command: "inspect", flags: ["--company-id"], sample: ["inspect", "run-1"] },
  { command: "what", flags: ["--company-id"], sample: ["what", "run-1"] },
  { command: "why", flags: ["--company-id"], sample: ["why", "run-1"] },
  { command: "timeline", flags: ["--company-id"], sample: ["timeline", "run-1"] },
  { command: "diff", flags: ["--company-id"], sample: ["diff", "run-1", "frame-1", "frame-2"] },
  { command: "preview", flags: ["--company-id", "--operation"], sample: ["preview", "run-1", "frame-1", "--operation", "rewind"] },
  { command: "rewind", flags: ["--company-id"], sample: ["rewind", "run-1", "frame-1"] },
  { command: "replay", flags: ["--company-id"], sample: ["replay", "run-1", "frame-1"] },
  { command: "steer", flags: ["--company-id", "--text", "--confirm", "--dry-run"], sample: ["steer", "run-1", "--text", "sample", "--dry-run"] },
  {
    command: "prepare-fork",
    flags: ["--company-id", "--source-checkpoint-id", "--branches", "--confirm", "--dry-run"],
    sample: [
      "prepare-fork", "run-1", "frame-1", "--source-checkpoint-id", "cp-1",
      "--branches", '[{"label":"a","workspace_slug":"a","budget_scope":"a"},{"label":"b","workspace_slug":"b","budget_scope":"b"}]',
    ],
  },
  { command: "select-winner", flags: ["--company-id", "--rationale", "--confirm", "--dry-run"], sample: ["select-winner", "fork-1", "branch-1", "--rationale", "sample"] },
  { command: "completions", subcommands: ["zsh"], flags: [], sample: ["completions", "zsh"] },
  { command: "help", flags: [], sample: ["help"] },
];

export function zshCompletionScript(): string {
  const commandLines = COMMAND_SURFACE
    .map((entry) => `    '${entry.command}:Company OS ${entry.command} command'`)
    .join("\n");
  const cases = COMMAND_SURFACE
    .map((entry) => {
      const words = [...(entry.subcommands ?? []), ...entry.flags, ...OUTPUT_FLAGS];
      return `    ${entry.command})\n      _values 'argument' ${words.map((word) => `'${word}'`).join(" ")}\n      ;;`;
    })
    .join("\n");
  return `#compdef company-os companyos
# Generated by \`company-os completions zsh\`. Source or install into a fpath dir.

_company_os() {
  local -a _cos_commands
  _cos_commands=(
${commandLines}
  )
  if (( CURRENT == 2 )); then
    _describe 'company-os command' _cos_commands
    return
  fi
  case $words[2] in
${cases}
    *)
      ;;
  esac
}

_company_os "$@"
`;
}
