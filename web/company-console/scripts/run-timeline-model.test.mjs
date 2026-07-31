import assert from "node:assert/strict";
import test from "node:test";

import {
  MIN_SPAN_PERCENT,
  buildRunGrid,
  buildRunTimeline,
  buildTicks,
  formatDuration,
  parseDurationMs,
  parseEpochMs,
  runStatusGlyph,
} from "../app/lib/run-timeline-model.ts";

/**
 * Presentation proof for the time-proportional run Gantt and cross-run grid
 * (bead hsm-airflow-primitives-nwy.4).
 *
 * The fixtures mirror the wire shape of `run_execution_events` (migration
 * 20260526120000__run_execution_events.sql — `ts`, `duration_ms`, `phase`,
 * `lane`, `tool_name`, `error_code`, `event_seq`) and of the `agent_runs` list
 * projection (`started_at`, `finished_at`, `status`). Tenancy, authority, and
 * event ordering are covered by the Rust suites; these cases pin what an
 * operator is allowed to conclude from the rendered axis.
 *
 * The load-bearing rule: an event with no measured duration is an instant and
 * never receives a width. A chart that widens unmeasured events is lying.
 */

const T0 = Date.parse("2026-07-31T12:00:00.000Z");

function ev(offsetMs, durationMs, extra = {}) {
  return {
    event_seq: extra.event_seq ?? 1,
    event_type: extra.event_type ?? "tool_call",
    phase: extra.phase ?? "execute",
    lane: extra.lane ?? "native",
    tool_name: extra.tool_name ?? null,
    error_code: extra.error_code ?? null,
    ts: new Date(T0 + offsetMs).toISOString(),
    duration_ms: durationMs,
  };
}

// ── primitives ───────────────────────────────────────────────────────────────

test("parseEpochMs accepts ISO timestamps and rejects unusable input", () => {
  assert.equal(parseEpochMs("2026-07-31T12:00:00.000Z"), T0);
  assert.equal(parseEpochMs(T0), T0);
  assert.equal(parseEpochMs(""), null);
  assert.equal(parseEpochMs("   "), null);
  assert.equal(parseEpochMs("not a date"), null);
  assert.equal(parseEpochMs(null), null);
  assert.equal(parseEpochMs(undefined), null);
  assert.equal(parseEpochMs({}), null);
  assert.equal(parseEpochMs(Number.NaN), null);
});

test("parseDurationMs treats zero and negative as unmeasured", () => {
  assert.equal(parseDurationMs(40), 40);
  assert.equal(parseDurationMs("40"), 40);
  assert.equal(parseDurationMs(0), null);
  assert.equal(parseDurationMs(-5), null);
  assert.equal(parseDurationMs(null), null);
  assert.equal(parseDurationMs("abc"), null);
});

test("formatDuration scales units and never invents a value", () => {
  assert.equal(formatDuration(null), "—");
  assert.equal(formatDuration(-1), "—");
  assert.equal(formatDuration(0.4), "<1ms");
  assert.equal(formatDuration(40), "40ms");
  assert.equal(formatDuration(1_500), "1.5s");
  assert.equal(formatDuration(40_000), "40s");
  assert.equal(formatDuration(60_000), "1m");
  assert.equal(formatDuration(184_000), "3m 04s");
  assert.equal(formatDuration(3_600_000), "1h");
  assert.equal(formatDuration(3_720_000), "1h 02m");
});

test("buildTicks degenerates safely on a zero-width domain", () => {
  const ticks = buildTicks(T0, 0);
  assert.equal(ticks.length, 1);
  assert.equal(ticks[0].offsetPercent, 0);
});

test("buildTicks stays bounded and starts at the domain origin", () => {
  const ticks = buildTicks(T0, 86_400_000);
  assert.ok(ticks.length >= 2 && ticks.length <= 18, `unexpected tick count ${ticks.length}`);
  assert.equal(ticks[0].offsetPercent, 0);
  ticks.forEach((tick) => {
    assert.ok(tick.offsetPercent >= 0 && tick.offsetPercent <= 100);
  });
});

test("runStatusGlyph encodes every run status without relying on colour", () => {
  const glyphs = ["running", "waiting", "success", "error", "cancelled"].map(runStatusGlyph);
  assert.equal(new Set(glyphs).size, glyphs.length, "statuses must be distinguishable");
  glyphs.forEach((glyph) => assert.ok(glyph.length > 0));
});

// ── the load-bearing rule ────────────────────────────────────────────────────

test("a 40ms step and a 40s step are not drawn the same width", () => {
  const timeline = buildRunTimeline([
    ev(0, 40, { event_seq: 1 }),
    ev(1_000, 40_000, { event_seq: 2 }),
  ]);

  const [short, long] = timeline.rows[0].spans;
  assert.equal(short.kind, "span");
  assert.equal(long.kind, "span");
  assert.ok(
    long.widthPercent > short.widthPercent * 10,
    `expected proportional widths, got ${short.widthPercent} vs ${long.widthPercent}`,
  );
});

test("events without a measured duration are instants and get no width", () => {
  const timeline = buildRunTimeline([
    ev(0, null, { event_seq: 1, event_type: "run_started" }),
    ev(500, 250, { event_seq: 2 }),
    ev(900, 0, { event_seq: 3, event_type: "run_finished" }),
  ]);

  const spans = timeline.rows[0].spans;
  const instants = spans.filter((span) => span.kind === "instant");
  assert.equal(instants.length, 2, "zero and null duration are both unmeasured");
  instants.forEach((span) => {
    assert.equal(span.widthPercent, 0, "an instant must never be given a fabricated width");
    assert.equal(span.durationMs, null);
  });
  assert.equal(timeline.instantEvents, 2);
  assert.equal(timeline.measuredEvents, 1);
});

test("a real but tiny span keeps a visible minimum width", () => {
  const timeline = buildRunTimeline([ev(0, 1, { event_seq: 1 }), ev(600_000, 1, { event_seq: 2 })]);
  timeline.rows[0].spans
    .filter((span) => span.kind === "span")
    .forEach((span) => {
      assert.ok(
        span.widthPercent >= MIN_SPAN_PERCENT,
        `measured span fell below the visibility floor: ${span.widthPercent}`,
      );
    });
});

// ── degenerate and hostile input ─────────────────────────────────────────────

test("an empty event list reports empty rather than throwing", () => {
  const timeline = buildRunTimeline([]);
  assert.equal(timeline.empty, true);
  assert.equal(timeline.rows.length, 0);
  assert.equal(timeline.totalEvents, 0);
  assert.equal(timeline.degraded, false);
});

test("null and undefined inputs are tolerated", () => {
  assert.equal(buildRunTimeline(null).empty, true);
  assert.equal(buildRunTimeline(undefined).empty, true);
  assert.equal(buildRunGrid(null).empty, true);
  assert.equal(buildRunGrid(undefined).empty, true);
});

test("events with no usable timestamp are dropped and reported, not placed at epoch zero", () => {
  const timeline = buildRunTimeline([
    ev(0, 100, { event_seq: 1 }),
    { event_seq: 2, event_type: "orphan", ts: null, duration_ms: 100 },
    { event_seq: 3, event_type: "orphan", ts: "garbage", duration_ms: 100 },
  ]);

  assert.equal(timeline.droppedEvents, 2);
  assert.equal(timeline.rows[0].spans.length, 1);
  assert.equal(timeline.degraded, true);
  assert.match(timeline.notes.join(" "), /no usable timestamp/);
  assert.ok(
    timeline.domainStartMs >= T0,
    "a dropped event must not drag the domain back to epoch zero",
  );
});

test("all events on one timestamp degrade instead of dividing by zero", () => {
  const timeline = buildRunTimeline([
    ev(0, null, { event_seq: 1 }),
    ev(0, null, { event_seq: 2 }),
  ]);

  assert.equal(timeline.domainMs, 1);
  assert.equal(timeline.degraded, true);
  assert.match(timeline.notes.join(" "), /not to scale/);
  timeline.rows[0].spans.forEach((span) => {
    assert.ok(Number.isFinite(span.offsetPercent));
    assert.ok(Number.isFinite(span.widthPercent));
  });
});

test("negative durations are drawn as instants and disclosed", () => {
  const timeline = buildRunTimeline([ev(0, 100, { event_seq: 1 }), ev(50, -10, { event_seq: 2 })]);
  const suspect = timeline.rows[0].spans.find((span) => span.eventSeq === 2);
  assert.equal(suspect.kind, "instant");
  assert.equal(suspect.widthPercent, 0);
  assert.match(timeline.notes.join(" "), /negative duration/);
});

test("out-of-order events are laid out by time, not by arrival", () => {
  const timeline = buildRunTimeline([
    ev(5_000, 100, { event_seq: 3 }),
    ev(0, 100, { event_seq: 1 }),
    ev(2_000, 100, { event_seq: 2 }),
  ]);

  const seqs = timeline.rows[0].spans.map((span) => span.eventSeq);
  assert.deepEqual(seqs, [1, 2, 3]);
  const offsets = timeline.rows[0].spans.map((span) => span.offsetPercent);
  assert.deepEqual([...offsets].sort((a, b) => a - b), offsets);
});

test("no span ever overflows the axis", () => {
  const timeline = buildRunTimeline([
    ev(0, 100, { event_seq: 1 }),
    ev(9_900, 10_000, { event_seq: 2 }),
  ]);
  timeline.rows.flatMap((row) => row.spans).forEach((span) => {
    assert.ok(span.offsetPercent >= 0 && span.offsetPercent <= 100);
    assert.ok(span.offsetPercent + span.widthPercent <= 100 + 1e-9, "span ran past the axis");
  });
});

// ── grouping ─────────────────────────────────────────────────────────────────

test("rows group by phase and lane and are ordered by first activity", () => {
  const timeline = buildRunTimeline([
    ev(3_000, 100, { event_seq: 3, phase: "gate", lane: "verifier" }),
    ev(0, 100, { event_seq: 1, phase: "execute", lane: "native" }),
    ev(1_000, 100, { event_seq: 2, phase: "execute", lane: "native" }),
  ]);

  assert.equal(timeline.rows.length, 2);
  assert.equal(timeline.rows[0].label, "execute · native");
  assert.equal(timeline.rows[0].eventCount, 2);
  assert.equal(timeline.rows[0].measuredMs, 200);
  assert.equal(timeline.rows[1].label, "gate · verifier");
});

test("missing phase and lane still produce a labelled row", () => {
  const timeline = buildRunTimeline([
    { event_seq: 1, event_type: "x", ts: new Date(T0).toISOString(), duration_ms: 10 },
  ]);
  assert.equal(timeline.rows[0].label, "ungrouped");
});

test("measuredMs excludes instants so a row total is never inflated", () => {
  const timeline = buildRunTimeline([
    ev(0, 100, { event_seq: 1 }),
    ev(200, null, { event_seq: 2 }),
  ]);
  assert.equal(timeline.rows[0].measuredMs, 100);
});

// ── bounded rendering ────────────────────────────────────────────────────────

test("dense rows bucket to a bounded bar count and disclose it", () => {
  const events = Array.from({ length: 500 }, (_, index) => ev(index * 10, 5, { event_seq: index + 1 }));
  const timeline = buildRunTimeline(events, { maxSpansPerRow: 20 });

  const row = timeline.rows[0];
  assert.equal(row.bucketed, true);
  assert.ok(row.spans.length <= 20, `bucketing left ${row.spans.length} bars`);
  assert.equal(row.eventCount, 500);
  assert.equal(
    row.spans.reduce((sum, span) => sum + span.count, 0),
    500,
    "bucketing must not lose events",
  );
  assert.match(timeline.notes.join(" "), /time buckets/);
});

test("hitting the API page limit is disclosed rather than implied to be the whole run", () => {
  const timeline = buildRunTimeline([ev(0, 10)], { truncatedAtLimit: true });
  assert.equal(timeline.degraded, true);
  assert.match(timeline.notes.join(" "), /most recent page/);
});

// ── zoom ─────────────────────────────────────────────────────────────────────

test("a zoom window clips the domain and reports what fell outside", () => {
  const timeline = buildRunTimeline(
    [ev(0, 100, { event_seq: 1 }), ev(5_000, 100, { event_seq: 2 }), ev(20_000, 100, { event_seq: 3 })],
    { window: { startMs: T0 + 4_000, endMs: T0 + 6_000 } },
  );

  assert.equal(timeline.domainStartMs, T0 + 4_000);
  assert.equal(timeline.domainEndMs, T0 + 6_000);
  assert.equal(timeline.windowedOutEvents, 2);
  assert.equal(timeline.rows[0].spans.length, 1);
  assert.equal(timeline.rows[0].spans[0].eventSeq, 2);
  assert.match(timeline.notes.join(" "), /zoom window/);
});

test("a zoom window that excludes everything reports empty instead of throwing", () => {
  const timeline = buildRunTimeline([ev(0, 100)], {
    window: { startMs: T0 + 100_000, endMs: T0 + 200_000 },
  });
  assert.equal(timeline.empty, true);
  assert.equal(timeline.degraded, true);
});

// ── cross-run grid ───────────────────────────────────────────────────────────

function run(id, startOffsetMs, endOffsetMs, status = "success") {
  return {
    id,
    status,
    started_at: new Date(T0 + startOffsetMs).toISOString(),
    finished_at: endOffsetMs == null ? null : new Date(T0 + endOffsetMs).toISOString(),
    summary: `run ${id}`,
  };
}

test("the grid scales run bars against a shared axis", () => {
  const grid = buildRunGrid([run("a", 0, 1_000), run("b", 2_000, 12_000)], { nowMs: T0 + 12_000 });

  assert.equal(grid.rows.length, 2);
  const a = grid.rows.find((row) => row.id === "a");
  const b = grid.rows.find((row) => row.id === "b");
  assert.equal(a.durationMs, 1_000);
  assert.equal(b.durationMs, 10_000);
  assert.ok(b.widthPercent > a.widthPercent * 5, "grid bars must be proportional");
  assert.equal(a.offsetPercent, 0);
  assert.ok(b.offsetPercent > 0);
});

test("open runs carry a null duration and are disclosed, not measured", () => {
  const grid = buildRunGrid([run("open", 0, null, "running")], { nowMs: T0 + 5_000 });
  const row = grid.rows[0];
  assert.equal(row.open, true);
  assert.equal(row.durationMs, null, "an unfinished run has no measured duration");
  assert.ok(row.widthPercent > 0, "but it still occupies the axis up to now");
  assert.equal(grid.openRuns, 1);
  assert.match(grid.notes.join(" "), /still open/);
});

test("runs without an id or start time are omitted and reported", () => {
  const grid = buildRunGrid([
    run("a", 0, 1_000),
    { id: null, started_at: new Date(T0).toISOString() },
    { id: "b", started_at: "garbage" },
  ]);
  assert.equal(grid.droppedRuns, 2);
  assert.equal(grid.rows.length, 1);
  assert.match(grid.notes.join(" "), /omitted from the grid/);
});

test("the grid lists newest first and caps the row count", () => {
  const runs = Array.from({ length: 80 }, (_, index) =>
    run(`r${index}`, index * 1_000, index * 1_000 + 500),
  );
  const grid = buildRunGrid(runs, { maxRows: 25, nowMs: T0 + 90_000 });

  assert.equal(grid.rows.length, 25);
  assert.equal(grid.rows[0].id, "r79", "newest run first");
  assert.match(grid.notes.join(" "), /most recent/);
});

test("a single instantaneous run degrades instead of dividing by zero", () => {
  const grid = buildRunGrid([run("a", 0, 0)], { nowMs: T0 });
  assert.equal(grid.domainMs, 1);
  assert.equal(grid.degraded, true);
  assert.ok(Number.isFinite(grid.rows[0].widthPercent));
});

test("no grid bar overflows the axis", () => {
  const grid = buildRunGrid(
    [run("a", 0, 10_000), run("b", 9_000, null, "running")],
    { nowMs: T0 + 10_000 },
  );
  grid.rows.forEach((row) => {
    assert.ok(row.offsetPercent + row.widthPercent <= 100 + 1e-9, "grid bar ran past the axis");
  });
});
