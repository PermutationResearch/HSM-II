// Offline, diff-only PR review. Never execute the files being inspected.
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { appendFileSync, readFileSync } from "node:fs";
import { createInterface } from "node:readline";

const generated =
  /(^|\/)(?:target|node_modules|\.next|\.hsm|vendor|third_party|docs-site\/\.vitepress\/dist)(\/|$)/;
const archive = /^(?:claudedocs|tasks\/session-integration-recovery-[^/]+)\//;
const testFile = /(?:^|\/)(?:tests?|fixtures?|__tests__)\/|\.(?:spec|test)\.|_tests?\.rs$/;
const code = /\.(?:rs|[cm]?[jt]sx?|py|sh|bash|go|swift)$/i;
const workflow = /^\.github\/workflows\/[^/]+\.ya?ml$/;
const guard =
  /\b(?:require_(?:governed_principal(?:_revalidation)?|human_approval_principal|company_agent_principal)(?:_tx)?|admit_company_mutation_guard|revalidate_mutation_admission_tx|task_mutation_guard_tx|authorize_\w*mutation\w*)\s*\(/;
const credential =
  /-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----|\b(?:gh[pousr]_[a-zA-Z0-9]{36}|github_pat_[a-zA-Z0-9_]{82}|sk-(?:proj-|ant-)?[a-zA-Z0-9_-]{32,})\b/g;

const checks = [
  {
    id: "tls-verification",
    pattern:
      /\b(?:danger_accept_invalid_(?:certs|hostnames)\s*\(\s*true|rejectUnauthorized\s*:\s*false|verify\s*=\s*False|InsecureSkipVerify\s*:\s*true|NODE_TLS_REJECT_UNAUTHORIZED\s*=\s*['"]?0)\b/,
    advice: "Verify the server identity. Configure a trusted CA for private services.",
  },
  {
    id: "dynamic-sql",
    // Only interpolating strings can turn braces into SQL values. A chained
    // .map() returning an object after a bound query is common in the console.
    pattern:
      /(?:(?:format!\s*\(\s*r?#*|\bf)["']|`)\s*(?:SELECT|INSERT|UPDATE|DELETE|ALTER|DROP)\b[^;`]*\{[^}]*\}|(["'])\s*(?:SELECT|INSERT|UPDATE|DELETE|ALTER|DROP)\b(?:(?!\1).)*\1\s*\+/i,
    advice: "Bind SQL values as parameters and allowlist dynamic identifiers.",
  },
  {
    id: "shell-command",
    pattern:
      /\bshell\s*[:=]\s*(?:true|True)\b|\b(?:exec|execSync)\s*\(\s*`.*\$\{|\b(?:os\.system|child_process\.exec)\s*\(/,
    advice: "Pass arguments directly to the executable and keep untrusted data out of the shell.",
  },
  {
    id: "dynamic-code",
    pattern: /\b(?:eval|new\s+Function)\s*\(/,
    advice: "Use a data parser or an allowlist instead of executing strings.",
  },
  {
    id: "raw-html",
    pattern: /\.innerHTML\s*=(?!=)|\bdangerouslySetInnerHTML\s*=(?!=)|\.insertAdjacentHTML\s*\(/,
    advice: "Prefer textContent or sanitize untrusted HTML before rendering.",
  },
];

// A selector can choose a literal filter without contributing SQL bytes.
// Strip only complete, fixed alternatives, then check the rest of the line.
const selector = /[a-zA-Z_$][\w$]*(?:\s*===\s*(?:true|false|'all'))?/;
const filter = /(?:''|'(?:WHERE|AND) \w+(?:=\?| IS (?:NOT )?NULL)'|"WHERE \w+='\w+'")/;
const literalFilter = new RegExp(
  "\\$\\{\\s*(?:" +
    selector.source +
    "\\s*\\?\\s*" +
    filter.source +
    "\\s*:\\s*)+" +
    filter.source +
    "\\s*\\}",
  "g",
);

function sqlInput(file, text) {
  if (!/\.[cm]?[jt]sx?$/.test(file) || !text.includes(".prepare(")) return text;
  return text.replace(/\.prepare\(\s*`SELECT [^`]*`\s*\)/gi, (query) => {
    const stripped = query.replace(literalFilter, "");
    return stripped.includes("${") ? query : stripped;
  });
}

function pathFromHeader(header) {
  // Git quotes special names and appends a tab to paths containing spaces.
  const value = header.slice(4).replace(/\t$/, "");
  if (value === "/dev/null") return null;
  const path = value.startsWith('"') ? JSON.parse(value) : value;
  return path.slice(2);
}

// A review is evidence about specific Git objects. Never read a candidate's
// source from the working tree or reuse a decision based on line text alone.
function applyEvidence(findings, base, head, reviewed) {
  const evidence = JSON.parse(
    readFileSync(new URL("./security-review-evidence.json", import.meta.url), "utf8"),
  );
  const mergeBase = execFileSync("git", ["merge-base", base, head], { encoding: "utf8" }).trim();
  const paths = new Set(
    evidence.flatMap((e) => [e.file, ...(e.requires ?? []).map((dep) => dep.path)]),
  );
  const specs = [mergeBase, head].flatMap((ref) => Array.from(paths, (file) => ref + ":" + file));
  const objects = execFileSync("git", ["cat-file", "--batch-check=%(objectname)"], {
    input: specs.join("\n") + "\n",
    encoding: "utf8",
  })
    .trimEnd()
    .split("\n");
  const ids = new Map(specs.map((spec, i) => [spec, objects[i]]));
  const matches = (ref, file, hash) =>
    /^[a-f0-9]{40}$/.test(hash) && ids.get(ref + ":" + file) === hash;

  const valid = new Map();
  for (const entry of evidence) {
    const { file, blob, before, requires = [], reason } = entry;
    if (!reason?.trim()) continue;
    const intact = (ref) =>
      matches(ref, file, blob) && requires.every(({ path, oid }) => matches(ref, path, oid));
    if (!intact(head)) {
      // A change to a caller or a value's origin can leave the reviewed line
      // outside the patch. Ask for a fresh review on that transition only.
      if (
        intact(mergeBase) &&
        /^[a-f0-9]{40}$/.test(ids.get(head + ":" + file)) &&
        !findings.some((f) => f.file === file && entry.lines[f.id]?.includes(f.line))
      ) {
        findings.push({
          file,
          line: Object.values(entry.lines)[0][0],
          level: "warning",
          id: "review-context",
          advice: "Recheck the previous finding. Its source or a reviewed dependency changed.",
        });
      }
      continue;
    }
    if (before && !matches(mergeBase, file, before)) continue;
    valid.set(file, entry);
  }
  return findings.filter((finding) => {
    const entry = valid.get(finding.file);
    if (finding.level !== "warning" || !entry?.lines[finding.id]?.includes(finding.line))
      return true;
    if (finding.id === "removed-guard" && (!entry.before || !entry.requires?.length)) return true;
    reviewed.push({ ...finding, reason: entry.reason });
    return false;
  });
}

async function scan(base, head) {
  if (!base || !head || base.startsWith("-") || head.startsWith("-")) {
    throw new Error("Expected a base and head revision");
  }
  const git = spawn(
    "git",
    [
      "-c",
      "core.quotePath=false",
      "diff",
      "--no-color",
      "--no-ext-diff",
      "--no-textconv",
      "--find-renames",
      "--unified=0",
      "--src-prefix=a/",
      "--dst-prefix=b/",
      base + "..." + head,
      "--",
    ],
    { stdio: ["ignore", "pipe", "ignore"] },
  );
  const finished = once(git, "close");
  const findings = [],
    reviewed = [];
  let file,
    line,
    inHunk = false,
    removedGuard;
  let added = 0;
  function report(id, advice, level = "warning") {
    findings.push({ file, line: Math.max(1, line), id, advice, level });
  }
  function finishHunk() {
    if (removedGuard) {
      findings.push({
        ...removedGuard,
        id: "removed-guard",
        level: "warning",
        advice:
          "Confirm the replacement authorization check runs before the write. Run the mutation auth inventory.",
      });
      removedGuard = null;
    }
  }

  for await (const row of createInterface({ input: git.stdout, crlfDelay: Infinity })) {
    if (row.startsWith("diff --git ")) {
      finishHunk();
      file = null;
      inHunk = false;
    } else if (!inHunk && row.startsWith("+++ ")) {
      file = pathFromHeader(row);
      if (generated.test(file)) file = null;
    } else if (file && row.startsWith("@@ ")) {
      finishHunk();
      const hunk = /^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(row);
      line = Number(hunk[1]);
      inHunk = true;
    } else if (file && inHunk) {
      const text = row.slice(1);
      if (row[0] === "-") {
        if (file.startsWith("src/company_os/") && file.endsWith(".rs") && guard.test(text)) {
          removedGuard = { file, line: Math.max(1, line) };
        }
        continue;
      }
      if (row[0] !== "+") continue;
      added++;
      const tokens = text.match(credential);
      if (tokens) {
        const example =
          (testFile.test(file) || archive.test(file)) &&
          tokens.every(
            (token) => /example/i.test(token) || (/123456/.test(token) && /abcdef/i.test(token)),
          );
        report(
          "credential",
          "Remove the credential and rotate it if real. Use a secret store.",
          example ? "warning" : "error",
        );
      }
      if (workflow.test(file) && /^\s*(?:on:\s*\[?\s*)?pull_request_target\b/.test(text)) {
        report("privileged-pr", "Prefer pull_request. Keep PR code out of privileged workflows.");
      }
      if (
        code.test(file) &&
        !archive.test(file) &&
        !testFile.test(file) &&
        !/^\s*(?:\/\/|#|\/\*)/.test(text)
      ) {
        if (removedGuard && guard.test(text)) removedGuard = null;
        for (const { id, pattern, advice } of checks) {
          if (!pattern.test(text)) {
            if (id === "raw-html" && /\bdangerouslySetInnerHTML\s*==/.test(text)) {
              reviewed.push({
                file,
                line,
                id,
                reason: "This expression compares the React property.",
              });
            }
            continue;
          }
          if (id === "dynamic-sql" && !pattern.test(sqlInput(file, text))) {
            reviewed.push({ file, line, id, reason: "Only fixed SQL filters are selected." });
            continue;
          }
          report(id, advice);
        }
      }
      line++;
    }
  }
  finishHunk();
  const [status] = await finished;
  if (status !== 0) throw new Error("Cannot compare revisions");
  return { findings: applyEvidence(findings, base, head, reviewed), added, reviewed };
}

function render({ findings, added, reviewed }, explain) {
  const errors = findings.filter((item) => item.level === "error").length;
  const warnings = findings.length - errors;
  const totals = errors + " errors, " + warnings + " warnings across " + added + " added lines.";
  const summary = ["### HSM security review", "", totals, ""];
  console.log(totals);
  if (reviewed.length) {
    const note =
      reviewed.length +
      (reviewed.length === 1 ? " match" : " matches") +
      " covered by syntax checks or verified reviews.";
    console.log(note);
    summary.push(note, "");
    if (explain) {
      for (const { file, line, id, reason } of reviewed) {
        console.log(
          "reviewed " +
            file.replace(/[\x00-\x1f\x7f]/g, "?") +
            ":" +
            line +
            " [" +
            id +
            "] " +
            reason,
        );
      }
    }
  }
  findings.sort((a, b) => a.level.localeCompare(b.level));
  for (const [index, { file, line, level, id, advice }] of findings.entries()) {
    const path = file.replace(/[\x00-\x1f\x7f]/g, "?");
    if (process.env.GITHUB_ACTIONS === "true") {
      const escaped = path.replaceAll("%", "%25").replaceAll(",", "%2C").replaceAll(":", "%3A");
      console.log(
        "::" + level + " file=" + escaped + ",line=" + line + ",title=" + id + "::" + advice,
      );
    } else {
      console.log(level + " " + path + ":" + line + " [" + id + "] " + advice);
    }
    if (index < 20) {
      const location = path.replaceAll("`", "'").slice(0, 250) + ":" + line;
      summary.push("- **" + level + " · " + id + "** `" + location + "` — " + advice);
    }
  }
  if (findings.length > 20) summary.push("", "See the check log for all findings.");
  const body = summary.join("\n");
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, body);
  if (process.env.GITHUB_OUTPUT) {
    appendFileSync(
      process.env.GITHUB_OUTPUT,
      "report=" + JSON.stringify(body) + "\ncount=" + findings.length + "\n",
    );
  }
  return errors ? 1 : 0;
}

try {
  const args = process.argv.slice(2);
  const [base, head = "HEAD"] = args.filter((arg) => arg !== "--show-reviewed");
  process.exitCode = render(await scan(base, head), args.includes("--show-reviewed"));
} catch {
  console.error(
    "Security review failed to read the diff or write its report. Check the revisions, Git history and review evidence.",
  );
  process.exitCode = 2;
}
