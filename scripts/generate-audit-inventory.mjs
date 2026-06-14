import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const root = process.cwd();
const args = [
  "--files",
  "-g",
  "!node_modules/**",
  "-g",
  "!target/**",
  "-g",
  "!dist/**",
  "-g",
  "!build/**",
  "-g",
  "!.next/**",
  "-g",
  "!coverage/**",
  "-g",
  "!runs/**",
  "-g",
  "!jobs/**",
  "-g",
  "!external/**",
  "-g",
  "!external_integrations/**",
  "-g",
  "!experiments*/**",
  "-g",
  "!test_experiments/**",
  "-g",
  "!training/checkpoints/**",
  "-g",
  "!Library/**",
  "-g",
  "!.git/**",
  "-g",
  "!.claude/worktrees/**",
  "-g",
  "!docs-site/node_modules/**",
  "-g",
  "!web/node_modules/**",
  "-g",
  "!web/company-console/.next/**",
  "-g",
  "!*.lock",
];

const raw = execFileSync("rg", args, { encoding: "utf8", cwd: root });
const allowed = /\.(rs|ts|tsx|js|jsx|mjs|cjs|py|go|sh|sql|ya?ml|json|toml|ron|html|css|md)$/;
const files = raw
  .split(/\n/)
  .filter(Boolean)
  .filter((file) => allowed.test(file))
  .sort();

const groups = [
  ["Rust core", (file) => file.startsWith("src/") && file.endsWith(".rs")],
  [
    "Rust crates/native",
    (file) => (file.startsWith("crates/") || file.startsWith("native/")) && file.endsWith(".rs"),
  ],
  ["SQL migrations", (file) => file.startsWith("migrations/") && file.endsWith(".sql")],
  [
    "Next web app",
    (file) =>
      file.startsWith("web/") &&
      !file.startsWith("web/company-console") &&
      !file.startsWith("web/remotion") &&
      !file.startsWith("web/node_modules"),
  ],
  ["Company console", (file) => file.startsWith("web/company-console/") && !file.includes("/.next/")],
  ["Desktop console", (file) => file.startsWith("web/company-console-desktop/")],
  ["Node/TS services", (file) => file.startsWith("services/") && !file.startsWith("services/statica/")],
  ["Statica service/app", (file) => file.startsWith("services/statica/")],
  ["SDKs", (file) => file.startsWith("company-os-sdk/")],
  ["Scripts", (file) => file.startsWith("scripts/") || file.startsWith("company-os-up.sh")],
  [
    "Config/schema/templates",
    (file) =>
      /^(config|schemas|templates|compose|deploy|eval-packs|architecture|infrastructure)\//.test(file) ||
      [
        "docker-compose.company-os.yml",
        "railway.toml",
        "clippy.toml",
        "Cargo.toml",
        "package.json",
        "skills-lock.json",
        "companies-lock.json",
        "config.json",
      ].includes(file),
  ],
  ["Skills/agent tools", (file) => file.startsWith("skills/") || file.startsWith("agent_tools/")],
  ["Tests/evals/examples", (file) => /^(tests|test_suite|eval|examples)\//.test(file)],
  [
    "Docs as executable/operator inputs",
    (file) =>
      /^(AGENTS\.md|README\.md|GOLDEN_PATH\.md|ARCHITECTURE.*\.md|docs\/|documentation\/|tasks\/|company-files\/|claudedocs\/)/.test(
        file,
      ),
  ],
  ["Other tracked audit-relevant files", () => true],
];

const assigned = new Set();
const md = [];
md.push("# HSM-II Defensive Security and Quality Audit");
md.push("");
md.push("Last updated: 2026-06-10");
md.push("");
md.push("## Scan Log / Coverage Checklist");
md.push("");
md.push("### Project Understanding");
md.push("");
md.push("- Root: `/Users/cno/hyper-stigmergic-morphogenesisII`.");
md.push(
  "- Project type: mixed Rust/TypeScript/JavaScript/Python/Go monorepo for HSM-II / Company OS agent runtime, console, SDKs, harnesses, tool execution, schedulers, migrations, and Statica-derived UI/service code.",
);
md.push("- Main Rust manifests: `Cargo.toml`, `crates/hsm-api-contract/Cargo.toml`, `native/company_os_native/Cargo.toml`.");
md.push(
  "- Main JS/TS manifests: `web/package.json`, `web/company-console/package.json`, `web/company-console-desktop/package.json`, `services/*/package.json`, `services/statica/package.json`, `company-os-sdk/typescript/package.json`, `docs-site/package.json`.",
);
md.push(
  "- Python/Go manifests: `company-os-sdk/python/pyproject.toml`, `agent_tools/scripts/requirements.txt`, `scripts/meta-harness/requirements.txt`, `services/statica/server/go.mod`.",
);
md.push(
  "- Primary untrusted input surfaces: HTTP/API routes, agent-chat prompts and tool calls, filesystem path parameters, shell/subprocess tools, connector/webhook/API clients, uploaded/attached files, markdown/rendered content, SQL-backed Company OS endpoints, daemon registration/heartbeat APIs, MCP/tool bridges, SDK/server examples, and config-driven schedulers.",
);
md.push("");
md.push("### Exclusions");
md.push("");
md.push("- `node_modules/`, `.next/`, `target/`, `dist/`, `build/`, `coverage/`: dependency/build artifacts, not authored source.");
md.push(
  "- `runs/`, `jobs/`, `experiments*/`, `test_experiments/`, `training/checkpoints/`, `Library/`: generated run outputs, local caches, model/training artifacts, or environmental state.",
);
md.push("- `.git/`, `.claude/worktrees/`: VCS internals or duplicate worktrees, not the active source tree.");
md.push("- `external/`, `external_integrations/`: imported third-party/reference code; excluded from owned-code audit unless later promoted into production paths.");
md.push("- lockfiles: dependency resolution artifacts; dependency vulnerability review should be run separately with ecosystem scanners.");
md.push("");
md.push("### Audit Order");
md.push("");
md.push("1. Auth/authz, credentials, daemon registration, runtime policy, and Company OS HTTP routes.");
md.push("2. Tool execution, filesystem access, subprocess/shell, browser/API/web ingestion, MCP bridges.");
md.push("3. SQL migrations/data access and concurrency-sensitive task/run state.");
md.push("4. Next.js/API routes and frontend trust boundaries.");
md.push("5. Node/TS services, SDKs, desktop app, Statica service/app.");
md.push("6. Scripts/config/templates/skills/operator docs that affect execution.");
md.push("7. Tests/examples for security assumptions and missing coverage.");
md.push("");
md.push("### Inventory Summary");
md.push("");
md.push(`- Total audit inventory files: ${files.length}`);
md.push("- Status key: pending, in progress, done, skipped-with-reason.");
md.push("");

for (const [name, predicate] of groups) {
  const list = files.filter((file) => !assigned.has(file) && predicate(file));
  if (!list.length) continue;
  list.forEach((file) => assigned.add(file));
  md.push(`#### ${name} (${list.length})`);
  md.push("");
  for (const file of list) {
    md.push(`- [ ] pending - \`${file}\``);
  }
  md.push("");
}

md.push("## Findings");
md.push("");
md.push("No findings recorded yet.");
md.push("");

fs.mkdirSync(path.join(root, "docs/bugs"), { recursive: true });
fs.writeFileSync(path.join(root, "docs/bugs/audit.md"), md.join("\n"));
console.log(`wrote docs/bugs/audit.md with ${files.length} inventory files`);
