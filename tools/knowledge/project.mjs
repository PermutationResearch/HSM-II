// Read-only local views. Commands run from the operator's binary directory,
// never the project, and receive no provider, proxy, forge or Git credentials.
import { spawnSync } from "node:child_process";
import { lstatSync, realpathSync } from "node:fs";
import { isAbsolute, join } from "node:path";

function directory(path, label) {
  if (!isAbsolute(path) || !lstatSync(path).isDirectory())
    throw new Error("Expected an absolute " + label + " directory");
  return realpathSync.native(path);
}

function read(binDir, tool, args, env) {
  const { status, stdout } = spawnSync(join(binDir, tool), args, {
    cwd: binDir,
    env,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "ignore"],
    timeout: 30_000,
    maxBuffer: 4 * 1024 * 1024,
  });
  // Tool errors may contain local paths or invalid private ledger data.
  if (status !== 0) throw new Error("Cannot inspect the selected project with " + tool);
  return stdout;
}

function issueTitle(title) {
  const line = title.replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu, " ").trim();
  // A title may contain a paste from a shell or credentialed URL. Withhold
  // the whole line where indicated, never just the suspected value.
  const path = /(?:^|[\s\x60"'(=:])(?:~?\/|[a-z]:\\)|:\/\//i;
  const auth = /(?:token|password|secret|api[_-]?key)\s*[:=]|\bbearer\s+|\b(?:sk-|gh[pousr]_)/i;
  if (path.test(line) || auth.test(line)) return "Title withheld";
  return line.replace(/[\\`*_{}\[\]()<>#!|]/g, "\\$&");
}

function flywheelPages(binDir, env, ids) {
  if (!Array.isArray(ids) || ids.length > 128 || new Set(ids).size !== ids.length) {
    throw new Error("Select up to 128 distinct Flywheel IDs");
  }
  for (const id of ids) {
    if (
      typeof id !== "string" ||
      !/^[a-z0-9][a-z0-9_-]*(?:\.[a-z0-9_-]+)*$/.test(id) ||
      id.length > 128 ||
      /\.(md|html)$/.test(id)
    )
      throw new Error("Invalid Flywheel ID");
  }
  if (!ids.length) return [];
  if (!lstatSync(env.BEADS_DIR).isDirectory())
    throw new Error("Expected a local Flywheel directory");
  for (const file of ["issues.jsonl", "config.yaml", "policy.yaml", "gates.jsonl"]) {
    const stat = lstatSync(join(env.BEADS_DIR, file), { throwIfNoEntry: false });
    if (stat ? !stat.isFile() : file === "issues.jsonl")
      throw new Error("Invalid Flywheel ledger input");
  }
  const output = read(binDir, "flywheel", ["--json", "show", ...ids], env);
  let rows;
  try {
    rows = JSON.parse(output);
  } catch {
    throw new Error("Invalid Flywheel response");
  }
  if (!Array.isArray(rows) || rows.length !== ids.length)
    throw new Error("Unexpected Flywheel issue count");
  return ids.map((id, i) => {
    // Flywheel also accepts ID suffixes. Export only an exact, explicit match.
    const row = rows[i];
    if (
      row?.id !== id ||
      typeof row.title !== "string" ||
      !Number.isSafeInteger(row.priority) ||
      typeof row.status !== "string" ||
      !/^[a-z_]+$/.test(row.status) ||
      row.status === "tombstone"
    ) {
      throw new Error("Expected an exact, active Flywheel record");
    }
    return {
      route: "/flywheel/" + id,
      title: "Flywheel · " + id,
      status: row.status,
      markdown:
        "# Flywheel " +
        id +
        "\n\n- Status " +
        row.status +
        "\n- Priority P" +
        row.priority +
        "\n\nIssue title (untrusted project text)\n\n> " +
        issueTitle(row.title) +
        "\n",
    };
  });
}

// Preserve the launch warning without copying paths or tool configuration.
function review(report) {
  const categories = new Set();
  for (const line of report) {
    if (!line.startsWith('  "')) continue;
    if (line.includes('/.omp/extensions"')) categories.add("OMP extensions");
    else if (line.includes('/.omp/tools"')) categories.add("OMP tools");
    else if (/\/(?:\.?mcp\.json|opencode\.json|\.codex\/config\.toml)"/.test(line))
      categories.add("MCP configuration");
    else categories.add("Other project inputs");
  }
  if (!categories.size) return "";
  return (
    "\n## Review before running code or granting write access\n\n" +
    [...categories].map((item) => "- " + item + "\n").join("")
  );
}

export function projectPages({ root, binDir, issueIds = [], checkout, watch }) {
  const source = directory(root, "project");
  const git = lstatSync(join(source, ".git"), { throwIfNoEntry: false });
  if (!git?.isDirectory() && !git?.isFile()) throw new Error("Select the project Git root");
  const roots = [source];
  if (
    Array.isArray(issueIds) &&
    !issueIds.length &&
    checkout === undefined &&
    watch === undefined
  ) {
    return { pages: [], roots };
  }
  const bin = directory(binDir, "tool");
  const { HOME, CHECKOUTS_STATE, CHECKOUTS_DIR, ISSUES_HOME, XDG_STATE_HOME } = process.env;
  const state = XDG_STATE_HOME || join(HOME, ".local/state");
  const env = {
    HOME,
    PATH: "/usr/bin:/bin",
    BEADS_DIR: join(source, ".beads"),
    CHECKOUTS_STATE: CHECKOUTS_STATE || join(state, "checkouts"),
    ISSUES_HOME: ISSUES_HOME || join(state, "issues"),
    AGENT_PROJECT_MODE: "isolated",
    CODE_AGENT_BIN: join(bin, "code-agent"),
  };
  const pages = flywheelPages(bin, env, issueIds);
  if (checkout !== undefined) {
    if (typeof checkout !== "string" || !/^[a-zA-Z0-9_][a-zA-Z0-9_.-]*$/.test(checkout)) {
      throw new Error("Invalid checkout name");
    }
    const work = directory(CHECKOUTS_DIR || join(HOME, "agent-checkouts"), "checkout parent");
    const copy = directory(join(work, checkout), "checkout");
    // checkout ls can snapshot the tree or attach a lazy mount. Use the
    // agent's record-only resolver, which checks the name and exact copy path.
    const report = read(bin, "code-agent", ["project", "--dir", copy], env).split("\n");
    if (
      copy === source ||
      report[0] !== "Folder  " + JSON.stringify(copy) ||
      !report.includes("Checkout source  " + JSON.stringify(source))
    ) {
      throw new Error("Checkout does not belong to the selected project");
    }
    roots.push(copy);
    pages.push({
      route: "/checkout",
      title: "OVNFS · " + checkout,
      markdown:
        "# OVNFS checkout\n\nManaged workspace `" +
        checkout +
        "`\n\n" +
        "The checkout record points to this project. Flywheel pages use the source ledger.\n" +
        review(report),
    });
  }
  if (watch !== undefined) {
    if (
      typeof watch !== "string" ||
      !/^\w[\w.-]*\/[\w.-]+$/.test(watch) ||
      /\/\.{1,2}$/.test(watch)
    ) {
      throw new Error("Invalid watched repository");
    }
    // issues creates missing home directories even on inspection. Require an
    // already initialized watch and never call setup or subscribe.
    const home = directory(env.ISSUES_HOME, "RoboOMP");
    for (const child of ["events", "threads", "drafts", "logs", "index", "deliveries"]) {
      directory(join(home, child), "RoboOMP state");
    }
    if (!lstatSync(join(home, "config.json")).isFile()) throw new Error("Invalid RoboOMP settings");
    const report = read(bin, "issues", ["project", watch], env).split("\n");
    if (
      report[0] !== "Folder  " + JSON.stringify(source) ||
      !report.some((line) => line.startsWith("Isolated job   "))
    ) {
      throw new Error("Watched repository does not match the selected project");
    }
    pages.push({
      route: "/roboomp",
      title: "RoboOMP · " + watch,
      markdown:
        "# RoboOMP\n\nWatched repository `" +
        watch +
        "`\n\n" +
        "The watched clone matches this project. Inspection ran with extensions, tools and MCP disabled.\n" +
        review(report),
    });
  }
  return { pages, roots };
}
