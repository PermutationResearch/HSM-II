import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(ROOT, path), "utf8");
}

const CHART = "app/components/console/RunTimelineChart.tsx";
const RUN_DETAIL = "app/components/console/RunStoryEvidenceRail.tsx";
const RUNS_INDEX = "app/workspace/runs/page.tsx";
const RUNS_EXPLORER = "app/components/workspace/VerifiedRunExplorer.tsx";

/**
 * Surface contract for the time-proportional run views
 * (bead hsm-airflow-primitives-nwy.4).
 *
 * `scripts/run-timeline-model.test.mjs` proves the layout arithmetic. This file
 * pins how the components consume it — specifically that the rendering cannot
 * reintroduce the defect the bead exists to fix: an unmeasured event drawn as
 * though its width meant something.
 */

test("only measured spans bind a width; instants are markers", () => {
  const source = read(CHART);

  // The single width binding is guarded by the instant check, so an event with
  // no measured duration can never be handed a width.
  assert.match(
    source,
    /width:\s*isInstant\s*\?\s*undefined\s*:\s*`\$\{span\.widthPercent\}%`/,
    "span width must be suppressed for instants",
  );
  assert.match(source, /rotate-45/, "instants render as a distinct diamond marker, not a bar");
  assert.doesNotMatch(
    source,
    /width:\s*`\$\{span\.durationMs/,
    "width must come from the model's percent, never raw duration",
  );
});

test("every span is keyboard reachable and labelled for screen readers", () => {
  const source = read(CHART);

  assert.match(source, /<button/, "spans must be real buttons so the axis is keyboard navigable");
  assert.match(source, /type="button"/);
  assert.match(source, /aria-label=\{spanAriaLabel\(span, offsetMs\)\}/);
  assert.match(source, /function spanAriaLabel/);
  assert.match(
    source,
    /instant with no measured duration/,
    "an instant must announce that its duration is unmeasured",
  );
  assert.match(source, /focus-visible:outline/);
});

test("status and span kind are encoded without relying on colour", () => {
  const source = read(CHART);

  assert.match(source, /runStatusGlyph\(row\.status\)/, "grid rows carry a status glyph");
  assert.match(source, /<span className="sr-only">/, "bars carry text alternatives");
  assert.match(source, /border-dashed/, "open runs are distinguished by stroke, not only colour");
  assert.match(source, /\{row\.status\}/, "the status word is rendered, not just a colour");
});

test("motion is disabled under reduced-motion preferences", () => {
  const source = read(CHART);
  const transitions = source.match(/transition-colors/g) ?? [];
  const reduced = source.match(/motion-reduce:transition-none/g) ?? [];
  assert.ok(transitions.length > 0, "sanity: the chart animates something");
  assert.equal(
    reduced.length,
    transitions.length,
    "every transition must be paired with a reduced-motion opt-out",
  );
});

test("degraded and empty states are explicit rather than silent", () => {
  const source = read(CHART);

  assert.match(source, /function DegradedNotes/);
  assert.match(source, /role="note"/);
  assert.match(source, /timeline\.empty/);
  assert.match(source, /grid\.empty/);
  assert.match(source, /No execution events are attached to this run yet/);
  assert.match(source, /No runs with a recorded start time/);
});

test("the chart is presentation only and takes no run authority", () => {
  const source = read(CHART);

  [/fetch\(/, /method:\s*"(POST|PATCH|PUT|DELETE)"/, /useMutation/].forEach((pattern) => {
    assert.doesNotMatch(source, pattern, `chart must not mutate run state: ${pattern}`);
  });
});

test("the run story evidence rail renders the Gantt and discloses server truncation", () => {
  const source = read(RUN_DETAIL);

  assert.match(source, /import \{ RunGanttChart \}/);
  assert.match(source, /<RunGanttChart/);
  assert.match(source, /truncatedAtLimit=\{window\?\.truncated \?\? false\}/);
  assert.match(source, /\{window\?\.returned \?\? events\.length\}\/\{window\?\.total \?\? events\.length\}/);
});

test("the runs index renders the cross-run grid with its own degraded state", () => {
  // 2b9b1323 moved the index body into VerifiedRunExplorer: the page owns the
  // loading/degraded/unscoped states, the explorer owns the cross-run grid.
  const source = read(RUNS_INDEX);
  const explorer = read(RUNS_EXPLORER);

  assert.match(source, /import \{ VerifiedRunExplorer \}/);
  assert.match(source, /<VerifiedRunExplorer runs=\{runs\}/);
  assert.match(source, /runsQuery\.isLoading \? \([\s\S]*?<Skeleton/, "index keeps a loading skeleton");
  assert.match(source, /runsQuery\.error \? \([\s\S]*?Run index unavailable/, "index keeps its own degraded state");
  assert.ok(
    source.indexOf("Run index unavailable") < source.indexOf("<VerifiedRunExplorer"),
    "the degraded state must be decided before the grid renders",
  );

  assert.match(explorer, /import \{ RunGridChart \} from "@\/app\/components\/console\/RunTimelineChart"/);
  assert.match(explorer, /<RunGridChart runs=\{chartRuns\} companySlug=\{companySlug\}/);
  assert.match(explorer, /Duration map/);
  assert.match(explorer, /the duration map is filtered with the receipt list/);
});

test("the model is the single source of layout arithmetic", () => {
  const source = read(CHART);
  assert.match(source, /from "@\/app\/lib\/run-timeline-model"/);
  // No ad-hoc percentage math in the component — it all comes from the model.
  assert.doesNotMatch(
    source,
    /\/\s*domainMs\s*\)\s*\*\s*100/,
    "percentage math belongs in the tested model, not the component",
  );
});
