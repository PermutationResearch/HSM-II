#!/usr/bin/env node

import { existsSync, readFileSync, readdirSync } from "node:fs";
import { basename, dirname, join, relative, resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
// The inventory must walk the SERVED application, not one subtree of it.
//
// hsm-cjq0: this was `src/company_os` alone, but hsm_console serves
// `console_router` (src/console/mod.rs), which registers its own POST routes
// before merging the Company OS router. Those routes could never appear here in
// any status — not guarded, not an exception, not review_required — so
// "the inventory has no unexplained mutation route" was a statement about the
// subtree this constant happened to name. Any new mutation root must be added
// here or it is invisible to every gate below.
const sourceRoots = [join(root, "src/company_os"), join(root, "src/console")];

// The runtime's FIRST gate is `is_company_mutation` (src/company_os/http_ops.rs), not
// the bypass list further down. A path outside `/api/company/` (and not the runtime
// chat path) never reaches `admit_company_mutation_guard` at all, so counting it as
// "holds the central guard across its handler" would be false in both directions.
// Such routes are guarded by the transport bearer instead and must carry their own
// classification — which is what makes them visible here rather than invisible, as
// every `/api/console/*` route was before this scan root was widened.
const COMPANY_RUNTIME_CHAT_PATH = "/api/company/companies/:company_id/runtime/v1/chat/completions";
const reachesCentralAdmission = (path) =>
  path.startsWith("/api/company/") || path === COMPANY_RUNTIME_CHAT_PATH;

// A shared runtime scope rule names a COMPANY scope, so demanding one from a route
// that never reaches company admission would force a meaningless label. Such a route
// is exempt from the scope rule ONLY when it is explicitly classified — being outside
// `/api/company/` must never become a way to escape the requirement, or registering a
// route under any other prefix would silently bypass this gate entirely.
const scopeExempt = (row) => !reachesCentralAdmission(row.path) && Boolean(row.classification);

// Phrases by which a guard_release argument asserts the route makes no durable write.
// The assertion is what gets verified below — an argument resting on something else
// (an advisory lock ordering the writes it does make, say) is not caught by this and
// should not be: the check tests the claim actually made, not a blanket rule.
const WRITE_FREE_CLAIM =
  /commits nothing|writes nothing durable|performs no (?:database )?mutation|no durable write/i;
const classificationPath = join(root, "config/company-os-mutation-auth-classifications.json");
const apiContractSource = readFileSync(join(root, "crates/company-os-api/src/http.rs"), "utf8");
const routeConstants = new Map(
  [...apiContractSource.matchAll(/pub\s+const\s+([A-Za-z0-9_]+)\s*:\s*&str\s*=\s*"([^"]+)"/gs)].map(
    (match) => [match[1], match[2]],
  ),
);

function rustFiles(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return rustFiles(path);
    return entry.isFile() && entry.name.endsWith(".rs") ? [path] : [];
  });
}

function isTestOnlyRustFile(file) {
  const path = relative(root, file).replaceAll("\\\\", "/");
  const name = path.split("/").at(-1);
  return path.includes("/tests/") || name === "tests.rs" || name.endsWith("_tests.rs");
}

function balancedSlice(source, start, open = "(", close = ")") {
  let depth = 0;
  let string = false;
  let escaped = false;
  for (let i = start; i < source.length; i += 1) {
    const char = source[i];
    if (string) {
      if (escaped) escaped = false;
      else if (char === "\\") escaped = true;
      else if (char === '"') string = false;
      continue;
    }
    if (char === '"') {
      string = true;
      continue;
    }
    // A Rust char literal can CONTAIN a double quote — `trim_matches('"')`. Read as ordinary
    // text that quote opens a string which never closes, every brace after it is miscounted,
    // and the function body comes back EMPTY. That is not a visible failure: an empty body
    // satisfies no evidence check, so the gate reported `post_command` as taking neither the
    // authority lock nor its revalidation while the source plainly does both. Skip whole char
    // literals. A lone `'` is a lifetime (`&'a str`), so only the two unambiguous char-literal
    // shapes are consumed and everything else falls through untouched.
    if (char === "'") {
      if (source[i + 1] === "\\") {
        let end = i + 2;
        while (end < source.length && source[end] !== "'") end += 1;
        // `'\''`: the quote the scan stopped on is the ESCAPED one, not the terminator.
        if (end === i + 2 && source[end] === "'") end += 1;
        i = end;
      } else if (source[i + 2] === "'") {
        i += 2;
      }
      continue;
    }
    if (char === open) depth += 1;
    else if (char === close) {
      depth -= 1;
      if (depth === 0) return source.slice(start, i + 1);
    }
  }
  return "";
}

function productionSource(source) {
  const testModule =
    /#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+[A-Za-z0-9_]+\s*\{/g;
  const ranges = [];
  for (const match of source.matchAll(testModule)) {
    const bodyStart = source.indexOf("{", match.index);
    const body = balancedSlice(source, bodyStart, "{", "}");
    if (body) ranges.push([match.index, bodyStart + body.length]);
  }
  if (ranges.length === 0) return source;
  let cursor = 0;
  let output = "";
  for (const [start, end] of ranges) {
    output += source.slice(cursor, start);
    output += "\n".repeat((source.slice(start, end).match(/\n/g) ?? []).length);
    cursor = end;
  }
  return output + source.slice(cursor);
}

function functions(source, includeSync = false) {
  const out = new Map();
  // The optional `<...>` admits generic/lifetime parameters between the name and the
  // parameter list (`async fn f<'a>(...)`); `[^(]` keeps the match from running past
  // the `(` that `balancedSlice` below is anchored on.
  const pattern = includeSync
    ? /(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z0-9_]+)\s*(?:<[^(]*>)?\s*\(/g
    : /(?:pub(?:\([^)]*\))?\s+)?async\s+fn\s+([A-Za-z0-9_]+)\s*(?:<[^(]*>)?\s*\(/g;
  for (const match of source.matchAll(pattern)) {
    // The match ends on the parameter list's own `(`. Searching from `match.index` instead finds
    // the `(` in a `pub(crate)` qualifier, which silently parsed every `pub(crate) async fn` with
    // `(crate)` as its parameters — so signature checks against those helpers never matched.
    const params = balancedSlice(source, match.index + match[0].length - 1);
    const bodyStart = source.indexOf("{", match.index + match[0].length);
    if (bodyStart < 0) continue;
    const body = balancedSlice(source, bodyStart, "{", "}");
    out.set(match[1], { params, body });
  }
  return out;
}

const directGuardPatterns = [
  /resolve_(?:admin_)?principal(?:_read_only)?_tx\s*\(/,
  // `require_governed_principal_revalidation_tx` is the mutating-path sibling of
  // `require_governed_principal_tx`: same `_inner_tx`, but it keeps the delegation
  // row lock and skips the second authority stamp. It is what
  // `revalidate_mutation_admission_tx` reaches for a governed principal, so a
  // global control-plane handler revalidating through the canonical helper is
  // principal-guarded by it. Verified by body in REVALIDATION_EQUIVALENTS below.
  /require_governed_principal(?:_revalidation)?(?:_tx)?\s*\(/,
  /require_company_agent_principal_tx\s*\(/,
  /task_mutation_guard_tx\s*\(/,
  /scenario_governance_tx\s*\(/,
  /authorize_[A-Za-z0-9_]*mutation[A-Za-z0-9_]*\s*\(/,
  /company_resolve_[A-Za-z0-9_]*_company_for_token\s*\(/,
  /\.require_company\s*\(/,
];

const allowedClassifications = new Set([
  "global_control_plane",
  "read_only_operation",
  // A temporarily exposed command whose only admitted outcome is a typed
  // refusal. It may use a transaction for authority/idempotency checks, but
  // must roll that transaction back before recording separate refusal evidence.
  "refusal_only_operation",
  "specialized_auth",
  "transport_bootstrap",
  // A POST whose effect is external — a model call, a broker request, a subprocess, a read of an
  // operator-supplied database — and which performs no database mutation at all. Handler-owned
  // admission cannot apply because there is no DML for a transaction to make atomic. The check
  // below fails closed the moment such a route starts writing.
  "external_effect_no_db_mutation",
]);
const classificationDocument = existsSync(classificationPath)
  ? JSON.parse(readFileSync(classificationPath, "utf8"))
  : { routes: [] };
const classifications = new Map();
const classificationErrors = [];
for (const entry of classificationDocument.routes ?? []) {
  const key = `${entry.method} ${entry.path} ${entry.handler}`;
  if (classifications.has(key)) classificationErrors.push(`duplicate classification: ${key}`);
  if (!allowedClassifications.has(entry.classification)) {
    classificationErrors.push(`unsupported classification for ${key}: ${entry.classification}`);
  }
  if (typeof entry.reason !== "string" || entry.reason.trim().length < 20) {
    classificationErrors.push(`classification reason is missing or too short: ${key}`);
  }
  if (!Array.isArray(entry.evidence) || entry.evidence.length === 0) {
    classificationErrors.push(`classification has no source evidence: ${key}`);
  }
  classifications.set(key, entry);
}

// Strip `#[cfg(test)]` modules before asserting security evidence: a required production check
// must not be satisfiable by a string that only appears in test code.
const consoleSource = productionSource(readFileSync(join(root, "src/console/mod.rs"), "utf8"));
const admissionSource = productionSource(
  readFileSync(join(root, "src/company_os/http_ops.rs"), "utf8"),
);
const governanceSource = readFileSync(
  join(root, "src/company_os/work_package_governance.rs"),
  "utf8",
);
const scopeConstants = new Map(
  [
    ...governanceSource.matchAll(/pub\s+const\s+(SCOPE_[A-Z0-9_]+)\s*:\s*&str\s*=\s*"([^"]+)"/g),
  ].map((match) => [match[1], match[2]]),
);
const mutationScopeRules = [
  ...admissionSource.matchAll(
    // The trailing `,?` is not cosmetic: rustfmt appends a trailing comma whenever the call
    // wraps across lines, and without it those rules were invisible here. Two were — the
    // inventory reported `delegation-expiry-warning-windows` as having NO scope rule while
    // the runtime had one, and read `resilience/provider-observations` as SCOPE_VALIDATION
    // through the `/intelligence/` fallback when the runtime scopes it SCOPE_TASKS. A rule
    // this parser cannot see is a rule the gate silently models wrong.
    /MutationScopeRule::(exact|prefix|contains|template)\(\s*(?:"([^"]+)"|company_os_api::http::([A-Z0-9_]+))\s*,\s*(SCOPE_[A-Z0-9_]+)\s*,?\s*\)/g,
  ),
].map((match) => ({
  kind: match[1],
  pattern: match[2] ?? routeConstants.get(match[3]),
  scope: scopeConstants.get(match[4]),
}));
mutationScopeRules.push({
  kind: "company_root",
  pattern: "/api/company/companies/",
  scope: scopeConstants.get("SCOPE_ANY"),
});
if (
  mutationScopeRules.length < 10 ||
  mutationScopeRules.some((rule) => !rule.pattern || !rule.scope)
) {
  classificationErrors.push("shared runtime mutation-scope policy could not be parsed completely");
}
function routeScope(path) {
  const rule = mutationScopeRules.find((candidate) => {
    if (candidate.kind === "exact") return path === candidate.pattern;
    if (candidate.kind === "prefix") return path.startsWith(candidate.pattern);
    if (candidate.kind === "template") {
      const want = candidate.pattern.split("/").filter(Boolean);
      const got = path.split("/").filter(Boolean);
      return (
        want.length === got.length &&
        want.every((segment, index) =>
          segment === "*" ? got[index].length > 0 : segment === got[index],
        )
      );
    }
    if (candidate.kind === "company_root") {
      const suffix = path.startsWith(candidate.pattern) ? path.slice(candidate.pattern.length) : "";
      return suffix.length > 0 && !suffix.includes("/");
    }
    return path.includes(candidate.pattern);
  });
  return { scope: rule?.scope ?? "*", matched: Boolean(rule) };
}
const admissionFunctions = functions(admissionSource);
const admissionMiddleware = admissionFunctions.get("require_company_mutation_admission");
const admissionPreflight = admissionFunctions.get("admit_company_mutation_guard");
// Each entry pins a security property of central admission that must not silently regress.
// Report the exact missing string: an undiagnosable gate is one a future change simply deletes.
const centralAdmissionRequirements = [
  ["src/console/mod.rs", consoleSource, "from_fn_with_state("],
  ["src/console/mod.rs", consoleSource, "require_company_mutation_admission"],
  ["src/company_os/http_ops.rs", admissionSource, "verify_principal_token_read_only_tx"],
  ["src/company_os/http_ops.rs", admissionSource, "governance_context_preflight_tx"],
  ["src/company_os/http_ops.rs", admissionSource, "explicit_company_id(path)"],
  ["src/company_os/http_ops.rs", admissionSource, "delegation_enforced_tx"],
  // Tenant authority must never reach a global route, delegated or not. A wildcard route is
  // admissible only through a separately registered platform principal, with one exception:
  // an owner or admin may DELETE (erase) their own company root. PATCH of that root can
  // repoint `hsmii_home`, so the exception is pinned to DELETE of the caller's own company.
  ["src/company_os/http_ops.rs", admissionSource, "verified_platform_principal(headers)"],
  [
    "src/company_os/http_ops.rs",
    admissionSource,
    "configured platform authority required for global mutation",
  ],
  [
    "src/company_os/http_ops.rs",
    admissionSource,
    "*method != Method::DELETE || company_root_resource_id(path) != Some(company_id)",
  ],
  [
    "src/company_os/http_ops.rs",
    admissionSource,
    "pg_advisory_xact_lock(hashtextextended($1::text, 7046029254386353131))",
  ],
  ["src/company_os/http_ops.rs", admissionSource, "pg_advisory_xact_lock(-7046029254386353131)"],
];
const missingCentralAdmissionEvidence = centralAdmissionRequirements
  .filter(([, source, evidence]) => !source.includes(evidence))
  .map(([file, , evidence]) => `${file}: ${JSON.stringify(evidence)}`);
const centralAdmissionEvidence = missingCentralAdmissionEvidence.length === 0;
for (const missing of missingCentralAdmissionEvidence) {
  classificationErrors.push(`central mutation admission evidence is missing in ${missing}`);
}
const transportIndex = admissionMiddleware?.body.indexOf("require_company_api_transport") ?? -1;
const runCapabilityIndex =
  admissionMiddleware?.body.indexOf("run_capability_transport_authorized") ?? -1;
const runCapabilityHandlerIndex =
  admissionMiddleware?.body.indexOf("return Ok(next.run(request).await)", runCapabilityIndex) ?? -1;
const guardIndex = admissionMiddleware?.body.indexOf("admit_company_mutation_guard") ?? -1;
const handlerIndex = admissionMiddleware?.body.lastIndexOf("next.run(request).await") ?? -1;
const guardCommitIndex = admissionMiddleware?.body.lastIndexOf(".commit()") ?? -1;
if (
  !admissionMiddleware ||
  transportIndex < 0 ||
  runCapabilityIndex < 0 ||
  runCapabilityHandlerIndex < 0 ||
  guardIndex < 0 ||
  handlerIndex < 0 ||
  guardCommitIndex < 0 ||
  !(
    transportIndex < runCapabilityIndex &&
    runCapabilityIndex < runCapabilityHandlerIndex &&
    runCapabilityHandlerIndex < guardIndex &&
    guardIndex < handlerIndex &&
    handlerIndex < guardCommitIndex
  )
) {
  classificationErrors.push(
    "transport bearer authentication does not structurally precede principal admission",
  );
}
if (!admissionPreflight || admissionPreflight.body.includes("mutation_admission_granted")) {
  classificationErrors.push(
    "principal preflight still claims a durable successful mutation admission",
  );
}
for (const [key, entry] of classifications) {
  if (entry.classification === "global_control_plane" && !centralAdmissionEvidence) {
    classificationErrors.push(
      `global control-plane classification lacks central admission: ${key}`,
    );
  }
}

// The inventory describes the served runtime. Separate Rust test modules are reachable from the
// filesystem walk but not from a production build; scanning them can invent mutation routes from
// Axum fixtures (for example `post(move || ...)`, whose closure keyword was previously reported as
// a handler named `move`). Inline `#[cfg(test)]` modules are removed by `productionSource` above.
const sourceFiles = sourceRoots
  .flatMap((dir) => rustFiles(dir))
  .filter((file) => !isTestOnlyRustFile(file));
const sources = new Map(
  sourceFiles.map((file) => [file, productionSource(readFileSync(file, "utf8"))]),
);
const defsByFile = new Map(sourceFiles.map((file) => [file, functions(sources.get(file))]));
const functionRefs = new Map();
const functionEntries = new Map();
for (const [file, defs] of defsByFile) {
  for (const [name, fn] of defs) {
    const key = `${file}::${name}`;
    functionEntries.set(key, { file, name, fn });
    functionRefs.set(name, [...(functionRefs.get(name) ?? []), key]);
  }
}

// Rust child modules have their own namespace. Resolve explicit module paths
// and `use super::*` before considering globally unique function names, so
// same-named handlers cannot lend one another authorization evidence.
const childModules = new Map();
const parentModules = new Map();
const inheritsParent = new Set();
for (const [file, source] of sources) {
  const children = new Map();
  const moduleDir = ["mod.rs", "lib.rs", "main.rs"].includes(basename(file))
    ? dirname(file)
    : file.replace(/\.rs$/, "");
  for (const match of source.matchAll(
    /(?:#\[path\s*=\s*"([^"]+)"\]\s*)?(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;/g,
  )) {
    const candidates = match[1]
      ? [resolve(dirname(file), match[1])]
      : [join(moduleDir, `${match[2]}.rs`), join(moduleDir, match[2], "mod.rs")];
    const child = candidates.find((candidate) => sources.has(candidate));
    if (!child) continue;
    children.set(match[2], child);
    parentModules.set(child, file);
  }
  // Index source syntax only. Resolution still depends on the current traversal's seen set.
  if (/\buse\s+super::\*\s*;/.test(source)) inheritsParent.add(file);
  childModules.set(file, children);
}
// Flatten Rust use trees, including grouped module aliases such as
// `use super::{store::{self, Admission}, helper as local};`. Globs remain
// unresolved; conflicting local bindings stay ambiguous rather than borrowing
// a same-named function from another module.
function useBindings(source) {
  const out = new Map();
  const bind = (segments, alias) => {
    const name = segments.at(-1);
    const local = alias ?? name;
    if (!name || !local || name === "*") return;
    out.set(local, out.has(local) ? null : { path: segments.slice(0, -1), name });
  };
  for (const match of source.matchAll(/\buse\s+([^;]+);/g)) {
    const tokens = match[1].match(/::|[A-Za-z_][A-Za-z0-9_]*|[{},*]/g) ?? [];
    let cursor = 0;
    const tree = (prefix) => {
      const segments = [...prefix];
      while (cursor < tokens.length) {
        const token = tokens[cursor++];
        if (token === "{") {
          while (cursor < tokens.length && tokens[cursor] !== "}") {
            tree(segments);
            if (tokens[cursor] === ",") cursor += 1;
            else if (tokens[cursor] !== "}") return;
          }
          if (tokens[cursor] === "}") cursor += 1;
          return;
        }
        if (token === "*" || token === "}" || token === ",") return;
        segments.push(token);
        if (tokens[cursor] === "::") {
          cursor += 1;
          continue;
        }
        let alias;
        if (tokens[cursor] === "as") {
          cursor += 1;
          alias = tokens[cursor++];
        }
        if (segments.at(-1) === "self") segments.pop();
        bind(segments, alias);
        return;
      }
    };
    tree([]);
  }
  return out;
}

const importedBindings = new Map([...sources].map(([file, source]) => [file, useBindings(source)]));
function resolveFunction(file, expression, seen = new Set()) {
  const parts = expression.split("::");
  const name = parts.pop();
  let target = file;
  const qualified = parts.length > 0;
  if (parts.length && !["self", "super", "crate"].includes(parts[0])) {
    const binding = importedBindings.get(file)?.get(parts[0]);
    if (binding) {
      const key = `${file}::${expression}`;
      if (seen.has(key)) return undefined;
      seen.add(key);
      return resolveFunction(
        file,
        [...binding.path, binding.name, ...parts.slice(1), name].join("::"),
        seen,
      );
    }
  }
  // An absolute path names its module from the crate root, whose file is not
  // scanned; the scanned trees hang off it by name.
  if (parts[0] === "crate") {
    target = join(root, "src", parts[1] ?? "", "mod.rs");
    if (!sources.has(target)) return undefined;
    parts.splice(0, 2);
  }
  for (const part of parts) {
    target =
      part === "self"
        ? target
        : part === "super"
          ? parentModules.get(target)
          : childModules.get(target)?.get(part);
    if (!target) return undefined;
  }
  const localKey = `${target}::${name}`;
  if (functionEntries.has(localKey)) return functionEntries.get(localKey);
  if (seen.has(target)) return undefined;
  seen.add(target);
  // Compatibility facades and grouped imports retain the original module.
  const imported = importedBindings.get(target)?.get(name);
  if (imported) {
    const resolved = resolveFunction(
      target,
      [...imported.path, imported.name].join("::"),
      new Set(seen),
    );
    if (resolved) return resolved;
  }
  if (inheritsParent.has(target)) {
    const parent = parentModules.get(target);
    if (parent) {
      const inherited = resolveFunction(parent, name, seen);
      if (inherited) return inherited;
    }
  }
  if (qualified) return undefined;
  const candidates = functionRefs.get(name) ?? [];
  return candidates.length === 1 ? functionEntries.get(candidates[0]) : undefined;
}

// Bodies of the functions a given body calls, resolved one level deep and ACROSS
// files. The handler-owned binding check follows scoped module delegates, while
// a claim about what a route WRITES also has to follow the call, because
// a helper in another module is exactly where the rewind-restore write was (tbh.1.2.3).
// Callee names are extracted from the body first and then looked up, so this stays
// proportional to the calls made rather than to the size of the function index.
// Method calls such as tx.rollback() must never resolve to an unrelated
// free route handler named rollback and borrow that handler's authority lock.
const freeCallsByBody = new Map();
const rawString = /(?:br|r)(#*)"/y;
function maskRustTrivia(body) {
  const masked = body.split("");
  const blank = (start, end) => {
    for (let i = start; i < end; i += 1) if (masked[i] !== "\n") masked[i] = " ";
  };
  for (let i = 0; i < body.length; i += 1) {
    if (body.startsWith("//", i)) {
      const end = body.indexOf("\n", i);
      const stop = end < 0 ? body.length : end;
      blank(i, stop);
      i = stop - 1;
    } else if (body.startsWith("/*", i)) {
      let depth = 1,
        end = i + 2;
      while (end < body.length && depth > 0) {
        if (body.startsWith("/*", end)) {
          depth += 1;
          end += 2;
        } else if (body.startsWith("*/", end)) {
          depth -= 1;
          end += 2;
        } else end += 1;
      }
      blank(i, end);
      i = end - 1;
    } else {
      rawString.lastIndex = i;
      const raw = body[i] === "r" || body[i] === "b" ? rawString.exec(body) : null;
      if (raw) {
        const close = body.indexOf(`"${raw[1]}`, i + raw[0].length);
        const end = close < 0 ? body.length : close + 1 + raw[1].length;
        blank(i, end);
        i = end - 1;
      } else if (body[i] === '"') {
        let end = i + 1;
        while (end < body.length) {
          if (body[end] === "\\") end += 2;
          else if (body[end++] === '"') break;
        }
        blank(i, end);
        i = end - 1;
      } else if (body[i] === "'" && (body[i + 1] === "\\" || body[i + 2] === "'")) {
        let end = i + 1;
        while (end < body.length) {
          if (body[end] === "\\") end += 2;
          else if (body[end++] === "'") break;
        }
        blank(i, end);
        i = end - 1;
      }
    }
  }
  return masked.join("");
}
const freeFunctionCalls = (body) => {
  if (freeCallsByBody.has(body)) return freeCallsByBody.get(body);
  const code = maskRustTrivia(body);
  const calls = [];
  for (const match of code.matchAll(/\b([a-z_][A-Za-z0-9_]*(?:::[A-Za-z_][A-Za-z0-9_]*)*)\s*\(/g)) {
    let prefix = match.index - 1;
    while (prefix >= 0 && /\s/.test(code[prefix])) prefix -= 1;
    if (prefix >= 0 && code[prefix] === ".") continue;
    calls.push({ expression: match[1], name: match[1].split("::").at(-1) });
  }
  freeCallsByBody.set(body, calls);
  return calls;
};
const hasAuthorityLock = (body) =>
  freeFunctionCalls(body).some((call) => call.name === "lock_mutation_authority_tx");

const calledHelperBodies = (body, selfName) => {
  const bodies = [];
  const seen = new Set([selfName]);
  for (const { name } of freeFunctionCalls(body)) {
    if (seen.has(name)) continue;
    seen.add(name);
    for (const key of functionRefs.get(name) ?? []) {
      const entry = functionEntries.get(key);
      if (entry) bodies.push(entry.fn.body);
    }
  }
  return bodies;
};
const callNamesByBody = new Map();
const callNames = (body) => {
  if (!callNamesByBody.has(body)) {
    callNamesByBody.set(body, new Set(freeFunctionCalls(body).map((call) => call.name)));
  }
  return callNamesByBody.get(body);
};
const guardedFunctions = new Set(
  [...functionEntries]
    .filter(([, entry]) => directGuardPatterns.some((pattern) => pattern.test(entry.fn.body)))
    .map(([key]) => key),
);
let guardChanged = true;
while (guardChanged) {
  guardChanged = false;
  for (const [key, entry] of functionEntries) {
    if (guardedFunctions.has(key)) continue;
    for (const call of freeFunctionCalls(entry.fn.body)) {
      const target = resolveFunction(entry.file, call.expression);
      if (!target) continue;
      if (guardedFunctions.has(`${target.file}::${target.name}`)) {
        guardedFunctions.add(key);
        guardChanged = true;
        break;
      }
    }
  }
}

const rows = [];
for (const file of sourceFiles) {
  const source = sources.get(file);
  const defs = defsByFile.get(file);
  const localRouteBindings = new Map(
    [
      ...source.matchAll(
        /\b(?:let\s+|const\s+)([A-Za-z0-9_]+)\s*(?::\s*&str\s*)?=\s*"([^"]+)"\s*;/g,
      ),
    ].map((match) => [match[1], match[2]]),
  );
  // Resolve `let x = format!("{base}/suffix");` chains so a route composed by interpolation is
  // still classified. Without this a route escapes scope matching entirely by being built, not
  // written, which is a blind spot an attacker-shaped change could hide behind.
  for (let pass = 0; pass < 8; pass += 1) {
    let resolved = false;
    for (const match of source.matchAll(
      /\blet\s+([A-Za-z0-9_]+)\s*=\s*format!\(\s*"\{([A-Za-z0-9_]+)\}([^"]*)"\s*\)\s*;/g,
    )) {
      const [, name, base, suffix] = match;
      if (localRouteBindings.has(name) || !localRouteBindings.has(base)) continue;
      localRouteBindings.set(name, `${localRouteBindings.get(base)}${suffix}`);
      resolved = true;
    }
    if (!resolved) break;
  }

  let cursor = 0;
  while ((cursor = source.indexOf(".route(", cursor)) >= 0) {
    const open = source.indexOf("(", cursor);
    const route = balancedSlice(source, open);
    if (!route) break;
    const routeHead = route.match(/^\(\s*&?(?:"([^"]+)"|([A-Za-z0-9_:]+))/);
    const formattedRouteHead = route.match(/^\(\s*&format!\(\s*"\{([A-Za-z0-9_]+)\}([^"]*)"\s*\)/);
    const path =
      routeHead?.[1] ??
      routeConstants.get(routeHead?.[2]?.split("::").at(-1)) ??
      localRouteBindings.get(routeHead?.[2]) ??
      (formattedRouteHead
        ? `${localRouteBindings.get(formattedRouteHead[1]) ?? ""}${formattedRouteHead[2]}`
        : undefined) ??
      "(dynamic route)";
    const mutations = [
      ...route.matchAll(
        /(?:^|[.(,])\s*(?:(?:[A-Za-z0-9_]+)::)*(post|put|patch|delete)\s*\(\s*([A-Za-z0-9_:]+)/g,
      ),
    ];
    for (const match of mutations) {
      const handler = match[2].split("::").at(-1);
      const handlerEntry = resolveFunction(file, match[2]);
      const handlerKey = handlerEntry ? `${handlerEntry.file}::${handler}` : undefined;
      const fn = handlerEntry?.fn;
      const tenantBinding = Boolean(
        fn && /VerifiedMutationAdmission/.test(fn.params) && /\.require_company\s*\(/.test(fn.body),
      );
      const centralPreflight =
        centralAdmissionEvidence && (path.includes(":company_id") || tenantBinding);
      const callerIdentityClaim = Boolean(
        fn && /\bbody\.(?:actor|created_by|agent_name)\b/.test(fn.body),
      );
      const scopePolicy = routeScope(path);
      rows.push({
        file: relative(root, file),
        method: match[1].toUpperCase(),
        path,
        handler,
        handler_file: handlerEntry ? relative(root, handlerEntry.file) : undefined,
        header_map: Boolean(fn && /\bHeaderMap\b/.test(fn.params)),
        principal_guard: Boolean(handlerKey && guardedFunctions.has(handlerKey)),
        central_preflight: centralPreflight,
        central_admission: centralPreflight && !callerIdentityClaim,
        caller_identity_claim: callerIdentityClaim,
        route_scope: scopePolicy.scope,
        route_scope_matched: scopePolicy.matched,
        tenant_binding: tenantBinding,
        found: Boolean(fn),
        object_id_route: !path.includes(":company_id"),
      });
    }
    cursor = open + route.length;
  }
}

rows.sort((a, b) =>
  `${a.file}:${a.path}:${a.method}`.localeCompare(`${b.file}:${b.path}:${b.method}`),
);
// Issuers moved row locks out of runtime Rust into privileged SQL. Inspect the
// last migration definition, so an earlier locked version cannot mask weakening.
const issuerMigrationSql = readdirSync(join(root, "migrations"))
  .sort((left, right) => {
    const a = BigInt(left.match(/^\d+/)?.[0] ?? "0");
    const b = BigInt(right.match(/^\d+/)?.[0] ?? "0");
    return a < b ? -1 : a > b ? 1 : left.localeCompare(right);
  })
  .filter((name) => name.endsWith(".sql"))
  .map((name) => readFileSync(join(root, "migrations", name), "utf8"))
  .join("\n");
const humanGrantIssuers = new Map([
  ["issue_cli_grant", "company_human_cli_session_issue"],
  ["issue_agent_app_grant", "company_human_agent_app_session_issue"],
  ["approve_outbox_worker_enrollment", "company_outbox_worker_enrollment_approve"],
]);
function latestIssuerDefinition(routine) {
  if (!/^[a-z_][a-z0-9_]*$/.test(routine)) return undefined;
  const definitions = [
    ...issuerMigrationSql.matchAll(
      new RegExp(
        `CREATE (?:OR REPLACE )?FUNCTION public\\.${routine}\\b([\\s\\S]*?)\\$\\$([\\s\\S]*?)\\$\\$`,
        "g",
      ),
    ),
  ];
  return definitions.at(-1);
}
function humanGrantIssuerProven(routine) {
  const definition = latestIssuerDefinition(routine);
  if (!definition || !/LANGUAGE plpgsql SECURITY DEFINER/.test(definition[1])) return false;
  const body = definition[2];
  return [
    /company_authority_assert_tenant\(p_company_id\)/,
    /device_auth\.id=p_device_authorization_id/,
    /device_auth\.company_id=p_company_id/,
    /membership\.company_id=device_auth\.company_id/,
    /device_auth\.status='active'/,
    /device_auth\.expires_at>clock_timestamp\(\)/,
    /membership\.status='active' AND membership\.role IN \('owner','admin'\)/,
    /device\.status='active' AND identity\.status='active'/,
    /FOR UPDATE OF device_auth, membership;/,
    /IF NOT FOUND THEN\s+RAISE EXCEPTION[\s\S]*?ERRCODE='42501'/,
  ].every((pattern) => pattern.test(body));
}

const outboxEnrollmentIssuers = new Map([
  [
    "post_enrollment_request",
    [
      "company_outbox_worker_enrollment_request",
      [
        /WHERE company.id=p_company_id FOR UPDATE/,
        /p_ttl_minutes > 60/,
        /INSERT INTO public.company_outbox_worker_enrollments/,
      ],
    ],
  ],
  [
    "post_enrollment_redeem",
    [
      "company_outbox_worker_enrollment_redeem",
      [
        /candidate.company_id=p_company_id AND candidate.poll_secret_hash=p_poll_secret_hash\s+FOR UPDATE/,
        /enrollment.status<>'approved'/,
        /agent.status='active' AND agent.role='worker'/,
        /agent.adapter_type='beads-outbox-worker'/,
        /company_outbox_worker_approver_is_live\(/,
        /SET status='redeemed'/,
      ],
    ],
  ],
  [
    "post_worker_refresh",
    [
      "company_outbox_worker_refresh",
      [
        /token.company_id=p_company_id/,
        /token.token_hash=p_refresh_hash/,
        /company_cli_refresh_credentials purpose/,
        /token.status='active'/,
        /token.expires_at>clock_timestamp\(\)/,
        /agent.status='active'/,
        /agent.role='worker'/,
        /agent.adapter_type='beads-outbox-worker'/,
        /FOR UPDATE OF token, agent/,
        /company_outbox_worker_approver_is_live\(/,
        /SET status='revoked'/,
      ],
    ],
  ],
]);
function outboxEnrollmentIssuerProven(handler) {
  const [routine, proof] = outboxEnrollmentIssuers.get(handler);
  const definition = latestIssuerDefinition(routine);
  const executor = functions(sources.get(join(root, "src/company_os/bead_outbox.rs")), true).get(
    "trusted_executor_for_company",
  );
  const guard = functions(
    sources.get(join(root, "src/company_os/bead_outbox/enrollment.rs")),
    true,
  ).get("require_executor");
  if (!definition || !/LANGUAGE plpgsql SECURITY DEFINER/.test(definition[1])) return false;
  if (
    !executor ||
    !/if !trusted_executor\(headers\)/.test(executor.body) ||
    !/HSM_BEADS_OUTBOX_EXECUTOR_COMPANY_ID/.test(executor.body) ||
    !/== Some\(company_id\)/.test(executor.body) ||
    !guard ||
    !/trusted_executor_for_company\(headers, company_id\)/.test(guard.body) ||
    !/StatusCode::UNAUTHORIZED/.test(guard.body)
  )
    return false;
  if (!/company_authority_assert_tenant\(p_company_id\)/.test(definition[2])) return false;
  if (!proof.every((pattern) => pattern.test(definition[2]))) return false;
  if (handler === "post_enrollment_request") return true;
  const approver = latestIssuerDefinition("company_outbox_worker_approver_is_live");
  return (
    Boolean(approver) &&
    [
      /SECURITY DEFINER/,
      /membership.company_id=p_company_id/,
      /membership.id=p_membership_id/,
      /membership.status='active'/,
      /membership.role IN \('owner','admin'\)/,
      /identity.status='active'/,
    ].every((pattern) => pattern.test(approver[1] + approver[2]))
  );
}

function mcpCredentialIssuerProven() {
  const resolver = defsByFile
    .get(join(root, "src/company_os/cli_auth.rs"))
    ?.get("resolve_cli_principal");
  const issuer = latestIssuerDefinition("company_cli_mcp_refresh_token_issue_authenticated");
  return (
    Boolean(resolver) &&
    [
      /company_cli_authenticate_refresh_token\(\$1,\$2,FALSE\)/,
      /let Some\(\(token_id, principal\)\) = refresh else/,
      /agent\.adapter_type='companyos-cli'/,
      /scopes\.is_empty\(\)/,
    ].every((proof) => proof.test(resolver.body)) &&
    Boolean(issuer) &&
    /LANGUAGE plpgsql SECURITY DEFINER/.test(issuer[1]) &&
    [
      /company_cli_bind_refresh_actor\(p_company_id,p_actor,p_caller_refresh_hash\)/,
      /token\.company_id=p_company_id/,
      /token\.token_hash=p_caller_refresh_hash/,
      /purpose\.client_kind='unknown_client'/,
      /deadline<=clock_timestamp\(\)/,
      /VALUES \(new_id,p_company_id,'company_os_mcp_client'\)/,
    ].every((proof) => proof.test(issuer[2]))
  );
}

// Structured evidence follows the served route to the reviewed helper instead of
// accepting a same-named function somewhere else in the repository. Ordinary
// traversal retains freeFunctionCalls' comment/string/method filtering.
const methodEntries = new Map();
function scopedMethod(file, owner, name) {
  const key = `${file}::${owner}::${name}`;
  if (methodEntries.has(key)) return methodEntries.get(key);
  const source = sources.get(file) ?? "";
  const matches = [];
  for (const match of source.matchAll(
    /\bimpl\s+(?:[A-Za-z_][A-Za-z0-9_:]*\s+for\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*\{/g,
  )) {
    if (match[1] !== owner) continue;
    const block = balancedSlice(source, match.index + match[0].length - 1, "{", "}");
    const fn = functions(block, true).get(name);
    if (fn) matches.push({ file, owner, name, fn });
  }
  const entry = matches.length === 1 ? matches[0] : undefined;
  methodEntries.set(key, entry);
  return entry;
}
const entryIdentity = (entry) =>
  `${entry.file}::${entry.owner ? `${entry.owner}::` : ""}${entry.name}`;
function reviewedMethodCalls(entry) {
  const code = maskRustTrivia(entry.fn.body);
  const file = join(root, "src/company_os/extension_transport.rs");
  if (entry.file !== file) return [];
  // This one transport constructs its receiver from a known host type. Other
  // methods named invoke cannot borrow that host's token or state authority.
  if (
    entry.name === "company_os_application" &&
    !entry.owner &&
    /\blet\s+host\s*=\s*CompanyOsLifecycleHost::new\s*\(/.test(code) &&
    /\bhost\s*\.\s*invoke\s*\(/.test(code)
  ) {
    return [scopedMethod(file, "CompanyOsLifecycleHost", "invoke")].filter(Boolean);
  }
  if (entry.owner !== "CompanyOsLifecycleHost") return [];
  return [...code.matchAll(/\bself\s*\.\s*([A-Za-z_][A-Za-z0-9_]*)\s*\(/g)]
    .map((match) => scopedMethod(file, entry.owner, match[1]))
    .filter(Boolean);
}
function reachesEvidenceHelper(start, target) {
  const pending = start ? [{ entry: start, depth: 0 }] : [];
  const seen = new Set();
  while (pending.length > 0) {
    const { entry, depth } = pending.pop();
    const key = entryIdentity(entry);
    if (seen.has(key)) continue;
    seen.add(key);
    if (key === entryIdentity(target)) return true;
    if (depth >= 12) continue;
    for (const { expression, name } of freeFunctionCalls(entry.fn.body)) {
      const called = resolveFunction(entry.file, expression);
      if (called) pending.push({ entry: called, depth: depth + 1 });
      // PKCE/mode checks are synchronous, explicitly local helpers. A global
      // namesake or a method call is never enough to prove their reachability.
      if (
        !target.owner &&
        expression === name &&
        name === target.name &&
        entry.file === target.file
      )
        return true;
    }
    for (const called of reviewedMethodCalls(entry)) {
      pending.push({ entry: called, depth: depth + 1 });
    }
  }
  return false;
}
function classificationEvidenceHolds(entry, evidence) {
  if (typeof evidence === "string") return Boolean(entry?.fn.body.includes(evidence));
  if (
    !evidence ||
    !Array.isArray(evidence.includes) ||
    evidence.includes.length === 0 ||
    !evidence.includes.every((value) => typeof value === "string" && value.length > 0)
  )
    return false;
  let at = entry;
  if (evidence.helper) {
    const file = join(root, evidence.file ?? "");
    if (evidence.method_owner) at = scopedMethod(file, evidence.method_owner, evidence.helper);
    else {
      const fn = sources.has(file)
        ? functions(sources.get(file), true).get(evidence.helper)
        : undefined;
      at = fn ? { file, name: evidence.helper, fn } : undefined;
    }
    if (
      !at ||
      !reachesEvidenceHelper(entry, at) ||
      (evidence.requires_transaction !== false && !/Transaction\s*<'?_?/.test(at.fn.params))
    )
      return false;
  }
  if (evidence.routine) {
    const definition = latestIssuerDefinition(evidence.routine);
    const caller = evidence.via_routine ? latestIssuerDefinition(evidence.via_routine) : definition;
    return Boolean(
      definition &&
      /SECURITY DEFINER/.test(definition[1]) &&
      typeof evidence.call === "string" &&
      at?.fn.body.includes(evidence.call) &&
      caller &&
      (!evidence.via_routine || caller[2].includes(`public.${evidence.routine}(`)) &&
      evidence.includes.every((value) => definition[2].includes(value)),
    );
  }
  return Boolean(evidence.helper && evidence.includes.every((value) => at.fn.body.includes(value)));
}

const CLASSIFICATION_TRANSACTION_DELEGATES = new Map([
  [
    "exchange_desktop_agent",
    {
      site: "src/company_os/human_access/desktop_agent.rs",
      helper: "issue_in_transaction",
      call: "issue_in_transaction(&mut tx, company_id, &headers, &body).await",
    },
  ],
]);

const usedClassifications = new Set();
for (const row of rows) {
  const key = `${row.method} ${row.path} ${row.handler}`;
  const classification = classifications.get(key);
  if (!classification) continue;
  usedClassifications.add(key);
  const evidenceFile = row.handler_file ?? row.file;
  const fn = defsByFile.get(join(root, evidenceFile))?.get(row.handler);
  const evidenceBodies = [fn?.body ?? ""];
  const delegate = CLASSIFICATION_TRANSACTION_DELEGATES.get(row.handler);
  if (delegate && evidenceFile === delegate.site) {
    const helper = defsByFile.get(join(root, delegate.site))?.get(delegate.helper);
    if (!fn?.body.includes(delegate.call) || !helper || !/&mut\s+Transaction/.test(helper.params)) {
      classificationErrors.push(
        `classification transaction delegate changed: ${key}: ${delegate.helper}`,
      );
    } else {
      evidenceBodies.push(helper.body);
    }
  }
  for (const evidence of classification.evidence) {
    if (
      !classificationEvidenceHolds(
        functionEntries.get(`${join(root, evidenceFile)}::${row.handler}`),
        evidence,
      ) &&
      !(typeof evidence === "string" && evidenceBodies.some((body) => body.includes(evidence)))
    ) {
      classificationErrors.push(
        `classification evidence not found for ${key}: ${JSON.stringify(evidence)}`,
      );
    }
  }
  if (row.handler === "issue_mcp_credential" && !mcpCredentialIssuerProven()) {
    classificationErrors.push(
      `specialized MCP issuer lacks live refresh-purpose/session proof: ${key}`,
    );
  }
  const issuer = humanGrantIssuers.get(row.handler);
  if (issuer && (!fn?.body.includes(`${issuer}(`) || !humanGrantIssuerProven(issuer))) {
    classificationErrors.push(
      `specialized issuer lacks live locked human authority: ${key}: ${issuer}`,
    );
  }
  if (outboxEnrollmentIssuers.has(row.handler) && !outboxEnrollmentIssuerProven(row.handler)) {
    classificationErrors.push(
      `specialized outbox issuer lacks verified enrollment authority: ${key}`,
    );
  }
  row.classification = classification.classification;
  row.classification_reason = classification.reason;
  if (classification.classification === "global_control_plane" && !row.principal_guard) {
    classificationErrors.push(
      `global control-plane handler lacks transaction-owned principal revalidation: ${key}`,
    );
  }
  if (classification.classification === "global_control_plane" && row.route_scope !== "*") {
    classificationErrors.push(`global control-plane route does not use wildcard authority: ${key}`);
  }
  if (
    classification.classification === "read_only_operation" &&
    /(INSERT\s+INTO|UPDATE\s+[A-Za-z_]|DELETE\s+FROM|\.execute\s*\(|\.spawn\s*\(|std::fs|tokio::fs)/i.test(
      fn?.body ?? "",
    )
  ) {
    classificationErrors.push(
      `read-only POST classification contains a direct side effect: ${key}`,
    );
  }
  // `external_effect_no_db_mutation` exempts a route because there is no database mutation for a
  // transaction to make atomic. The moment such a route writes, that premise is false and it must
  // go back through handler-owned admission.
  if (
    classification.classification === "external_effect_no_db_mutation" &&
    /(INSERT\s+INTO|UPDATE\s+[A-Za-z_]|DELETE\s+FROM|\.execute\s*\()/i.test(fn?.body ?? "")
  ) {
    classificationErrors.push(
      `external-effect classification performs a database mutation: ${key}`,
    );
  }
  if (classification.classification === "refusal_only_operation") {
    if (/\.commit\s*\(/i.test(fn?.body ?? "")) {
      classificationErrors.push(`refusal-only classification contains a commit: ${key}`);
    }
    if (!/\.rollback\s*\(/i.test(fn?.body ?? "")) {
      classificationErrors.push(`refusal-only classification lacks an explicit rollback: ${key}`);
    }
    if (!/record_governance_refusal\s*\(/i.test(fn?.body ?? "")) {
      classificationErrors.push(`refusal-only classification lacks refusal evidence: ${key}`);
    }
  }
}
// A route listed in HANDLER_OWNED_ADMISSION_ROUTES loses the central guard, so its handler must
// take the canonical authority lock inside its own transaction. Enforce that binding here: the
// registry is the one place where a too-wide pattern silently un-guards a handler that never took
// over the responsibility, and no end-to-end test can catch it (the guard's own precheck takes
// the same lock, so a "does it block" assertion passes even when the handler locks nothing).
// Parse each registry from its own const block. Scanning the whole file would merge them, and a
// pattern from the non-mutating registry would then be demanded to take the authority lock.
const routeRegistry = (name) => {
  const marker = `const ${name}: &[MutationRoutePattern] = &[`;
  const start = admissionSource.indexOf(marker);
  if (start < 0) return null;
  const end = admissionSource.indexOf("\n];", start);
  if (end < 0) return null;
  const body = admissionSource.slice(start + marker.length, end);
  return [
    ...[
      ...body.matchAll(
        /MutationRoutePattern::(exact|template)\(\s*\n?\s*"([^"]+)"\s*,?\s*\n?\s*\)/g,
      ),
    ].map((match) => ({ kind: match[1], pattern: match[2], method: null })),
    // D5: method-restricted templates carry the method as their first string;
    // matching them method-blind here would demand the lock from same-shape
    // siblings served under other methods.
    ...[
      ...body.matchAll(
        /MutationRoutePattern::method_template\(\s*\n?\s*"([A-Z]+)"\s*,\s*\n?\s*"([^"]+)"\s*,?\s*\n?\s*\)/g,
      ),
    ].map((match) => ({ kind: "template", pattern: match[2], method: match[1] })),
  ];
};
const handlerOwnedPatterns = routeRegistry("HANDLER_OWNED_ADMISSION_ROUTES") ?? [];
const nonMutatingPatterns = routeRegistry("NON_MUTATING_ADMISSION_ROUTES") ?? [];
if (handlerOwnedPatterns.length === 0) {
  classificationErrors.push("handler-owned admission registry could not be parsed");
}
if (nonMutatingPatterns.length === 0) {
  classificationErrors.push("non-mutating admission registry could not be parsed");
}
// `*` matches exactly one segment, and a declared route segment like `:company_id` is one
// concrete segment at runtime, so the same segment-wise comparison works against both.
const segmentsByPath = new Map();
const segmentsOf = (path) => {
  if (!segmentsByPath.has(path)) segmentsByPath.set(path, path.split("/"));
  return segmentsByPath.get(path);
};
const patternBinds = (entry, method, path) => {
  if (entry.method && entry.method !== method) return false;
  if (entry.kind === "exact") return path === entry.pattern;
  const want = segmentsOf(entry.pattern);
  const got = segmentsOf(path);
  if (want.length !== got.length) return false;
  return want.every((segment, index) =>
    segment === "*" ? got[index].length > 0 : segment === got[index],
  );
};
const matchesHandlerOwned = (method, path) =>
  handlerOwnedPatterns.some((entry) => patternBinds(entry, method, path));
const handlerOwnedRoutes = rows.filter((candidate) =>
  matchesHandlerOwned(candidate.method, candidate.path),
);
// Every registered pattern must bind to at least one real route. Comparing totals is not enough:
// one pattern can match several routes and mask another that matches none, so a typo would leave
// a dead entry that looks fine here while the runtime silently keeps guarding that route.
for (const entry of handlerOwnedPatterns) {
  const bound = rows.some((row) => patternBinds(entry, row.method, row.path));
  if (!bound) {
    classificationErrors.push(
      "handler-owned admission pattern matches no mutation route: " +
        `${entry.kind} ${entry.method ? `${entry.method} ` : ""}${entry.pattern}`,
    );
  }
}
// A route in NON_MUTATING_ADMISSION_ROUTES also loses the guard before `next.run`, but unlike a
// handler-owned route nothing re-takes the authority lock. The only thing making that safe is the
// premise that the route performs no mutation, which is exactly what these two classifications
// assert and what the DML checks above enforce. So membership is allowed only for a route already
// carrying one of them: an unclassified or differently-classified route here would silently drop
// serialization with nothing standing behind it.
const NON_MUTATING_CLASSIFICATIONS = ["read_only_operation", "external_effect_no_db_mutation"];
const matchesPattern = ({ kind, pattern, method: entryMethod }, method, path) => {
  if (entryMethod && entryMethod !== method) return false;
  if (kind === "exact") return path === pattern;
  const want = pattern.split("/");
  const got = path.split("/");
  if (want.length !== got.length) return false;
  return want.every((segment, index) =>
    segment === "*" ? got[index].length > 0 : segment === got[index],
  );
};
for (const entry of nonMutatingPatterns) {
  const matched = rows.filter((row) => matchesPattern(entry, row.method, row.path));
  if (matched.length === 0) {
    classificationErrors.push(
      `non-mutating admission pattern matches no mutation route: ${entry.kind} ${entry.pattern}`,
    );
    continue;
  }
  for (const row of matched) {
    // Two ways to earn membership. Either the route carries a classification whose premise is
    // already "performs no mutation", which the DML checks above enforce; or its classification
    // declares an explicit `guard_release` argument for why the central lock is not what
    // serializes it, pinned to a string in the handler body so the argument dies with the code it
    // describes. Anything else would drop serialization with nothing standing behind it.
    const release = classifications.get(`${row.method} ${row.path} ${row.handler}`)?.guard_release;
    if (!NON_MUTATING_CLASSIFICATIONS.includes(row.classification) && !release) {
      classificationErrors.push(
        "route releases the central guard as non-mutating but is not classified as performing no " +
          `mutation and declares no guard_release argument (${row.classification ?? "unclassified"}): ` +
          `${row.method} ${row.path} ${row.handler}`,
      );
    } else if (release) {
      if (typeof release.reason !== "string" || release.reason.trim().length < 40) {
        classificationErrors.push(`guard_release reason is missing or too short: ${row.handler}`);
      }
      const fnSource = productionSource(
        readFileSync(join(root, row.handler_file ?? row.file), "utf8"),
      );
      const fn = functions(fnSource).get(row.handler);
      for (const evidence of release.evidence ?? []) {
        if (!fn?.body.includes(evidence)) {
          classificationErrors.push(
            `guard_release evidence not found for ${row.handler}: ${JSON.stringify(evidence)}`,
          );
        }
      }
      if (!Array.isArray(release.evidence) || release.evidence.length === 0) {
        classificationErrors.push(`guard_release has no source evidence: ${row.handler}`);
      }
      // tbh.1.2.3: pinning evidence strings proves the argument still DESCRIBES live
      // code; it does not prove the argument is TRUE. The rewind-restore entry asserted
      // the handler was write-free while a helper one call away committed a refusal
      // receipt, and every existing check passed. So when an argument makes the
      // write-free claim, verify that claim against the code it describes — including
      // one level of called helpers resolved ACROSS files, because the handler body
      // alone is exactly where the false argument hid.
      if (WRITE_FREE_CLAIM.test(release.reason ?? "")) {
        const bodies = [fn?.body ?? "", ...calledHelperBodies(fn?.body ?? "", row.handler)];
        if (bodies.some((body) => /\.commit\s*\(/.test(body))) {
          classificationErrors.push(
            "guard_release argument claims this route performs no durable write, but a commit is " +
              `reachable from its handler or a helper it calls: ${row.method} ${row.path} ${row.handler}`,
          );
        }
      }
    }
    if (matchesHandlerOwned(row.method, row.path)) {
      classificationErrors.push(
        "route is in both the handler-owned and non-mutating admission registries, so its " +
          `serialization argument is ambiguous: ${row.method} ${row.path} ${row.handler}`,
      );
    }
  }
}
// `revalidate_mutation_admission_tx` is one implementation of transaction-owned revalidation, not
// the definition of it. A route family can instead share a guard helper that performs the same
// three checks on the caller's transaction: resolve the principal, build the governance/scope
// context, and enforce delegation — which is exactly what the central guard did before releasing.
// The names below are NOT trusted: each is verified against its own body, so a helper that stops
// revalidating stops qualifying and every route relying on it fails the gate.
const REVALIDATION_EQUIVALENTS = [
  "task_mutation_guard_tx",
  // Task guards share the same locked principal/governance/delegation core.
  "task_authority_guard_tx",
  "scenario_governance_tx",
  "work_package_mutation_guard_tx",
  // The HITL preference family revalidates with the same primitive
  // revalidate_mutation_admission_tx itself delegates to; like every entry
  // here it is verified below against its body, not trusted by name.
  "require_governed_principal_tx",
  // The mutating-path sibling the canonical helper actually calls for a
  // governed principal (delegation row lock kept, no second authority stamp).
  "require_governed_principal_revalidation_tx",
  // The memory mutation family's guard: canonical lock first, then
  // resolve_principal_tx + governance_context_tx directly and
  // delegation_enforced_tx one level down via enforce_memory_delegation_tx.
  "memory_mutation_guard_tx",
  // The validation-claim family's guard: owns the transaction by value so a
  // delegation denial can commit its receipt before the 403; lock first,
  // then resolve_principal_tx / governance_context_tx / delegation_enforced_tx
  // directly in the body.
  "authorize_validation_tx",
  // Plan materialization's guard: the route's previously inline triple
  // (with its admin exemption) extracted verbatim behind the canonical lock.
  "goal_graph_mutation_guard_tx",
  // Trace-to-Skill proposal creation and verification use one transaction for
  // canonical locking, principal resolution, promotion-scope governance,
  // delegation enforcement, mutation, and receipt. The rerun route deliberately
  // does not use this helper because external dispatch splits its lifecycle.
  "trace_mutation_guard_tx",
  // Runtime mesh dispatch uses the same transaction for its authority guard,
  // task/daemon mutation, and authenticated receipt. Internal system dispatches
  // retain their explicit internal authority mode; request principals must carry
  // an effective tasks-scope delegation when the tenant enforces delegation.
  "runtime_mesh_dispatch_guard_tx",
];

// D1 (decision doc claudedocs/ZWZY_ADMISSION_RATCHET_DECISIONS.md, operator-approved):
// the generic triple above is ONE authority model, not the definition of authority.
// The codebase deliberately carries others that are stronger or differently shaped, and
// bolting the generic triple onto them would change semantics — double-authenticating a
// daemon or an admin would 403 the supervision and self-improvement loops under the
// tbh.1 fail-closed defaults.
//
// Each class below is verified against its helper's BODY exactly like the generic list:
// the class does not qualify a route because of its name, it qualifies because the
// helper still reaches the primitives that make the class an authority model at all.
// A class whose helper stops doing that fails the gate and takes its routes with it.
// A class property used to be provable by reading Rust alone. hsm-7pr8 slice 2
// revoked UPDATE from the runtime role, and `SELECT ... FOR SHARE` needs that
// privilege, so several inline row locks had to move into SECURITY DEFINER
// routines. The lock did not weaken -- it changed address -- but a check that
// greps Rust for `FOR SHARE` cannot see it any more and reports the class as
// broken.
//
// This proves the property at its new address instead of trusting the call:
// the routine must BE DEFINED in a migration and its body must still contain the
// lock. Deleting `FOR SHARE` from the SQL fails the gate exactly as deleting it
// from the Rust used to. Duck-typed as a RegExp (`test`/`toString`) so it drops
// into a `requires` array unchanged.
const definerBackedProperty = ({ call, routine, proof }) => {
  const definition = latestIssuerDefinition(routine);
  const provenInSql =
    Boolean(definition) && /SECURITY DEFINER/.test(definition[1]) && proof.test(definition[2]);
  return {
    test: (source) => call.test(source) && provenInSql,
    toString: () => `${routine}() with ${proof} in its latest migration body`,
  };
};

// `requires` entries are ORed across the reachable bodies, not across patterns,
// so an either/or property needs to be one pattern.
const eitherProperty = (...patterns) => ({
  test: (source) => patterns.some((pattern) => pattern.test(source)),
  toString: () => patterns.map(String).join(" OR "),
});

// Human decisions use membership authority rather than ordinary scope delegation.
// Verify the callee's live membership/device/token proof as well as the calling
// guard's refusal; merely recognizing a helper name would hide revoked authority.
const humanAuthorityDefinitions = defsByFile.get(
  join(root, "src/company_os/tool_call_approvals/authority.rs"),
);
const humanAuthority = humanAuthorityDefinitions?.get("active_human_decider_authority_tx");
const humanAuthoritySql = humanAuthorityDefinitions?.get("human_decider_authority_tx");
// The write-authority wrapper must require an unexpired token; the separate
// standing-grant wrapper intentionally passes false and cannot prove a new write.
// This lookup owns restricted column reads and all five row locks. Runtime
// authority must not depend on direct SELECT/FOR SHARE privileges on those tables.
const humanAuthorityRoutine = latestIssuerDefinition("company_human_decider_authority_lock");
function sqlPrivilegeCode(source) {
  const chunks = [];
  let cursor = 0;
  const blank = (start, end) => {
    chunks.push(source.slice(cursor, start), source.slice(start, end).replace(/[^\n]/g, " "));
    cursor = end;
  };
  for (let index = 0; index < source.length; index += 1) {
    if (source.startsWith("--", index)) {
      const next = source.indexOf("\n", index);
      const end = next < 0 ? source.length : next;
      blank(index, end);
      index = end - 1;
    } else if (source.startsWith("/*", index)) {
      let depth = 1,
        end = index + 2;
      while (end < source.length && depth > 0) {
        if (source.startsWith("/*", end)) {
          depth += 1;
          end += 2;
        } else if (source.startsWith("*/", end)) {
          depth -= 1;
          end += 2;
        } else end += 1;
      }
      blank(index, end);
      index = end - 1;
    } else if (source[index] === "'") {
      const escaped =
        index > 0 &&
        /[eE]/.test(source[index - 1]) &&
        (index < 2 || !/[A-Za-z0-9_]/.test(source[index - 2]));
      let end = index + 1;
      while (end < source.length) {
        if (escaped && source[end] === "\\") end += 2;
        else if (source[end] === "'" && source[end + 1] === "'") end += 2;
        else if (source[end++] === "'") break;
      }
      blank(index, end);
      index = end - 1;
    } else if (source[index] === '"') {
      let end = index + 1;
      while (end < source.length) {
        if (source[end] === '"' && source[end + 1] === '"') end += 2;
        else if (source[end++] === '"') break;
      }
      index = end - 1;
    }
  }
  return chunks.join("") + source.slice(cursor);
}
function protectedHumanExecutionProven() {
  // Ignore examples in SQL literals/comments when inspecting effective GRANTs.
  const code = sqlPrivilegeCode(issuerMigrationSql);
  const signature = String.raw`public\.company_human_decider_authority_lock\s*\(\s*UUID\s*,\s*UUID\s*,\s*TEXT\s*,\s*BOOLEAN\s*\)`;
  const privileges = new Map([["public", true]]);
  for (const match of code.matchAll(
    new RegExp(
      String.raw`\b(GRANT|REVOKE)\s+(?:EXECUTE|ALL(?:\s+PRIVILEGES)?)\s+ON\s+FUNCTION\s+${signature}\s+(TO|FROM)\s+([^;]+);`,
      "gi",
    ),
  )) {
    if ((match[1].toUpperCase() === "GRANT") !== (match[2].toUpperCase() === "TO")) return false;
    for (const role of match[3].split(",")) {
      const text = role.trim();
      const name = text.startsWith('"') ? text.slice(1, -1) : text.toLowerCase();
      privileges.set(
        name === "public" && text.startsWith('"') ? "quoted:public" : name,
        match[1].toUpperCase() === "GRANT",
      );
    }
  }
  const owners = [
    ...code.matchAll(
      new RegExp(String.raw`\bALTER\s+FUNCTION\s+${signature}\s+OWNER\s+TO\s+([^;]+);`, "gi"),
    ),
  ];
  // Without ALTER OWNER, the repository's migration capability is the creator;
  // actual ownership remains a required five-role runtime assertion.
  return (
    privileges.get("public") === false &&
    privileges.get("hsm_company_runtime") === true &&
    [...privileges].every(
      ([role, granted]) =>
        !granted || ["hsm_company_runtime", "hsm_company_migration_owner"].includes(role),
    ) &&
    (owners.length === 0 ||
      owners.at(-1)[1].trim().replace(/^"|"$/g, "") === "hsm_company_migration_owner")
  );
}
const standingHumanAuthority = humanAuthorityDefinitions?.get("standing_grant_issuer_authority_tx");
const humanAuthorityProof =
  Boolean(humanAuthority) &&
  Boolean(humanAuthoritySql) &&
  Boolean(standingHumanAuthority) &&
  /Transaction\s*<'?_?/.test(humanAuthority.params) &&
  /^\{\s*human_decider_authority_tx\s*\(\s*tx\s*,\s*company_id\s*,\s*actor\s*,\s*governance\s*,\s*true\s*\)\s*\.await\s*\}$/.test(
    humanAuthority.body.trim(),
  ) &&
  /human_decider_authority_tx\s*\(\s*tx\s*,\s*company_id\s*,\s*actor\s*,\s*governance\s*,\s*false\s*\)/.test(
    maskRustTrivia(standingHumanAuthority.body),
  ) &&
  /role_is_owner_or_admin\(&authority\.role\)/.test(maskRustTrivia(standingHumanAuthority.body)) &&
  /Transaction\s*<'?_?/.test(humanAuthoritySql.params) &&
  /require_unexpired_token\s*:\s*bool/.test(humanAuthoritySql.params) &&
  /!=\s*Some\(actor\)/.test(humanAuthoritySql.body) &&
  /FROM company_human_decider_authority_lock\(\$1,\$2,\$3,\$4\)/.test(humanAuthoritySql.body) &&
  /\.bind\(company_id\)\s*\.bind\(token_id\)\s*\.bind\(actor\)\s*\.bind\(require_unexpired_token\)/.test(
    humanAuthoritySql.body,
  ) &&
  Boolean(humanAuthorityRoutine) &&
  /RETURNS TABLE\(membership_id UUID, human_identity_id UUID, role TEXT\)/.test(
    humanAuthorityRoutine[1],
  ) &&
  /LANGUAGE plpgsql VOLATILE SECURITY DEFINER/.test(humanAuthorityRoutine[1]) &&
  /SET search_path = pg_catalog, public/.test(humanAuthorityRoutine[1]) &&
  [
    /PERFORM public\.company_authority_assert_tenant\(p_company_id\);/,
    /SELECT membership\.id, identity\.id, membership\.role/,
    /membership\.company_id=token\.company_id/,
    /membership\.id=token\.principal_id/,
    /identity\.id=membership\.human_identity_id/,
    /device_authorization\.company_id=token\.company_id/,
    /device_authorization\.id=token\.device_authorization_id/,
    /device_authorization\.membership_id=membership\.id/,
    /device\.id=device_authorization\.device_id/,
    /device\.human_identity_id=membership\.human_identity_id/,
    /WHERE token\.company_id=p_company_id AND token\.id=p_token_id/,
    /token\.principal=p_actor AND token\.principal_kind='human_membership'/,
    /token\.status='active' AND token\.revoked_at IS NULL/,
    /AND \(NOT p_require_unexpired_token OR token\.expires_at IS NULL OR token\.expires_at>clock_timestamp\(\)\)/,
    /token\.authorization_version=membership\.authorization_version/,
    /membership\.status='active' AND identity\.status='active'/,
    /device_authorization\.status='active'/,
    /device_authorization\.expires_at>clock_timestamp\(\)/,
    /device\.status='active'/,
    /FOR SHARE OF token,membership,identity,device_authorization,device;/,
  ].every((pattern) => pattern.test(humanAuthorityRoutine[2])) &&
  protectedHumanExecutionProven();
const humanAuthorityProperty = {
  test: (body) =>
    humanAuthorityProof &&
    freeFunctionCalls(body).some((call) => call.name === "active_human_decider_authority_tx"),
  toString: () => "live, share-locked human membership/device/token authority",
};

const REVALIDATION_CLASSES = [
  {
    name: "canonical-scoped-admission",
    helpers: ["admit_tx_with_scope"],
    requires: [/lock_mutation_authority_tx\s*\(/, /revalidate_mutation_admission_tx\s*\(/],
    describe: "canonical lock and revalidation on the caller transaction",
  },
  {
    name: "human-membership-approval",
    helpers: ["require_human_approval_principal_tx"],
    requires: [
      /resolve_principal_read_only_tx\s*\(/,
      /principal_token_id/,
      /ok_or_else\s*\(/,
      /let Some\(_\)/,
      /return Err\(super::tool_call_approvals::human_membership_required\(\)\)/,
      humanAuthorityProperty,
    ],
    describe: "authenticated principal and live device-authorized human membership",
  },
  {
    name: "trace-rerun-admission",
    // The refusal-receipting handler delegates to an inner handler, which owns
    // this transaction-taking guard. Verify the guard's authority properties
    // instead of losing them at the wrapper's second call boundary.
    helpers: ["trace_rerun_admission_tx"],
    requires: [
      /lock_mutation_authority_tx\s*\(/,
      /revalidate_mutation_admission_tx\s*\(/,
      /governance\.get\("auth_mode"\)[\s\S]*!=\s*Some\("principal_token"\)/,
      /claimed_actor\s*!=\s*"operator"\s*&&\s*claimed_actor\s*!=\s*actor/,
    ],
    describe: "canonical locked admission plus principal-token and claimed-actor binding",
  },
  {
    name: "run-capability-online",
    helpers: ["validate_live_grant_tx"],
    requires: [
      /verify_encoded_run_capability_grant_(?:from_environment|signature_from_environment)\s*\(/,
      /FROM agent_runs WHERE company_id=\$1 AND id=\$2 FOR UPDATE/,
      /action='run_capability_grant_issued'/,
      /issuance_matches_claims\s*\(/,
      /FROM company_agents[\s\S]*status='active'[\s\S]*lower\(role\)=lower\(\$3\)/,
    ],
    describe: "signed grant plus immutable issuance, active bound run, and active principal role",
  },
  {
    name: "executor-credential",
    // A registered daemon presenting a server-only executor credential bound to
    // exactly one tenant. Strictly STRONGER than agent-principal, which it
    // composes: the credential check gates entry, then the agent-principal
    // helper (verified as its own class below) binds the presented token to a
    // live agent row. Not delegation-scoped — a daemon acts as itself, and
    // demanding a delegation would 403 the supervision loops.
    helpers: ["authenticate_executor_tx"],
    requires: [/trusted_executor_for_company\s*\(/, /require_company_agent_principal_tx\s*\(/],
    describe: "tenant-bound executor credential composed with the agent-principal binding",
  },
  {
    name: "admin-only",
    // Two helpers, one authority model. Both resolve an admin principal and then
    // require an ACTIVE owner/admin row — the role check is the model. They are
    // listed separately (not collapsed) so that weakening either one is reported
    // against the helper that actually changed.
    helpers: [
      "require_company_admin",
      "require_admin_tx",
      "require_policy_admin_tx",
      "signing_key_admin_guard_tx",
      "work_package_admin_principal_tx",
    ],
    requires: [/resolve_admin_principal_tx\s*\(/, /lower\(role\) IN \('owner','admin'\)/],
    describe: "admin principal resolution plus an active owner/admin role check",
  },
  {
    name: "lifecycle-authority",
    helpers: ["work_package_lifecycle_guard_tx"],
    requires: [/resolve_admin_principal_tx\s*\(/, /lower\(role\) IN \('owner','admin'\)/],
    describe: "self-service lifecycle identity or active owner/admin authority",
  },
  {
    name: "agent-principal",
    helpers: ["require_company_agent_principal_tx"],
    // See `definerBackedProperty` below for why the share lock may now live in
    // SQL: hsm-7pr8 slice 2 revoked the UPDATE privilege an inline `FOR SHARE`
    // needs, so the lock moved into a SECURITY DEFINER routine. The property is
    // still verified -- against the migration that defines the routine -- rather
    // than trusted because the call is present.
    // Stronger than the generic triple on identity, and deliberately not
    // delegation-scoped: the principal acts as ITSELF, so there is no grantor to
    // consult. It must (a) resolve the principal, (b) insist the auth mode is an
    // actual principal token rather than a transport bearer, and (c) bind that token
    // to a live agent row under a share lock so the identity cannot be revoked or
    // deactivated between the check and the mutation.
    requires: [
      /resolve_principal_tx\s*\(/,
      // The REFUSAL, not the mere mention: `resolve_principal_tx` stamps
      // "principal_token" into the auth context it builds, so a bare substring
      // match for that literal stays true even after the guard is deleted. Match
      // the comparison that does the refusing.
      /!=\s*Some\("principal_token"\)/,
      eitherProperty(
        /FOR SHARE OF token,agent/,
        definerBackedProperty({
          call: /company_principal_agent_lock\s*\(/,
          routine: "company_principal_agent_lock",
          proof: /FOR SHARE OF token, agent/,
        }),
      ),
    ],
    describe: "token-mode required plus a share-locked active company_agent binding",
  },
];

const revalidationHelpers = new Set();
const revalidationClassOf = new Map();
// Revalidating and taking the lock are separate properties of the same helper. Conflating them
// makes deleting the lock invisible, because the helper still revalidates and would still be
// credited for the lock its callers rely on.
const lockingHelpers = new Set();
for (const name of REVALIDATION_EQUIVALENTS) {
  let found = null;
  let siblings = new Map();
  for (const file of sourceFiles) {
    const defs = defsByFile.get(file);
    const candidate = defs.get(name);
    if (candidate) {
      found = candidate;
      siblings = defs;
      break;
    }
  }
  if (!found) {
    classificationErrors.push(`revalidation-equivalent helper not found: ${name}`);
    continue;
  }
  // A helper may split the lock from the checks it performs (the lock cannot go on a pool-wrapper
  // path without deadlocking the still-held guard). Follow one level into a transaction-taking
  // delegate it calls directly, the same resolution the handler-owned binding check uses.
  const reach = [found.body];
  for (const [siblingName, sibling] of siblings) {
    if (siblingName === name) continue;
    if (!callNames(found.body).has(siblingName)) continue;
    if (/Transaction\s*<'?_?/.test(sibling.params)) reach.push(sibling.body);
  }
  const anyReach = (pattern) => reach.some((body) => pattern.test(body));
  // Either principal-resolution primitive counts; both verify the caller's token against the
  // company inside the caller's transaction. The governance context and the delegation check are
  // not optional, because those are what the central guard performed before it released.
  const revalidates =
    /Transaction\s*<'?_?/.test(found.params) &&
    (anyReach(/resolve_principal_tx\s*\(/) || anyReach(/verify_principal_token_tx\s*\(/)) &&
    anyReach(/governance_context_tx\s*\(/) &&
    anyReach(/delegation_enforced_tx\s*\(/);
  if (reach.some(hasAuthorityLock)) lockingHelpers.add(name);
  if (revalidates) {
    revalidationHelpers.add(name);
    revalidationClassOf.set(name, "generic-triple");
  } else {
    classificationErrors.push(
      "revalidation-equivalent helper no longer resolves identity, scope and delegation inside " +
        `the caller transaction: ${name}`,
    );
  }
}

// The D1 classes, verified the same way: locate the helper, follow one level into a
// transaction-taking delegate, then require every pattern the class is defined by.
for (const klass of REVALIDATION_CLASSES) {
  for (const helperName of klass.helpers) {
    let found = null;
    let siblings = new Map();
    for (const file of sourceFiles) {
      const defs = defsByFile.get(file);
      const candidate = defs.get(helperName);
      if (candidate) {
        found = candidate;
        siblings = defs;
        break;
      }
    }
    if (!found) {
      classificationErrors.push(
        `revalidation class ${klass.name}: helper not found: ${helperName}`,
      );
      continue;
    }
    const reach = [found.body];
    for (const [siblingName, sibling] of siblings) {
      if (siblingName === helperName) continue;
      if (!callNames(found.body).has(siblingName)) continue;
      if (/Transaction\s*<'?_?/.test(sibling.params)) reach.push(sibling.body);
    }
    const anyReach = (pattern) => reach.some((body) => pattern.test(body));
    const ownsTransaction = /Transaction\s*<'?_?/.test(found.params);
    const missing = klass.requires.filter((pattern) => !anyReach(pattern));
    if (anyReach(/lock_mutation_authority_tx/)) lockingHelpers.add(helperName);
    if (ownsTransaction && missing.length === 0) {
      revalidationHelpers.add(helperName);
      revalidationClassOf.set(helperName, klass.name);
    } else {
      classificationErrors.push(
        `revalidation class ${klass.name} no longer holds for ${helperName} ` +
          `(${klass.describe}); missing inside the caller transaction: ` +
          `${[...(ownsTransaction ? [] : ["transaction parameter"]), ...missing.map(String)].join(", ")}`,
      );
    }
  }
}

const traceHumanGuard = defsByFile
  .get(join(root, "src/company_os/trace_skill_promotion.rs"))
  ?.get("trace_human_approval_guard_tx");
if (
  traceHumanGuard &&
  /Transaction\s*<'?_?/.test(traceHumanGuard.params) &&
  /lock_mutation_authority_tx\s*\(/.test(traceHumanGuard.body) &&
  /require_human_approval_principal_tx\s*\(/.test(traceHumanGuard.body) &&
  revalidationHelpers.has("require_human_approval_principal_tx")
) {
  revalidationHelpers.add("trace_human_approval_guard_tx");
  revalidationClassOf.set("trace_human_approval_guard_tx", "human-membership-approval");
}

// Reading the delegation policy is not sufficient if a handler can discard the result and pass
// a literal (or a different value) to the receipt-authoring refusal helper. Pin the data flow for
// every direct work-package consumer: the fourth value returned by the transaction-owned guard
// must be the final argument to `enforce_delegation_or_deny` in that same handler. The wake route
// is the sole indirect consumer; its downstream helper deliberately re-reads the policy in the
// same transaction before it performs DML, and that exception is verified rather than trusted.
const workPackageSource = productionSource(
  readFileSync(join(root, "src/company_os/work_package_api.rs"), "utf8"),
);
const workPackageFunctions = functions(workPackageSource);
// `functions()` intentionally targets the common `async fn name(` shape; this helper has a
// transaction lifetime (`name<'p>(...)`), so extract it explicitly instead of making the broad
// production scanner accept arbitrary generic syntax as a side effect of this invariant.
const wakeHelperMatch = /async\s+fn\s+perform_daemon_wake_tx\s*<[^>{}]*>\s*\(/.exec(
  workPackageSource,
);
const wakeHelperBodyStart = wakeHelperMatch
  ? workPackageSource.indexOf("{", wakeHelperMatch.index + wakeHelperMatch[0].length)
  : -1;
const wakeHelperBody =
  wakeHelperBodyStart >= 0 ? balancedSlice(workPackageSource, wakeHelperBodyStart, "{", "}") : "";
for (const [name, fn] of workPackageFunctions) {
  if (!/\bwork_package_mutation_guard_tx\s*\(/.test(fn.body)) continue;
  const binding = fn.body.match(
    /let\s*\(\s*[^,]+,\s*[^,]+,\s*[^,]+,\s*([A-Za-z_][A-Za-z0-9_]*)\s*\)\s*=\s*work_package_mutation_guard_tx/,
  );
  if (!binding) {
    classificationErrors.push(
      `work-package handler does not bind the guard's delegation result: ${name}`,
    );
    continue;
  }
  const policyValue = binding[1];
  if (/\benforce_delegation_or_deny\s*\(/.test(fn.body)) {
    const propagates = new RegExp(
      `enforce_delegation_or_deny\\s*\\([\\s\\S]*?,\\s*${policyValue}\\s*,?\\s*\\)\\s*\\.await`,
    ).test(fn.body);
    if (!propagates) {
      classificationErrors.push(
        `work-package handler does not propagate delegation policy to denial enforcement: ${name}`,
      );
    }
    continue;
  }
  const verifiedIndirectWake =
    name === "persist_daemon_wake" &&
    /\bperform_daemon_wake_tx\s*\(/.test(fn.body) &&
    /\bdelegation_enforced_tx\s*\(/.test(wakeHelperBody) &&
    /enforce_delegation_or_deny\s*\([\s\S]*?,\s*routine_delegation_enforced\s*,?\s*\)\s*\.await/.test(
      wakeHelperBody,
    );
  if (!verifiedIndirectWake) {
    classificationErrors.push(
      `work-package handler has no verified delegation-enforcement consumer: ${name}`,
    );
  }
}

// DISCOVERED locking helpers, reviewed fail-closed.
//
// `lockingHelpers` above is built from REVALIDATION_EQUIVALENTS, a hand-maintained
// name list, so a NEW shared guard that takes the authority lock is invisible to the
// deadlock invariant until somebody remembers to add it. That is the standing hazard
// in every family migration: the lock moves into a shared guard, the guard is not on
// the list, and routes reaching it are neither credited nor flagged.
//
// This scans every production function for one that reaches
// `lock_mutation_authority_tx` directly, and reports which of them the name list
// does not know about. It is NOT wired into `callsLockingHelper`: crediting them
// was tried, and it exposed four deadlock-invariant errors — post_ack, post_member,
// post_message and post_wake reached one of these guards without being in the
// handler-owned registry. Registering those four is
// the actual next step, and it is a deliberate migration rather than a flag flip.
//
// An estimator that predicted the impact was tried and removed: it reported 0
// twice while the real figure was 5, because reach resolves through same-file
// delegates in ways the estimate did not reproduce. A number that is wrong in the
// safe-looking direction is worse than no number, so the honest measurement is to
// flip the credit locally and read the errors.
const discoveredLockingHelperSites = new Map();
for (const file of sourceFiles) {
  for (const [name, fn] of defsByFile.get(file)) {
    if (hasAuthorityLock(fn.body)) {
      const sites = discoveredLockingHelperSites.get(name) ?? [];
      sites.push(relative(root, file));
      discoveredLockingHelperSites.set(name, sites);
    }
  }
}
const discoveredLockingHelpers = new Set(discoveredLockingHelperSites.keys());
// Each entry pins the complete source location set. A new helper, a renamed
// helper, or another same-named implementation fails `--check` until its
// authority model and lock lifetime are reviewed. Scope-selecting wrappers
// are traced separately from the definition that actually acquires the lock.
const REVIEWED_LOCKING_HELPER_SITES = new Map([
  ["curation_tx", ["src/company_os/decision_curation/store.rs"]],
  ["model_training_mutation_tx", ["src/company_os/training_datasets.rs"]],
  [
    "codex_recommendation_admission_tx",
    ["src/company_os/decision_episodes_http/codex_recommendation.rs"],
  ],
  ["compiled_mutation_tx", ["src/company_os/governed_analytics/compiled.rs"]],
  // Enterprise-context mutation routes share one helper that opens the transaction, takes the
  // canonical company lock, and revalidates before handing that transaction back to the handler.
  ["begin_mutation", ["src/company_os/enterprise_context.rs"]],
  // Existing public routes now delegate their unchanged authority sequence.
  ["issue_principal_token_with_owner_recovery", ["src/company_os/work_package_api.rs"]],
  ["parity_probe_inner", ["src/company_os/model_governance.rs"]],
  // Living world: one helper per lane opens the tenant transaction, takes the canonical
  // company lock and revalidates (SCOPE_TOOLS for proposals and calls, the human-approval
  // lane for decisions, rollbacks and retirements) before handing it back to the handler.
  ["tools_mutation_tx_for_task", ["src/company_os/world_http.rs"]],
  ["human_decision_tx_for_task", ["src/company_os/world_http.rs"]],
  ["admit_apply_proposal", ["src/company_os/self_improvement.rs"]],
  ["admit_call_tool", ["src/company_os/tool_catalog.rs"]],
  // Beads projection: opened once per Bead. Takes the canonical SCOPE_TASKS lock, then
  // authenticates the host credential and token again in the caller's transaction.
  ["admit_beads_projection_tx", ["src/company_os/bead_outbox/projection.rs"]],
  ["admit_manual_trigger_delivery", ["src/company_os/trigger_delivery.rs"]],
  ["admit_review_annotation_mutation", ["src/company_os/review_artifacts.rs"]],
  // The worker admission moved its transaction, lock and revalidation into
  // `_inner`; the public `admitted_task_company_context` is now a pure wrapper
  // (see REVIEWED_DELEGATING_ADMISSION_WRAPPERS) and reaches no lock itself.
  ["admitted_task_company_context_inner", ["src/company_os/http_worker.rs"]],
  ["claim_executor_elicitation_dispatch_tx", ["src/company_os/execution_controller.rs"]],
  // The navigator action family's scope-selecting gate on the caller's transaction:
  // canonical SCOPE_TASKS lock, admission revalidation, then a per-company
  // navigator advisory lock. Its routes still have to be registered
  // handler-owned; pinning the helper here only makes the inventory SEE that
  // they take the lock instead of counting them as guard-held by accident.
  ["admit_tx_with_scope", ["src/company_os/company_navigator/lifecycle.rs"]],
  ["admitted_tx", ["src/company_os/surfaces.rs"]],
  ["apply_proposal_core", ["src/company_os/self_improvement.rs"]],
  ["authorize_agent_lifecycle_tx", ["src/company_os/agents.rs"]],
  // Process definitions/instances: opens the tenant transaction, takes the
  // SCOPE_TASKS lock and revalidates, then returns that same transaction to the
  // handler for its DML, receipt and commit. All three routes are registered
  // handler-owned.
  ["admitted_transaction", ["src/company_os/process_instances.rs"]],
  // Surface create/update/event/compact: opens the tenant transaction, takes
  // the SCOPE_TASKS lock, then a per-company surface advisory lock, and
  // revalidates before returning that transaction for the DML, governed
  // receipt and commit. All four routes are registered handler-owned.
  ["admitted_tx", ["src/company_os/surfaces.rs"]],
  // Watched-source create/refresh/disable: takes the SCOPE_MEMORY lock and
  // revalidates on the caller's transaction, which then runs the DML, governed
  // receipt, and commit. All three routes are registered handler-owned.
  ["authorize_mutation_tx", ["src/company_os/memory_source_watch.rs"]],
  // Starts a tenant transaction, locks connector authority and revalidates
  // the caller before returning that same transaction to the OAuth handler.
  ["authorize_oauth_mutation", ["src/company_os/connector_oauth.rs"]],
  // Public account edits and verified OAuth callbacks share the same locked
  // connector-authority transaction; bundled tool installation commits in it.
  ["put_connector_account_inner", ["src/company_os/connectors.rs"]],
  // The papercut family's shared guard: opens the tenant transaction, takes the
  // SCOPE_TASKS lock and revalidates the admission on it, then HANDS THAT
  // TRANSACTION BACK to the route, which runs its DML and commit on it. All
  // three papercut mutation routes are registered handler-owned.
  ["begin_papercut_mutation", ["src/company_os/papercuts.rs"]],
  ["begin_write", ["src/company_os/workflow_definitions.rs"]],
  ["begin_write_with_scope", ["src/company_os/workflow_frames.rs"]],
  ["create_and_enqueue", ["src/company_os/memory_engine.rs"]],
  ["decide_experiment", ["src/company_os/promotion_registry.rs"]],
  ["dispatch_external_wake_with_admission_inner", ["src/company_os/external_adapter.rs"]],
  ["post_task_run_telemetry_inner", ["src/company_os/http_worker.rs"]],
  // Compact & Continue prepares its durable intent in a pool-owned tenant
  // transaction, then reuses a transaction-taking transition helper for every
  // later claim/commit state change. Both helpers take the canonical lock; pin
  // their complete location set so a move or same-named implementation forces
  // a fresh authority review.
  ["prepare_operation", ["src/company_os/dialogue_continuation.rs"]],
  ["authorize_transition_tx", ["src/company_os/dialogue_continuation.rs"]],
  ["prepare_catalog_effect", ["src/company_os/governed_effect.rs"]],
  ["record_execution_receipt", ["src/company_os/governed_analytics/receipts.rs"]],
  ["record_override_inner", ["src/company_os/hitl_scheduler.rs"]],
  // The operator hold verbs' shared guard on the caller's transaction: canonical
  // SCOPE_TASKS lock, admission revalidation, a hard principal-token requirement
  // on top of it, then Idempotency-Key registration. `pause` and `resume` are
  // both registered handler-owned.
  ["require_operator_hold_authority_tx", ["src/company_os/wait_poller.rs"]],
  // The tool-execution resume route's own inner handler, not a shared guard: it
  // is listed because it reaches the lock from a name the handler list cannot
  // see (the outer `resume_execution` wraps it to receipt refusals). Its route
  // is registered handler-owned.
  ["resume_execution_inner", ["src/company_os/tool_catalog.rs"]],
  ["runner_event", ["src/company_os/external_adapter.rs"]],
  // Qualified GET identity handler (not a shared mutation guard): owns its
  // tenant transaction and tasks lock while proving live principal/grant/run
  // identity, then commits. Pin the complete site so discovery sees this lock.
  ["identity", ["src/company_os/run_capability_actions/identity.rs"]],
  ["runtime_policy_monitor_inner", ["src/company_os/runtime_policy_activation/monitor.rs"]],
  ["rollback_runtime_policy_version_inner", ["src/company_os/runtime_policy_activation.rs"]],
  ["trace_rerun_admission_tx", ["src/company_os/trace_skill_promotion.rs"]],
  ["trace_human_approval_guard_tx", ["src/company_os/trace_skill_promotion.rs"]],
  // Continuation revalidates the sealed original principal/delegation under
  // the tools authority lock; it grants no new scope to a queued input.
  ["revalidate_tx", ["src/company_os/agent_chat_continuation.rs"]],
  // Detached-tool delivery sweep, not route-reachable: takes the tools lock
  // before its agent_runs FOR UPDATE, in the HTTP handlers' order, so the sweep
  // cannot deadlock against a handler. It has no principal to revalidate.
  ["prepare", ["src/company_os/agent_chat_completion.rs"]],
  // Write-free preflight for post_export_traces: lock + revalidate + commit.
  // The handler repeats the lock and revalidation in the transaction that
  // records its governed receipt, so authority is current at the write.
  ["verify_trace_export_authority", ["src/company_os/trace_router.rs"]],
  // Fixed Mac workspace baseline self-test: opens its own tenant transaction, takes the
  // canonical SCOPE_TASKS lock and revalidates the admission envelope before the run claim.
  ["admit", ["src/company_os/workspace_baseline/store.rs"]],
  // Grant-bound provider evidence: takes the canonical SCOPE_TASKS lock, then validates the
  // live signed run grant in the same transaction that appends the observation.
  ["record_grant_evidence", ["src/company_os/company_resilience/producers.rs"]],
]);
for (const [name, expectedSites] of REVIEWED_LOCKING_HELPER_SITES) {
  const actualSites = [...(discoveredLockingHelperSites.get(name) ?? [])].sort();
  const expected = [...expectedSites].sort();
  if (JSON.stringify(actualSites) !== JSON.stringify(expected)) {
    classificationErrors.push(
      `reviewed locking helper sites changed for ${name}: expected ${expected.join(", ")}, ` +
        `got ${actualSites.join(", ") || "<none>"}`,
    );
  }
  if (actualSites.length > 0) lockingHelpers.add(name);
}

// A small reviewed class owns a fresh tenant transaction from a PgPool rather
// than receiving the handler's Transaction parameter. This is the correct
// shape for Compact & Continue: the central guard releases its connection, the
// prepare helper atomically locks + revalidates + writes the durable intent,
// and filesystem recovery happens only after that commit. Qualify the helper
// by its body, not by its name, so deleting any part of that sequence takes the
// route back out of the handler-owned proof.
//
// Each entry pins its OWN shape rather than sharing one loosened predicate, because the
// three reviewed helpers differ in where the pool comes from and how the transaction is
// opened. What they must share is the security sequence — open a transaction, take the
// canonical lock on it, revalidate the admission on it — and that is what every entry below
// requires. Widening `params` to accept `&ConsoleState` is not a weakening: the pool's
// provenance was never the invariant, the three calls are, and each is still verified
// against the helper's body.
const POOL_OWNED_REVALIDATION_HELPERS = new Map([
  // Curation publication returns its still-open tenant transaction. Human
  // transitions additionally require a live device-authorized owner/admin.
  [
    "curation_tx",
    {
      site: "src/company_os/decision_curation/store.rs",
      params: [/&'a\s+PgPool/],
      body: [
        /admission\.require_company\s*\(\s*company_id\s*\)\?\s*;/,
        /\bbegin_tenant_transaction\s*\(\s*pool\s*,\s*company_id\s*\)/,
        /\block_mutation_authority_tx\s*\(\s*&mut\s+tx\s*,\s*company_id\s*,\s*scope\s*\)/,
        /\brevalidate_mutation_admission_tx\s*\(\s*&mut\s+tx\s*,\s*headers\s*,\s*admission\s*,\s*scope\s*,?\s*\)/,
        /\bactive_human_decider_authority_tx\s*\(/,
        /scope\s*==\s*crate::company_os::http_api::HUMAN_APPROVAL_SCOPE/,
        /ok_or_else\(crate::company_os::tool_call_approvals::human_membership_required\)/,
        /\brole_is_owner_or_admin\s*\(/,
        /Ok\s*\(\s*\(\s*tx\s*,/,
      ],
    },
  ],
  [
    "model_training_mutation_tx",
    {
      site: "src/company_os/training_datasets.rs",
      params: [/&'a\s+PgPool/],
      body: [
        /admission\.require_company\s*\(\s*company_id\s*\)\?\s*;/,
        /begin_tenant_transaction\s*\(\s*pool\s*,\s*company_id\s*\)/,
        /lock_mutation_authority_tx\s*\(\s*&mut\s+tx\s*,\s*company_id\s*,\s*scope\s*\)/,
        /revalidate_mutation_admission_tx\s*\(\s*&mut\s+tx\s*,\s*headers\s*,\s*admission\s*,\s*scope\s*,?\s*\)/,
        /Ok\s*\(\s*\(\s*tx\s*,/,
      ],
    },
  ],
  [
    "codex_recommendation_admission_tx",
    {
      site: "src/company_os/decision_episodes_http/codex_recommendation.rs",
      params: [/&'a\s+PgPool/],
      body: [
        /admission\.require_company\s*\(\s*company_id\s*\)\?\s*;/,
        /begin_tenant_transaction\s*\(\s*pool\s*,\s*company_id\s*\)/,
        /lock_mutation_authority_tx\s*\(\s*&mut\s+tx\s*,\s*company_id\s*,\s*SCOPE_TASKS\s*\)/,
        /revalidate_mutation_admission_tx\s*\(\s*&mut\s+tx\s*,\s*headers\s*,\s*admission\s*,\s*SCOPE_TASKS\s*\)/,
        /active_human_decider_authority_tx\s*\(/,
        /role_is_owner_or_admin\s*\(/,
        /Ok\s*\(\s*\(\s*tx\s*,/,
      ],
    },
  ],
  // Compiler drafts and human reviews retain this transaction through registry
  // writes and their receipt. Human reviews additionally recheck owner/admin
  // membership under the protected human authority lock.
  [
    "compiled_mutation_tx",
    {
      site: "src/company_os/governed_analytics/compiled.rs",
      params: [/&'a\s+PgPool/],
      body: [
        /\bbegin_tenant_transaction\s*\(\s*pool\s*,\s*company_id\s*\)/,
        /\block_mutation_authority_tx\s*\(/,
        /\brevalidate_mutation_admission_envelope_tx\s*\(/,
        /\bHUMAN_APPROVAL_SCOPE\b/,
        /\bactive_human_decider_authority_tx\s*\(/,
        /\brole_is_owner_or_admin\s*\(/,
        /Ok\s*\(\s*\(\s*tx\s*,/,
      ],
    },
  ],
  [
    "dispatch_external_wake_with_admission_inner",
    {
      site: "src/company_os/external_adapter.rs",
      params: [/&\s*PgPool/],
      body: [
        /begin_tenant_transaction\s*\(/,
        /lock_mutation_authority_tx\s*\(/,
        /revalidate_mutation_admission_tx\s*\(/,
        /tx\s*\.\s*commit\s*\(/,
      ],
    },
  ],
  // World grant routes are in a child module and call this parent-owned
  // transaction constructor. Verify the full human authority proof there.
  [
    "human_decision_tx_for_task",
    {
      site: "src/company_os/world_http.rs",
      params: [/&'a\s+PgPool/],
      body: [
        /begin_tenant_transaction\s*\(/,
        /lock_mutation_authority_tx\s*\(/,
        /revalidate_mutation_admission_tx\s*\(/,
        /HUMAN_APPROVAL_SCOPE/,
        humanAuthorityProperty,
        /role_is_owner_or_admin\s*\(/,
        /if let Some\(refusal\)/,
        /return Err\(refusal\)/,
      ],
    },
  ],
  [
    "tools_mutation_tx_for_task",
    {
      site: "src/company_os/world_http.rs",
      params: [/&'a\s+ConsoleState/],
      body: [
        /begin_tenant_transaction\s*\(/,
        /lock_mutation_authority_tx\s*\(/,
        /revalidate_mutation_admission_tx\s*\(/,
        /Ok\s*\(\s*\(\s*tx\s*,/,
      ],
    },
  ],
  [
    "claim_executor_elicitation_dispatch_tx",
    {
      site: "src/company_os/execution_controller.rs",
      params: [/&sqlx::PgPool/],
      body: [
        /begin_tenant_transaction\s*\(/,
        /lock_mutation_authority_tx\s*\(/,
        /revalidate_mutation_admission_tx\s*\(/,
        /HUMAN_APPROVAL_SCOPE/,
        humanAuthorityProperty,
        /role_is_owner_or_admin\s*\(/,
        /record_governed_receipt(?:_returning_id)?_tx\s*\(/,
        /tx\s*\.\s*commit\s*\(/,
      ],
    },
  ],
  [
    "admitted_tx",
    {
      site: "src/company_os/surfaces.rs",
      params: [/&'a\s+PgPool/],
      body: [
        /begin_tenant_transaction\s*\(\s*pool\s*,\s*company_id\s*\)/,
        /lock_mutation_authority_tx\s*\(\s*&mut\s+tx\s*,/,
        /revalidate_mutation_admission_tx\s*\(\s*&mut\s+tx\s*,/,
        /Ok\s*\(\s*\(\s*tx\s*,/,
      ],
    },
  ],
  [
    "begin_write_with_scope",
    {
      site: "src/company_os/workflow_frames.rs",
      params: [/&'a\s+ConsoleState/],
      body: [
        /begin_tenant_transaction\s*\(\s*pool\s*,\s*company_id\s*\)/,
        /lock_mutation_authority_tx\s*\(\s*&mut\s+tx\s*,/,
        /revalidate_mutation_admission_tx\s*\(\s*&mut\s+tx\s*,/,
        /Ok\s*\(\s*\(\s*tx\s*,/,
      ],
    },
  ],
  // Candidate publication owns one transaction and delegates authority to the
  // already body-verified memory guard on that exact transaction. Crediting
  // this helper also requires that guard to retain BOTH lock and revalidation.
  [
    "review_candidate_tx",
    {
      site: "src/company_os/memory_review.rs",
      params: [/&\s*PgPool/],
      guard: "memory_mutation_guard_tx",
      body: [
        /let\s+mut\s+tx\s*=\s*company_os_core::database::begin_tenant_transaction\s*\(\s*pool\s*,\s*company_id\s*\)/,
        /memory_mutation_guard_tx\s*\(\s*&mut\s+tx\s*,/,
        /tx\s*\.\s*commit\s*\(/,
      ],
    },
  ],
  [
    "resolve_contradiction_tx",
    {
      site: "src/company_os/memory_contradictions.rs",
      params: [/&\s*PgPool/],
      guard: "memory_mutation_guard_tx",
      body: [
        /let\s+mut\s+tx\s*=\s*company_os_core::database::begin_tenant_transaction\s*\(\s*pool\s*,\s*company_id\s*\)/,
        /memory_mutation_guard_tx\s*\(\s*&mut\s+tx\s*,/,
        /require_human_reviewer\s*\(\s*&mut\s+tx\s*,/,
        /tx\s*\.\s*commit\s*\(/,
      ],
    },
  ],
  [
    "runtime_policy_monitor_inner",
    {
      site: "src/company_os/runtime_policy_activation/monitor.rs",
      params: [/&ConsoleState/],
      body: [
        /pool\s*\.\s*begin\s*\(/,
        /lock_mutation_authority_tx\s*\(/,
        /revalidate_mutation_admission_tx\s*\(/,
      ],
    },
  ],
  [
    "rollback_runtime_policy_version_inner",
    {
      site: "src/company_os/runtime_policy_activation.rs",
      params: [/State<ConsoleState>/],
      body: [
        /pool\s*\.\s*begin\s*\(/,
        /lock_mutation_authority_tx\s*\(/,
        /revalidate_mutation_admission_tx\s*\(/,
      ],
    },
  ],
  [
    "begin_mutation",
    {
      site: "src/company_os/enterprise_context.rs",
      params: [/&'a\s+PgPool/],
      body: [
        /begin_tenant_transaction\s*\(\s*pool\s*,\s*company_id\s*\)/,
        /lock_mutation_authority_tx\s*\(/,
        /revalidate_mutation_admission_tx\s*\(/,
      ],
    },
  ],
  // Surface mutations: the same open/lock/revalidate sequence as begin_mutation,
  // with a per-company surface advisory lock between the lock and revalidation.
  [
    "admitted_tx",
    {
      site: "src/company_os/surfaces.rs",
      params: [/&'a\s+PgPool/],
      body: [
        /begin_tenant_transaction\s*\(\s*pool\s*,\s*company_id\s*\)/,
        /lock_mutation_authority_tx\s*\(/,
        /revalidate_mutation_admission_tx\s*\(/,
      ],
    },
  ],
  [
    "authorize_oauth_mutation",
    {
      site: "src/company_os/connector_oauth.rs",
      params: [/&'a\s+sqlx::PgPool/],
      body: [
        /pool\s*\.\s*begin\s*\(/,
        /lock_mutation_authority_tx\s*\(/,
        /revalidate_mutation_admission_tx\s*\(/,
        /principal_identity_ref_tx\s*\(/,
      ],
    },
  ],
  [
    "prepare_operation",
    {
      site: "src/company_os/dialogue_continuation.rs",
      params: [/&PgPool/],
      body: [
        /begin_tenant_transaction\s*\(/,
        /lock_mutation_authority_tx\s*\(/,
        /revalidate_mutation_admission_tx\s*\(/,
      ],
    },
  ],
  // The canonical worker admission. Opens its own tenant transaction, locks
  // SCOPE_TASKS, revalidates the admitted principal, re-reads the task
  // `FOR UPDATE`, rebinds the company from the row, and commits the request
  // receipt — before any route-level DML runs. The keyed execute-worker path
  // and the governed subagent routes call it directly; everything else goes
  // through the `admitted_task_company_context` wrapper reviewed below.
  [
    "admitted_task_company_context_inner",
    {
      site: "src/company_os/http_worker.rs",
      params: [/&\s*ConsoleState/],
      body: [
        /begin_tenant_transaction\s*\(/,
        /lock_mutation_authority_tx\s*\(/,
        /revalidate_mutation_admission_tx\s*\(/,
      ],
    },
  ],
  // The tool-call admission. Same sequence on a pool-owned transaction, scoped
  // SCOPE_TOOLS, committed before the catalog dispatch it guards.
  [
    "admit_call_tool",
    {
      site: "src/company_os/tool_catalog.rs",
      params: [/&\s*ConsoleState/],
      body: [
        /pool\s*\.\s*begin\s*\(/,
        /lock_mutation_authority_tx\s*\(/,
        /revalidate_mutation_admission_tx\s*\(/,
      ],
    },
  ],
  // Fixed Mac workspace baseline self-test. Same sequence on its own tenant
  // transaction, scoped SCOPE_TASKS, before the owner check and run claim.
  [
    "admit",
    {
      site: "src/company_os/workspace_baseline/store.rs",
      params: [/&\s*PgPool/],
      body: [
        /\bbegin_tenant_transaction\s*\(\s*pool\s*,\s*company_id\s*\)/,
        /\block_mutation_authority_tx\s*\(\s*&mut\s+tx\s*,\s*company_id\s*,\s*super::super::work_package_governance::SCOPE_TASKS\s*,?\s*\)/,
        /\brevalidate_mutation_admission_envelope_tx\s*\(\s*&mut\s+tx\s*,\s*headers\s*,\s*admission\s*,\s*super::super::work_package_governance::SCOPE_TASKS\s*,?\s*\)/,
      ],
    },
  ],
]);
for (const [name, expected] of POOL_OWNED_REVALIDATION_HELPERS) {
  // A test-only helper in another file may share the same name; bind the
  // reviewed production helper to its complete source identity, not to global
  // name uniqueness.
  const entry = [...functionEntries.values()].find(
    (candidate) => candidate.name === name && relative(root, candidate.file) === expected.site,
  );
  const missing = entry
    ? [
        ...expected.params.filter((pattern) => !pattern.test(entry.fn.params)),
        ...expected.body.filter((pattern) => !pattern.test(entry.fn.body)),
      ].map(String)
    : ["definition at the reviewed site"];
  if (
    expected.guard &&
    (!lockingHelpers.has(expected.guard) || !revalidationHelpers.has(expected.guard))
  ) {
    missing.push(`${expected.guard} reviewed for lock and revalidation`);
  }
  if (missing.length > 0) {
    classificationErrors.push(
      "pool-owned revalidation helper no longer owns its transaction, lock and revalidation: " +
        `${name} (missing ${missing.join(", ")})`,
    );
  } else {
    revalidationHelpers.add(name);
    revalidationClassOf.set(name, "pool-owned-generic");
    if (expected.guard) lockingHelpers.add(name);
  }
}
// A wrapper whose whole job is to call one reviewed pool-owned helper and
// reshape its result. It is credited for the lock and the revalidation ONLY
// because the delegate already was, and only while its body still makes that
// exact call: the wrapper must call the delegate, must not open a transaction
// or lock anything itself (that would be a second, unreviewed sequence hiding
// behind a reviewed name), and the delegate must have passed its own check
// above in this same run.
const REVIEWED_DELEGATING_ADMISSION_WRAPPERS = new Map([
  [
    "tools_mutation_tx",
    {
      site: "src/company_os/world_http.rs",
      delegate: "tools_mutation_tx_for_task",
    },
  ],
  [
    "human_decision_tx",
    {
      site: "src/company_os/world_http.rs",
      delegate: "human_decision_tx_for_task",
    },
  ],
  [
    "review_candidate",
    {
      site: "src/company_os/memory_review.rs",
      delegate: "review_candidate_tx",
    },
  ],
  [
    "admitted_task_company_context",
    {
      site: "src/company_os/http_worker.rs",
      delegate: "admitted_task_company_context_inner",
    },
  ],
]);
for (const [name, expected] of REVIEWED_DELEGATING_ADMISSION_WRAPPERS) {
  const entry = [...functionEntries.values()].find(
    (candidate) => candidate.name === name && relative(root, candidate.file) === expected.site,
  );
  const callsDelegate =
    Boolean(entry) && new RegExp(`\\b${expected.delegate}\\s*\\(`).test(entry.fn.body);
  const ownsNothing =
    Boolean(entry) &&
    !/(begin_tenant_transaction|\.begin\s*\(|lock_mutation_authority|revalidate_mutation_admission)/.test(
      entry.fn.body,
    );
  const delegateReviewed =
    revalidationHelpers.has(expected.delegate) && lockingHelpers.has(expected.delegate);
  if (!entry || !callsDelegate || !ownsNothing || !delegateReviewed) {
    classificationErrors.push(
      `delegating admission wrapper no longer delegates wholesale to its reviewed helper: ${name} ` +
        `(${[
          ...(entry ? [] : ["definition at the reviewed site"]),
          ...(callsDelegate ? [] : [`call to ${expected.delegate}`]),
          ...(ownsNothing ? [] : ["no transaction, lock or revalidation of its own"]),
          ...(delegateReviewed ? [] : [`${expected.delegate} reviewed for lock and revalidation`]),
        ].join(", ")})`,
    );
  } else {
    revalidationHelpers.add(name);
    revalidationClassOf.set(name, `delegates-to:${expected.delegate}`);
    lockingHelpers.add(name);
  }
}
// Route handlers are excluded: a handler-owned route takes the lock itself by
// design, and the registry already binds it. What matters here is a SHARED
// GUARD — a non-handler function several routes reach — because that is the
// shape the name list misses and the deadlock invariant cannot see through.
const handlerNames = new Set(rows.map((row) => row.handler));
const undiscoveredLockingHelpers = [...discoveredLockingHelpers]
  .filter((name) => !lockingHelpers.has(name) && !handlerNames.has(name))
  .sort();

// A shared guard that takes the lock on its family's behalf satisfies the lock requirement for
// every route reaching it, including across files. Defined once and used by both the binding
// check below and the deadlock invariant, so the two can never disagree about what "takes the
// lock" means.
const callsLockingHelper = (body) =>
  [...callNames(body)].some((helper) => lockingHelpers.has(helper));

// The global safe-mode transition is the sole mutation allowed to acquire the
// company authority lock without first applying the safe-mode overlay: it must
// be possible to disable containment while containment is active. Keep this a
// closed exception. A second production caller of the unchecked primitive is
// an authority bypass and fails the inventory.
const uncheckedAuthorityCallers = [...functionEntries.values()]
  .filter((entry) => /\block_mutation_authority_unchecked_tx\s*\(/.test(entry.fn.body))
  .map((entry) => `${relative(root, entry.file)}::${entry.name}`)
  .sort();
const expectedUncheckedAuthorityCallers = [
  "src/company_os/capability_home.rs::set_safe_mode",
  "src/company_os/http_ops.rs::lock_mutation_authority_tx",
];
if (
  JSON.stringify(uncheckedAuthorityCallers) !== JSON.stringify(expectedUncheckedAuthorityCallers)
) {
  classificationErrors.push(
    "unchecked mutation-authority lock callers changed: expected " +
      `${expectedUncheckedAuthorityCallers.join(", ")}, got ` +
      `${uncheckedAuthorityCallers.join(", ") || "<none>"}`,
  );
}

// The canonical revalidation is one implementation with two entry points: the
// envelope form is the implementation, and the tuple form the 200+ existing
// call sites use is a wrapper over it. Both count as canonical, but the tuple
// form is not trusted by name: it must still delegate to the envelope form, or
// a route calling it would be credited for a check that no longer runs.
const CANONICAL_REVALIDATION_HELPERS = [
  "revalidate_mutation_admission_envelope_tx",
  "revalidate_mutation_admission_tx",
];
// A handler-owned route that performs the revalidation INLINE rather than
// through a helper. The canonical helper demands a delegation for the scope;
// this route is admin-OR-delegated by design (hsm-5w6j), so it resolves the
// principal, refuses an unauthenticated one, builds the governance context
// and then applies its own owner/admin-or-delegated rule, all on the same
// transaction that took the lock. Each entry pins the statements that make
// that argument true; drop one and the route fails the gate again.
const REVIEWED_INLINE_REVALIDATION_HANDLERS = new Map([
  // State-first prepare and settle keep their authority lock through the
  // transaction-taking state mutation and actor-bound governance receipt.
  // The former pool-owned `authorize` helper committed too early; these route
  // handlers now own the whole atomic boundary directly.
  [
    "prepare_turn",
    {
      site: "src/company_os/state_first_runtime/http.rs",
      body: [
        /begin_tenant_transaction\s*\(/,
        /lock_mutation_authority_tx\s*\(/,
        /revalidate_mutation_admission_tx\s*\(/,
        /prepare_turn_tx\s*\(/,
        /record_state_first_receipt_tx\s*\(/,
        /tx\s*\.\s*commit\s*\(/,
      ],
    },
  ],
  [
    "settle_turn",
    {
      site: "src/company_os/state_first_runtime/http.rs",
      body: [
        /begin_tenant_transaction\s*\(/,
        /lock_mutation_authority_tx\s*\(/,
        /revalidate_mutation_admission_tx\s*\(/,
        /settle_turn_tx\s*\(/,
        /record_state_first_receipt_tx\s*\(/,
        /tx\s*\.\s*commit\s*\(/,
      ],
    },
  ],
  [
    "promote_memory_to_canonical",
    {
      site: "src/company_os/canonical_promotion.rs",
      body: [
        /resolve_principal_tx\s*\(/,
        /auth\.is_none\(\)/,
        /governance_context_tx\s*\(/,
        /lower\(role\) IN \('owner','admin'\)/,
      ],
    },
  ],
]);
const inlineRevalidationReviewed = (row) => {
  const expected = REVIEWED_INLINE_REVALIDATION_HANDLERS.get(row.handler);
  if (!expected || (row.handler_file ?? row.file) !== expected.site) return false;
  const defs = defsByFile.get(join(root, expected.site));
  const fn = defs.get(row.handler);
  return Boolean(fn) && expected.body.every((pattern) => pattern.test(fn.body));
};
{
  const tupleForm = [...functionEntries.values()].find(
    (entry) =>
      entry.name === "revalidate_mutation_admission_tx" &&
      relative(root, entry.file) === "src/company_os/http_ops.rs",
  );
  if (!tupleForm || !/\brevalidate_mutation_admission_envelope_tx\s*\(/.test(tupleForm.fn.body)) {
    classificationErrors.push(
      "revalidate_mutation_admission_tx no longer delegates to revalidate_mutation_admission_envelope_tx; " +
        "the two canonical revalidation entry points have diverged",
    );
  }
}
for (const row of handlerOwnedRoutes) {
  const evidenceFile = row.handler_file ?? row.file;
  const defs = defsByFile.get(join(root, evidenceFile));
  const fn = defs.get(row.handler);
  // Follow scoped request/transaction delegates transitively, including parent
  // imports used by child codecs. Pool helpers
  // are credited separately by their reviewed transaction/lock/revalidation proof.
  const delegates = [];
  const pending = fn ? [{ file: join(root, evidenceFile), fn }] : [];
  const seen = new Set([`${evidenceFile}::${row.handler}`]);
  while (pending.length > 0) {
    const caller = pending.pop();
    for (const call of freeFunctionCalls(caller.fn.body)) {
      const entry = resolveFunction(caller.file, call.expression);
      if (!entry) continue;
      const name = `${relative(root, entry.file)}::${entry.name}`;
      const candidate = entry.fn;
      if (seen.has(name)) continue;
      if (
        !(/Transaction\s*<'?_?/.test(candidate.params) || /\bConsoleState\b/.test(candidate.params))
      )
        continue;
      seen.add(name);
      delegates.push([name, candidate]);
      pending.push(entry);
    }
  }
  const provides = (evidence) =>
    Boolean(fn?.body.includes(evidence)) ||
    delegates.some(([, candidate]) => candidate.body.includes(evidence));
  const isSafeModeTransition =
    row.method === "POST" &&
    row.path === "/api/company/companies/:company_id/capability-home/safe-mode" &&
    row.handler === "set_safe_mode";
  const takesLock =
    hasAuthorityLock(fn?.body ?? "") ||
    delegates.some(([, candidate]) => hasAuthorityLock(candidate.body)) ||
    callsLockingHelper(fn?.body ?? "") ||
    delegates.some(([, candidate]) => callsLockingHelper(candidate.body)) ||
    (isSafeModeTransition && provides("lock_mutation_authority_unchecked_tx"));
  if (!takesLock) {
    classificationErrors.push(
      "handler-owned admission route does not take the canonical authority lock: " +
        `${row.method} ${row.path} ${row.handler}`,
    );
  }
  const revalidatesInTransaction =
    CANONICAL_REVALIDATION_HELPERS.some((helper) => provides(`${helper}(`)) ||
    [...revalidationHelpers].some((helper) => provides(`${helper}(`)) ||
    inlineRevalidationReviewed(row);
  if (!revalidatesInTransaction) {
    classificationErrors.push(
      "handler-owned admission route does not revalidate in its own transaction: " +
        `${row.method} ${row.path} ${row.handler}`,
    );
  }
}
// The inverse invariant, and a deadlock rather than a mere weakening if it is violated: an
// UNREGISTERED route still has the central guard holding the company advisory lock in its own
// transaction across `next.run`. A handler that then takes the same lock in its own transaction
// blocks on the guard forever. So taking the lock and being registered must go together.
for (const row of rows.filter(
  (candidate) => !matchesHandlerOwned(candidate.method, candidate.path),
)) {
  const evidenceFile = row.handler_file ?? row.file;
  const defs = defsByFile.get(join(root, evidenceFile));
  const fn = defs.get(row.handler);
  if (!fn) continue;
  // A route reaches the lock directly, through a same-file delegate, or by calling one of the
  // shared guards that take the lock on their family's behalf. That last case is the one a
  // literal search misses: those helpers live in a different file from many of their callers, and
  // some callers reach them through a same-file impl function, so neither the direct check nor
  // the one-level same-file check sees the lock at all.
  const reaches =
    hasAuthorityLock(fn.body) ||
    callsLockingHelper(fn.body) ||
    [...defs.entries()].some(
      ([name, candidate]) =>
        name !== row.handler &&
        callNames(fn.body).has(name) &&
        (hasAuthorityLock(candidate.body) || callsLockingHelper(candidate.body)),
    );
  if (reaches) {
    classificationErrors.push(
      "route takes the canonical authority lock but is absent from the handler-owned registry, " +
        `so the central guard will deadlock against it: ${row.method} ${row.path} ${row.handler}`,
    );
  }
}
for (const key of classifications.keys()) {
  if (!usedClassifications.has(key)) classificationErrors.push(`stale classification: ${key}`);
}
for (const row of rows.filter(
  (candidate) => !candidate.route_scope_matched && !scopeExempt(candidate),
)) {
  classificationErrors.push(
    `mutation route has no explicit shared runtime scope rule: ${row.method} ${row.path} ${row.handler}`,
  );
}

for (const [key, entry] of functionEntries) {
  if (
    /governance_events/.test(entry.fn.body) &&
    /\.bind\(\s*&?body\.[A-Za-z0-9_]*actor\b/.test(entry.fn.body)
  ) {
    classificationErrors.push(
      `caller-controlled receipt actor in ${relative(root, entry.file)}::${entry.name}`,
    );
  }
}

// Routes the central guard still holds a pooled connection and the company advisory lock across
// while the handler runs. That is the deadlock shape the handler-owned migration removes, so it
// is reported as a number to drive down rather than left invisible. A route escapes it by joining
// one of the two registries, or by being one of the lanes `specialized_or_bootstrap_mutation`
// excludes from the guard entirely (those never open a guard transaction at all).
const bypassBlock = admissionSource.slice(
  admissionSource.indexOf("fn specialized_or_bootstrap_mutation"),
);
const bypassBody = bypassBlock.slice(0, bypassBlock.indexOf("\n}"));
// Mirror of `specialized_or_bootstrap_mutation`, written out rather than reassembled from the
// literals it contains: the suffixes are only meaningful paired with their prefixes, and a naive
// "ends_with any of these" reading credits every `/reconcile` route in the tree as bypassed.
// These executor routes already authenticate in their own tenant transaction.
// Pin the runtime predicate and each live handler proof before crediting the bypass.
const worldExecutorFile = join(root, "src/company_os/http_ops/world_repair_admission.rs");
const worldExecutorDefinitions = functions(sources.get(worldExecutorFile) ?? "", true);
const worldExecutorPredicate = worldExecutorDefinitions?.get("world_repair_executor_route");
const worldExecutorUuid = worldExecutorDefinitions?.get("uuid_shape");
const expectedWorldExecutorLiterals = [
  "/api/company/companies/",
  "world",
  "repairs",
  "intake",
  "world",
  "repairs",
  "publication",
  "begin",
  "observe",
  "reconcile",
  "world",
  "repairs",
  "gates",
  "observe",
  "world",
  "repairs",
  "claim",
];
const predicateLiterals = [...(worldExecutorPredicate?.body ?? "").matchAll(/"([^"]+)"/g)].map(
  (m) => m[1],
);
const executorPredicateProven =
  bypassBody.includes("world_repair_executor_route(path)") &&
  JSON.stringify(predicateLiterals) === JSON.stringify(expectedWorldExecutorLiterals) &&
  /parts\.first\(\)\.is_none_or\(\|company\| !uuid_shape\(company\)\)/.test(
    worldExecutorPredicate?.body ?? "",
  ) &&
  worldExecutorPredicate?.body.match(/uuid_shape\(/g)?.length === 4 &&
  /_\s*=>\s*false/.test(worldExecutorPredicate?.body ?? "") &&
  /value\.len\(\) == 36/.test(worldExecutorUuid?.body ?? "") &&
  /matches!\(index, 8 \| 13 \| 18 \| 23\)/.test(worldExecutorUuid?.body ?? "") &&
  /byte == b'-'/.test(worldExecutorUuid?.body ?? "") &&
  /byte\.is_ascii_hexdigit\(\)/.test(worldExecutorUuid?.body ?? "");
if (!executorPredicateProven) {
  classificationErrors.push(
    "world repair executor bypass differs from its reviewed exact UUID/path predicate",
  );
}
const worldExecutorBoundaries = classificationDocument.world_repair_executor_boundaries ?? [];
const expectedWorldExecutorPaths = [
  "/api/company/companies/:company_id/world/repairs/intake",
  ...[
    "claim",
    "gates/observe",
    "publication/begin",
    "publication/observe",
    "publication/reconcile",
  ].map((suffix) => `/api/company/companies/:company_id/world/repairs/:episode_id/${suffix}`),
];
if (
  JSON.stringify(worldExecutorBoundaries.map((entry) => entry.path).sort()) !==
  JSON.stringify([...expectedWorldExecutorPaths].sort())
) {
  classificationErrors.push(
    "world repair executor boundary manifest must name exactly the six reviewed routes",
  );
}
const executorDefinitions = defsByFile.get(join(root, "src/company_os/bead_outbox.rs"));
const executorCredential = functions(
  sources.get(join(root, "src/company_os/bead_outbox.rs")) ?? "",
  true,
).get("trusted_executor_for_company");
const executorAuthentication = executorDefinitions?.get("authenticate_executor_tx");
const executorAuthorityProven =
  revalidationHelpers.has("authenticate_executor_tx") &&
  /if !trusted_executor\(headers\)/.test(executorCredential?.body ?? "") &&
  /HSM_BEADS_OUTBOX_EXECUTOR_COMPANY_ID/.test(executorCredential?.body ?? "") &&
  /== Some\(company_id\)/.test(executorCredential?.body ?? "") &&
  /if !trusted_executor_for_company\(headers, company_id\)/.test(
    executorAuthentication?.body ?? "",
  ) &&
  /require_company_agent_principal_tx\(tx, company_id, headers\)\.await/.test(
    executorAuthentication?.body ?? "",
  );
for (const boundary of worldExecutorBoundaries) {
  const row = rows.find((row) => row.method === "POST" && row.path === boundary.path);
  const definitions = defsByFile.get(join(root, boundary.site));
  const handler = definitions?.get(boundary.handler);
  const transactionHandler = definitions?.get(boundary.transaction_handler);
  const delegateProven =
    boundary.handler === boundary.transaction_handler ||
    new RegExp(`\\b${boundary.transaction_handler}\\s*\\(`).test(handler?.body ?? "");
  const evidenceProven = (boundary.evidence ?? []).every((evidence) =>
    transactionHandler?.body.includes(evidence),
  );
  const constructor = boundary.transaction_constructor
    ? definitions?.get(boundary.transaction_constructor)
    : null;
  const ownsTransaction = constructor
    ? transactionHandler?.body.includes(`${boundary.transaction_constructor}(&st, c, &h).await?`) &&
      /begin_tenant_transaction\s*\(/.test(constructor.body) &&
      /authenticate_executor_tx\(&mut tx, c, h\)/.test(constructor.body) &&
      /Ok\(\(tx, actor\)\)/.test(constructor.body)
    : /begin_tenant_transaction\s*\(/.test(transactionHandler?.body ?? "");
  const repairAuth = defsByFile
    .get(join(root, "src/company_os/world_repairs/publication.rs"))
    ?.get("authenticate_repair_executor_tx");
  const wrappedAuthProven = /authenticate_executor_tx\(tx, c, h\)\.await/.test(
    repairAuth?.body ?? "",
  );
  const authenticates =
    constructor ||
    /authenticate_executor_tx\(&mut tx, c, &h\)/.test(transactionHandler?.body ?? "") ||
    (wrappedAuthProven &&
      /authenticate_repair_executor_tx\(\s*&?st, &mut tx, c, &?h\)/.test(
        transactionHandler?.body ?? "",
      ));
  if (
    !row ||
    row.handler !== boundary.handler ||
    row.handler_file !== boundary.site ||
    !delegateProven ||
    !ownsTransaction ||
    !authenticates ||
    !executorAuthorityProven ||
    !Array.isArray(boundary.evidence) ||
    boundary.evidence.length === 0 ||
    !evidenceProven
  ) {
    classificationErrors.push(
      `world repair executor transaction authority is not proven: ${boundary.path}`,
    );
  }
}
const worldRepairExecutorRoute = (path) =>
  executorPredicateProven && expectedWorldExecutorPaths.includes(path);

const guardBypassed = (path) =>
  worldRepairExecutorRoute(path) ||
  !reachesCentralAdmission(path) ||
  path === "/api/company/companies" ||
  // A company with no usable owner/admin credential self-issues its first owner token here,
  // so this lane predates any principal the guard could admit.
  path.endsWith("/work-packages/principal-tokens") ||
  path === "/api/company/import" ||
  path === "/api/company/onboarding/apply" ||
  path === "/api/company/onboarding/draft" ||
  path === "/api/company/passports" ||
  // NOT `startsWith`. The runtime bypasses the Passport session itself, its evidence
  // collection, and one evidence item — three exact shapes, counted by segment. A prefix
  // here credited `/api/company/passports/*/import-review` as bypassed when the runtime
  // does not bypass it, which is the "wrongly counted as safe" direction this mirror
  // exists to prevent: those two routes DO open a guard transaction and DO hold it.
  (path.startsWith("/api/company/passports/") &&
    (() => {
      const suffix = path.slice("/api/company/passports/".length);
      const segments = suffix.split("/").length;
      return segments === 1 || (segments === 2 && suffix.endsWith("/evidence")) || segments === 3;
    })()) ||
  path === "/api/company/task-handoffs/actions/verify" ||
  path === "/api/company/telemetry/v1/ingest" ||
  // CLI refresh/status/logout authenticate an isolated `companyos-cli-*` principal inside
  // their own handler transaction from a keychain-held rotating token, so they never open a
  // guard transaction to hold.
  path.startsWith("/api/company/cli-auth/") ||
  // Outside-agent OAuth authenticates PKCE-bound single-use codes and rotating refresh tokens
  // of an isolated `agent-app-*` principal inside its own handler transaction.
  path.startsWith("/api/company/agent-app-auth/") ||
  // Human-access routes authenticate a server-held device key inside their own
  // handler transaction (owner-only routes additionally verify a live company
  // principal there), so they never open a guard transaction to hold.
  path.startsWith("/api/company/human-access/") ||
  path.includes("/human-access/") ||
  // Customer personal-agent routes authenticate inside their own handler transaction: an
  // owner/admin principal for `/admin/*`, the OAuth secrets themselves for `/oauth/*`.
  (path.startsWith("/api/company/companies/") && path.includes("/customer-agent/")) ||
  path.startsWith("/api/company/webhooks/triggers/") ||
  (path.includes("/runtime/daemons/") &&
    (path.endsWith("/heartbeat") || path.endsWith("/deregister"))) ||
  path.endsWith("/runtime/daemons/register") ||
  // The Beads executor lane, including the enrolled worker's heartbeat and its own
  // enrollment/refresh calls (hsm-r1bi), authenticates the executor credential in-handler.
  (path.includes("/beads/outbox/") &&
    (path.endsWith("/begin") ||
      path.endsWith("/observe") ||
      path.endsWith("/reconcile") ||
      path.endsWith("/beads/outbox/heartbeat") ||
      path.endsWith("/beads/outbox/enrollment/request") ||
      path.endsWith("/beads/outbox/enrollment/redeem") ||
      path.endsWith("/beads/outbox/enrollment/refresh")));
// A mirror silently drifts when the runtime predicate gains a lane, and the drift shows up as a
// route wrongly counted as still-guarded or wrongly counted as safe. Pin it to the literals.
const EXPECTED_BYPASS_LITERALS = [
  "/api/company/companies",
  "/work-packages/principal-tokens",
  "/api/company/import",
  "/api/company/onboarding/apply",
  "/api/company/onboarding/draft",
  "/api/company/passports",
  "/api/company/passports/",
  "/evidence",
  "/api/company/task-handoffs/actions/verify",
  "/api/company/telemetry/v1/ingest",
  "/api/company/cli-auth/",
  "/api/company/agent-app-auth/",
  "/api/company/human-access/",
  "/human-access/",
  "/api/company/companies/",
  "/customer-agent/",
  "/api/company/webhooks/triggers/",
  "/runtime/daemons/",
  "/heartbeat",
  "/deregister",
  "/runtime/daemons/register",
  "/beads/outbox/",
  "/begin",
  "/observe",
  "/reconcile",
  "/beads/outbox/heartbeat",
  "/beads/outbox/enrollment/request",
  "/beads/outbox/enrollment/redeem",
  "/beads/outbox/enrollment/refresh",
];
const actualBypassLiterals = [...bypassBody.matchAll(/"([^"]+)"/g)].map((m) => m[1]);
if (actualBypassLiterals.length === 0) {
  classificationErrors.push("specialized/bootstrap guard bypass list could not be parsed");
} else if (
  actualBypassLiterals.length !== EXPECTED_BYPASS_LITERALS.length ||
  actualBypassLiterals.some((literal) => !EXPECTED_BYPASS_LITERALS.includes(literal))
) {
  classificationErrors.push(
    "specialized_or_bootstrap_mutation changed; update the guard-bypass mirror used to measure " +
      `guard_held_across_handler: ${JSON.stringify(actualBypassLiterals)}`,
  );
}
const matchesNonMutating = (method, path) =>
  nonMutatingPatterns.some((entry) => matchesPattern(entry, method, path));
const guardHeldRoutes = rows.filter(
  (row) =>
    !guardBypassed(row.path) &&
    !matchesHandlerOwned(row.method, row.path) &&
    !matchesNonMutating(row.method, row.path),
);

// Lock lifetime is validated, not merely reported. A count that only ever appears in the summary
// cannot fail, so it would not have caught the guard being re-held across a handler. Exact match
// in both directions: a rise reintroduces the deadlock, and a fall has to be written down so the
// ratchet tightens rather than leaving silent slack for a future regression to hide in.
const guardHeldBaseline = classificationDocument.guard_held_across_handler_baseline;
if (typeof guardHeldBaseline !== "number") {
  classificationErrors.push(
    "guard_held_across_handler_baseline is missing from the classification document",
  );
} else if (guardHeldRoutes.length > guardHeldBaseline) {
  classificationErrors.push(
    `lock lifetime regressed: ${guardHeldRoutes.length} routes now hold the central guard across ` +
      `their handler, above the recorded baseline of ${guardHeldBaseline}. Newly guard-held: ` +
      guardHeldRoutes
        .slice(0, 5)
        .map((row) => `${row.method} ${row.path}`)
        .join(", "),
  );
} else if (guardHeldRoutes.length < guardHeldBaseline) {
  classificationErrors.push(
    `lock lifetime improved to ${guardHeldRoutes.length} routes but the baseline still says ` +
      `${guardHeldBaseline}; lower guard_held_across_handler_baseline in ` +
      "config/company-os-mutation-auth-classifications.json so the ratchet holds the new floor",
  );
}

const allowedException = (row) =>
  [
    "read_only_operation",
    "refusal_only_operation",
    "specialized_auth",
    "transport_bootstrap",
    "external_effect_no_db_mutation",
  ].includes(row.classification);
const reviewRequired = rows.filter(
  (row) => !row.principal_guard && !row.central_admission && !allowedException(row),
);
// Reaching middleware is not taking its lock: device/executor lanes bypass it.
const centralGuardOnly = rows.filter(
  (row) =>
    row.central_preflight &&
    !guardBypassed(row.path) &&
    !row.principal_guard &&
    !allowedException(row),
);
const classifiedExceptions = rows.filter((row) => allowedException(row));
const output = {
  schema: "hsm.company-os-mutation-auth-inventory.v2",
  summary: {
    mutation_routes: rows.length,
    principal_guarded: rows.filter((row) => row.principal_guard).length,
    central_admission_guarded: rows.filter((row) => row.central_admission && !row.classification)
      .length,
    central_lock_guard_only: centralGuardOnly.length,
    classified_exceptions: classifiedExceptions.length,
    guard_held_across_handler: guardHeldRoutes.length,
    // Helpers that reach the authority lock but are absent from the
    // hand-maintained equivalents list. Every one is a shared guard the
    // deadlock invariant cannot currently see through.
    undiscovered_locking_helpers: undiscoveredLockingHelpers.length,
    review_required: reviewRequired.length,
    global_object_id_review: reviewRequired.filter((row) => row.object_id_route).length,
    classification_errors: classificationErrors.length,
    wildcard_scope_routes: rows.filter((row) => row.route_scope === "*").length,
    unmatched_scope_routes: rows.filter((row) => !row.route_scope_matched && !scopeExempt(row))
      .length,
  },
  classification_errors: classificationErrors,
  undiscovered_locking_helpers: undiscoveredLockingHelpers,
  reviewed_locking_helpers: [...REVIEWED_LOCKING_HELPER_SITES].map(([name, sites]) => ({
    name,
    sites,
  })),
  classified_exceptions: classifiedExceptions,
  review_required: reviewRequired,
  // The membership behind `guard_held_across_handler`, not just its size. The
  // count is a ratchet target that has to reach zero, and a number with no
  // members cannot be worked: every agent driving it down was re-deriving this
  // list by hand from the registries. Grouped by handler file, because routes
  // migrate as families sharing one guard helper, not one at a time.
  guard_held_across_handler_routes: guardHeldRoutes
    .map((row) => ({
      method: row.method,
      path: row.path,
      handler: row.handler,
      handler_file: row.handler_file ?? row.file,
    }))
    .sort((a, b) => a.handler_file.localeCompare(b.handler_file) || a.path.localeCompare(b.path)),
  routes: process.argv.includes("--all") ? rows : undefined,
};
const renderedOutput = process.argv.includes("--summary")
  ? {
      schema: output.schema,
      summary: output.summary,
      classification_errors: output.classification_errors,
      central_lock_guard_only_routes: centralGuardOnly.map(
        (row) => `${row.method} ${row.path} -> ${row.handler}`,
      ),
      unmatched_scope_routes: rows
        .filter((row) => !row.route_scope_matched && !scopeExempt(row))
        .map((row) => `${row.method} ${row.path} -> ${row.handler}`),
      review_required_by_file: Object.entries(
        reviewRequired.reduce((grouped, row) => {
          grouped[row.handler_file ?? row.file] = (grouped[row.handler_file ?? row.file] ?? 0) + 1;
          return grouped;
        }, {}),
      )
        .sort((a, b) => b[1] - a[1])
        .map(([file, routes]) => ({
          file,
          routes,
          handlers: reviewRequired
            .filter((row) => (row.handler_file ?? row.file) === file)
            .map((row) => `${row.method} ${row.path} -> ${row.handler}`),
        })),
    }
  : output;
process.stdout.write(`${JSON.stringify(renderedOutput, null, 2)}\n`);
if (
  process.argv.includes("--check") &&
  (reviewRequired.length > 0 ||
    centralGuardOnly.length > 0 ||
    classificationErrors.length > 0 ||
    undiscoveredLockingHelpers.length > 0)
) {
  process.exitCode = 1;
}
