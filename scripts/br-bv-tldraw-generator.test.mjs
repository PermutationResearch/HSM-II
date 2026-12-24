import assert from "node:assert/strict";
import { execFile, spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);

function run(command, args, env = {}) {
  const result = spawnSync(command, args, {
    cwd: process.cwd(),
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
    env: { ...process.env, ...env },
  });
  assert.equal(result.status, 0, result.stderr);
  return result.stdout;
}

function activeIssues() {
  const allEnvelope = JSON.parse(
    run("br", ["--no-auto-flush", "--no-auto-import", "list", "--all", "--json"]),
  );
  return (allEnvelope.issues ?? allEnvelope).filter((issue) => issue.status !== "closed");
}

// Each report takes seconds to make and none depends on another, so all three start at once.
function generate(script, env) {
  const child = execFileAsync("node", [script], {
    maxBuffer: 32 * 1024 * 1024,
    env: { ...process.env, HSM_CONSOLE_URL: "", HSM_COMPANY_ID: "", ...env },
  }).then(({ stdout }) => stdout);
  // The test that awaits the report is the one that fails.
  child.catch(() => {});
  return child;
}
const envelope = generate("scripts/generate-br-bv-decision-envelope.mjs");
const offlinePayload = generate("scripts/generate-br-bv-tldraw-payload.mjs");
const linkedPayload = generate("scripts/generate-br-bv-tldraw-payload.mjs", {
  HSM_COMPANY_CONSOLE_URL: "http://127.0.0.1:3050",
});

function payloadModel(payload) {
  const match = payload.match(/const model = (.*)\nconst previousModel/);
  assert.ok(match, "payload must embed its control-map model");
  return JSON.parse(match[1]);
}

function center(card) {
  return { x: card.x + card.w / 2, y: card.y + card.h / 2 };
}

function reachablePairs(ids, edges) {
  const outgoing = new Map([...ids].map((id) => [id, []]));
  for (const edge of edges) outgoing.get(edge.from)?.push(edge.to);
  const pairs = [];
  for (const source of ids) {
    const seen = new Set();
    const pending = [...(outgoing.get(source) ?? [])];
    while (pending.length) {
      const target = pending.pop();
      if (seen.has(target)) continue;
      seen.add(target);
      pending.push(...(outgoing.get(target) ?? []));
    }
    for (const target of seen) pairs.push(`${source}->${target}`);
  }
  return pairs.sort();
}

function segmentIntersectsRect(start, end, rect) {
  let lower = 0;
  let upper = 1;
  const dx = end.x - start.x;
  const dy = end.y - start.y;
  for (const [direction, distance] of [
    [-dx, start.x - rect.x],
    [dx, rect.x + rect.w - start.x],
    [-dy, start.y - rect.y],
    [dy, rect.y + rect.h - start.y],
  ]) {
    if (direction === 0) {
      if (distance < 0) return false;
      continue;
    }
    const ratio = distance / direction;
    if (direction < 0) lower = Math.max(lower, ratio);
    else upper = Math.min(upper, ratio);
    if (lower > upper) return false;
  }
  return true;
}

function orientation(a, b, c) {
  const cross = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
  return Math.abs(cross) < 0.001 ? 0 : Math.sign(cross);
}

function pointOnSegment(a, b, point) {
  return (
    point.x >= Math.min(a.x, b.x) &&
    point.x <= Math.max(a.x, b.x) &&
    point.y >= Math.min(a.y, b.y) &&
    point.y <= Math.max(a.y, b.y)
  );
}

function connectorsConflict(left, right) {
  if ([left.from, left.to].some((id) => id === right.from || id === right.to)) return true;
  const abc = orientation(left.start, left.end, right.start);
  const abd = orientation(left.start, left.end, right.end);
  const cda = orientation(right.start, right.end, left.start);
  const cdb = orientation(right.start, right.end, left.end);
  if (abc !== abd && cda !== cdb) return true;
  return (
    (abc === 0 && pointOnSegment(left.start, left.end, right.start)) ||
    (abd === 0 && pointOnSegment(left.start, left.end, right.end)) ||
    (cda === 0 && pointOnSegment(right.start, right.end, left.start)) ||
    (cdb === 0 && pointOnSegment(right.start, right.end, left.end))
  );
}

test("decision envelope separates graph importance, claimability, evidence, and authority", async () => {
  const active = activeIssues();
  const model = JSON.parse(await envelope);

  assert.equal(model.schema, "hsm.operator.control-map.v1");
  assert.equal(model.decisions.length, active.length);
  assert.equal(model.coverage.br.active, active.length);
  assert.equal(model.lenses.portfolio.length, active.length);
  assert.ok(model.lenses.now.length >= 3 && model.lenses.now.length <= 7);
  assert.ok(model.lenses.criticalPath.length > model.lenses.now.length);
  assert.ok(model.coverage.bv.dataHash);
  assert.ok(model.sourceRevision);
  assert.ok(model.freshness.baseline.ageHours >= 0);
  assert.ok(model.freshness.baseline.commit);
  assert.equal(model.freshness.staleEvidenceCount, null);
  assert.ok(model.coverage.explanation.includes("graph-analyzed"));
  assert.equal(model.calibration.advisoryOnly, true);
  assert.equal(model.calibration.changesSelectorScore, false);
  assert.equal(model.capacity.status, "unavailable");
  assert.equal(model.capacity.advisoryOnly, true);
  assert.equal(model.capacity.recheckedAtExecution, true);
  assert.equal(model.operatorQueue.schema, "hsm.operator.queue-fallback.v1");
  assert.equal(model.operatorQueue.executableNow, model.operatorQueue.counts.ready);
  assert.deepEqual(model.lenses.capacity, []);
  assert.deepEqual(model.lenses.learning, []);

  for (const issue of active) {
    const decision = model.decisions.find((candidate) => candidate.issue.id === issue.id);
    assert.ok(decision, `missing decision envelope for ${issue.id}`);
    assert.equal(decision.schema, "hsm.operator.decision-envelope.v1");
    assert.equal(decision.issue.title, issue.title);
    assert.equal(typeof decision.claimability.graphImportant, "boolean");
    assert.equal(typeof decision.claimability.brReady, "boolean");
    assert.equal(typeof decision.claimability.executableNow, "boolean");
    assert.ok(
      ["ready", "needs_setup", "running", "needs_human", "blocked", "reconcile"].includes(
        decision.operator.state,
      ),
    );
    assert.ok(decision.operator.primaryReasonCode);
    assert.ok(decision.claimability.capacityStatus);
    assert.match(decision.claimability.authority, /canonical admission/);
    assert.ok(decision.br.gates.status);
    assert.ok(["observed", "not_observed", "unavailable"].includes(decision.outcomes.status));
    assert.ok(decision.execution.status);
    assert.match(decision.execution.authority, /Company OS receipts are authoritative/);
    assert.ok(decision.verdict.text.includes(issue.id));
    assert.match(decision.handoffs.inspect, /^br .* show /);
    assert.match(decision.handoffs.gates, /^br .* gate list /);
  }

  assert.ok(model.edges.every((edge) => edge.type === "active_prerequisite"));
  assert.ok(Array.isArray(model.displayEdges));
  assert.equal(model.displayReduction.authority, "presentation_only");
  assert.equal(model.displayReduction.authoritativeEdges, model.edges.length);
  assert.ok(model.displayEdges.length <= model.edges.length);
  assert.ok(model.coverage.brOnly.every((item) => item.reason));
  assert.ok(model.coverage.bvOnly.every((item) => item.reason));
});

test("BR/BV projection requests linked-Bead admission scope", () => {
  const source = readFileSync("scripts/generate-br-bv-decision-envelope.mjs", "utf8");
  assert.match(source, /linked_beads_only[^\n]*true/);
});

test("tldraw payload creates five lenses, a Signifier dossier, and guarded refresh", async () => {
  const active = activeIssues();
  const payload = await offlinePayload;

  const AsyncFunction = Object.getPrototypeOf(async function () {}).constructor;
  assert.doesNotThrow(
    () => new AsyncFunction("editor", "helpers", "window", "document", "navigator", payload),
  );

  const model = payloadModel(payload);
  assert.deepEqual(
    model.boards.map((board) => board.id),
    ["now", "critical", "portfolio", "capacity", "learning"],
  );
  assert.equal(model.capacity.status, "unavailable");
  assert.deepEqual(model.lenses.capacity, []);
  assert.deepEqual(model.lenses.learning, []);

  const critical = model.boards.find((board) => board.id === "critical");
  const criticalIds = new Set(critical.cards.map((item) => item.decisionId));
  const filteredAuthoritativeEdges = model.edges.filter(
    (edge) => criticalIds.has(edge.from) && criticalIds.has(edge.to),
  );
  assert.equal(critical.displayReduction.derivedAfterFiltering, true);
  assert.deepEqual(
    reachablePairs(criticalIds, critical.displayEdges),
    reachablePairs(criticalIds, filteredAuthoritativeEdges),
  );

  for (const issue of active) {
    assert.ok(payload.includes(issue.id), `missing active bead ${issue.id}`);
    assert.ok(payload.includes(issue.title), `missing active title ${issue.id}`);
  }

  assert.match(payload, /hsm\.operator\.control-map\.v1/);
  assert.match(payload, /01  OPERATOR QUEUE/);
  assert.match(payload, /02  CRITICAL PATH/);
  assert.match(payload, /03  PORTFOLIO/);
  assert.match(payload, /04  CAPACITY/);
  assert.match(payload, /05  LEARNING/);
  assert.match(payload, /COVERAGE CONTRACT/);
  assert.match(payload, /FRESHNESS \+ DRIFT/);
  assert.match(payload, /Baseline age/);
  assert.match(payload, /stale evidence/);
  assert.match(payload, /CAPACITY SNAPSHOT/);
  assert.match(payload, /LEARNING LOOP  ·  SHADOW ONLY/);
  assert.match(payload, /OPERATOR QUEUE  ·  COMPANY OS/);
  assert.match(payload, /Admission decision/);
  assert.match(payload, /operatorStateTitle/);
  assert.match(payload, /operatorReason/);
  assert.match(payload, /Governed action status/);
  assert.match(payload, /receipt-visible governed action status/);
  assert.match(payload, /"Signifier"/);
  assert.match(payload, /document\.fonts\?\.check\('16px "Signifier"'\)/);
  assert.match(payload, /hsm-control-map-dossier/);
  assert.match(payload, /Changed since refresh/);
  assert.match(payload, /Owner \/ agent/);
  assert.match(payload, /decision\.flywheel\.requiredSkills/);
  assert.match(payload, /decision\.flywheel\.matchedSkills/);
  assert.match(payload, /decision\.execution\.receiptId/);
  assert.match(payload, /decision\.execution\.reconciliationRequired/);
  const payloadSource = readFileSync("scripts/generate-br-bv-tldraw-payload.mjs", "utf8");
  const envelopeSource = readFileSync("scripts/generate-br-bv-decision-envelope.mjs", "utf8");
  assert.match(envelopeSource, /\/admission-control\?\$\{admissionQuery\}/);
  assert.match(envelopeSource, /company_os\.admission_control\.v1/);
  assert.match(payloadSource, /const maxCardsPerAgent = 4/);
  assert.match(payloadSource, /\.slice\(0, maxCardsPerAgent\)/);
  assert.match(payloadSource, /envelope\.lenses\.learning \?\? \[\]\)\.slice\(0, 8\)/);
  assert.match(payloadSource, /const fit = decision\.flywheel\.capabilityFit/);
  assert.match(payloadSource, /Flywheel \$\{evidence\}\$\{fit\}/);
  assert.match(payload, /Claim \/ run/);
  assert.match(payload, /Why this task ranks here/);
  assert.match(payload, /Recommendation score  ·  /);
  assert.match(payload, /Task priority  ·  /);
  assert.match(payload, /Deadline urgency  ·  /);
  assert.match(payload, /Work unlocked  ·  /);
  assert.match(payload, /Time waiting  ·  /);
  assert.match(payload, /Previous failed runs  ·  /);
  assert.match(payload, /Current agent workload  ·  /);
  assert.match(payload, /Skill match  ·  /);
  assert.match(payload, /Autonomous execution  ·  /);
  assert.match(payload, /Company run capacity  ·  /);
  assert.match(payload, /Daily company budget  ·  /);
  assert.match(payload, /Monthly agent budget  ·  /);
  assert.match(
    payload,
    /Ranking only — Company OS checks authorization, capacity, budgets, dependencies, and gates before work starts\./,
  );
  assert.match(payload, /Outcome history/);
  assert.match(payload, /receipt-backed outcome history/);
  assert.match(payload, /Prepare governed claim in Console/);
  assert.match(payload, /Copy governed claim fallback/);
  assert.match(payload, /flywheel\/selection-decisions/);
  assert.match(payload, /prepare-claim/);
  assert.match(payload, /The canvas never writes directly to br or opens another document\./);
  assert.match(payload, /editor\.updateShapes\(/);
  assert.match(payload, /managedArrowIds/);
  assert.match(payload, /const arrowId = helpers\.createArrowBetweenShapes/);
  assert.doesNotMatch(payload, /editor\.getLastCreatedShape/);
  assert.match(payload, /id\.startsWith\('shape:br-bv-'\)/);
  assert.doesNotMatch(payload, /editor\.deleteShapes\(\[\.\.\.existing\]\)/);
  assert.match(payload, /for \(const edge of board\.connectors\)/);
  assert.match(payload, /createArrowBetweenShapes\(from, to, \{\}\)/);
  assert.doesNotMatch(payload, /createArrowBetweenShapes\([^\n]+toRichText/);
  assert.match(payload, /renderedActive: lensShapeIds\.get\('portfolio'\)\.size/);
  assert.match(payload, /lintCount: lintResult\.lints\.length/);
});

test("decision cockpit provides keyboard reduction, read-only simulation, history, and honest learning evidence", async () => {
  const payload = await linkedPayload;
  const model = payloadModel(payload);

  assert.equal(model.companyConsoleUrl, "http://127.0.0.1:3050");
  assert.equal(model.learning.evidenceLevel, "unavailable");
  assert.equal(model.learning.advisoryOnly, true);
  assert.equal(model.learning.changesSelectorScore, false);
  assert.equal(model.learning.recommendationRegret.status, "not_evaluable");
  assert.match(model.learning.recommendationRegret.reason, /no regret score is fabricated/);
  assert.match(payload, /Decision Inbox/);
  assert.match(payload, /INBOX  ⌘K/);
  assert.match(payload, /event\.metaKey \|\| event\.ctrlKey/);
  assert.match(payload, /event\.key === '4'.*focusLens\('capacity'\)/);
  assert.match(payload, /event\.key === '5'.*focusLens\('learning'\)/);
  assert.match(payload, /Search Bead, title, or label/);
  assert.match(payload, /\['changed', 'Changed'\]/);
  assert.match(payload, /READ-ONLY PREVIEW/);
  assert.match(payload, /Preview graph impact/);
  assert.match(payload, /localStorage\.setItem\(historyKey/);
  assert.match(payload, /hsm\.br-bv\.control-history\.v1/);
  assert.match(payload, /Recommendation regret: not evaluable/);
  assert.match(payload, /Counterfactual outcomes for unselected work are not observed/);
  assert.match(payload, /decisionInbox: true/);
});

test("Console claim handoff requires an explicit authenticated receipt-backed action", () => {
  const component = readFileSync(
    "web/company-console/app/components/workspace/FlywheelClaimHandoff.tsx",
    "utf8",
  );
  const issuesPage = readFileSync("web/company-console/app/workspace/issues/page.tsx", "utf8");

  assert.match(component, /fetch\("\/api\/governance-session"/);
  assert.match(component, /principalActive !== true/);
  assert.match(component, /flywheel\/selection-decisions/);
  assert.match(component, /queryOperatingContext\(apiBase, companyId, selection\.taskId\)/);
  assert.match(
    component,
    /claimWork\(\s*apiBase,\s*companyId,\s*selection\.taskId,\s*[^,]+,\s*offer,\s*selection\.decisionId,?\s*\)/,
  );
  assert.match(component, /It does not\s+directly mutate/);
  assert.match(component, /trusted executor must settle it/i);
  assert.doesNotMatch(component, /\bbr\s+(claim|close|update)\b/);
  assert.match(issuesPage, /handoffIntent === "prepare-claim"/);
  assert.match(component, /companyId === requestedCompanyId/);
  assert.match(issuesPage, /<FlywheelClaimHandoff/);
});

test("dependency connectors are confined to Critical Path and cannot cross cards or each other", async () => {
  const payload = await offlinePayload;
  const model = payloadModel(payload);
  const now = model.boards.find((board) => board.id === "now");
  const critical = model.boards.find((board) => board.id === "critical");
  const portfolio = model.boards.find((board) => board.id === "portfolio");

  assert.deepEqual(now.connectors, []);
  assert.deepEqual(portfolio.connectors, []);
  assert.ok(
    critical.connectors.length > 0,
    "Critical Path must retain visible dependency connectors",
  );

  const cardsById = new Map(critical.cards.map((card) => [card.decisionId, card]));
  const connectors = critical.connectors.map((edge) => {
    const from = cardsById.get(edge.from);
    const to = cardsById.get(edge.to);
    assert.ok(from && to, `connector endpoints must exist: ${edge.from} -> ${edge.to}`);
    return { ...edge, start: center(from), end: center(to) };
  });
  for (const connector of connectors) {
    for (const card of critical.cards) {
      if (card.decisionId === connector.from || card.decisionId === connector.to) continue;
      assert.equal(
        segmentIntersectsRect(connector.start, connector.end, card),
        false,
        `${connector.from} -> ${connector.to} crosses ${card.decisionId}`,
      );
    }
  }
  for (let left = 0; left < connectors.length; left += 1) {
    for (let right = left + 1; right < connectors.length; right += 1) {
      assert.equal(
        connectorsConflict(connectors[left], connectors[right]),
        false,
        "dependency connectors overlap or cross",
      );
    }
  }
});

test("canonical opener raises the exact populated tldraw document window", () => {
  const opener = readFileSync("scripts/open-br-bv-tldraw.sh", "utf8");
  assert.match(opener, /doc\.documentId === \$\{document_literal\}/);
  assert.match(opener, /shape:br-bv-now-title/);
  assert.match(opener, /focusOrder/);
  assert.match(opener, /AXRaise/);
  assert.ok(opener.indexOf("AXRaise") < opener.indexOf("set frontmost to true"));
  assert.match(opener, /window_index=\$\(\(focus_order \+ 1\)\)/);
  assert.match(opener, /fallback_doc=.*br-bv-ledger-map\.tldraw/);
  assert.match(opener, /Company OS is unavailable; opening the cached br\/bv board instead\./);
});

test("canonical opener bounds tldraw renderer growth without touching unrelated drawings", () => {
  const opener = readFileSync("scripts/open-br-bv-tldraw.sh", "utf8");

  assert.doesNotMatch(opener, /^\s*open -n/m);
  assert.match(opener, /allDisposable/);
  assert.match(opener, /item\.sentinel \|\| item\.shapeCount === 0/);
  assert.match(opener, /renderer_count.*expected_renderers/s);
  assert.match(opener, /restart_disposable_tldraw_session/);
  assert.match(opener, /HSM_TLDRAW_ENABLE_GPU/);
  assert.match(opener, /--disable-gpu/);
  assert.match(opener, /rss≈%sMB/);
});

test("canonical opener binds and synchronizes real Company OS Flywheel evidence without mutating br", () => {
  const opener = readFileSync("scripts/open-br-bv-tldraw.sh", "utf8");
  const sync = readFileSync("scripts/sync-br-bv-company-os.mjs", "utf8");

  assert.match(opener, /\.env\.br-bv\.local/);
  assert.match(opener, /company-os-up\.sh/);
  assert.match(opener, /sync-br-bv-company-os\.mjs/);
  assert.match(sync, /hsm-ii-control-plane/);
  assert.match(sync, /beads\/correlations/);
  assert.match(sync, /flywheel\/bead-evidence/);
  assert.match(sync, /capabilities: 'hsm-ii-engineering,rust,frontend-design/);
  assert.match(sync, /HSM_BEADS_OUTBOX_EXECUTOR_TOKEN/);
  assert.match(opener, /export HSM_FRONTIER_MAX_DISPATCH=0/);
  assert.match(sync, /external_system === 'hsm_auto'/);
  assert.match(sync, /disposition: 'deferred_to_authoritative_run_finalizer'/);
  assert.match(sync, /mirrorStateUpdatesDeferred/);
  assert.doesNotMatch(sync, /status: 'cancelled'/);
  assert.doesNotMatch(sync, /agent-runs\/\$\{run\.id\}/);
  assert.match(
    readFileSync("scripts/generate-br-bv-decision-envelope.mjs", "utf8"),
    /not in the current Flywheel recommendation set/,
  );
  assert.doesNotMatch(sync, /['"](?:claim|close|update)['"]/);
});
