import { z } from "zod/v4";
import { orderPipeline } from "./pipeline-layout.mjs";
const seats = z.number().int().min(1).max(100000);
export const pricingSchema = z.object({
  title: z.string().max(8000),
  initialSeats: seats,
  minSeats: seats,
  maxSeats: seats,
  unitPrice: z.number().finite().min(0).max(1000000),
  currency: z.enum(["USD", "CAD", "EUR", "GBP"]),
  caption: z.string().max(8000).describe("Price source, billing period, and whether illustrative"),
}).refine(p => p.minSeats <= p.initialSeats && p.initialSeats <= p.maxSeats, { message: "Initial seats must be within the range" });

export const bindingSchema = z.object({title:z.string().max(8000),fields:z.array(z.object({label:z.string().max(500),value:z.string().max(8000)}).strict()).max(80)}).strict();
export const groundedRecordSchema = z.object({bindingId:z.string().max(100).regex(/^(?:[A-Za-z][A-Za-z0-9_-]{0,63}|(?:task|memory):[0-9a-fA-F-]{36})$/)}).strict();

// Local interactive answer components: bounded inputs, no code, network, or action.
const interactiveText = z.string().min(1).max(8000);
const formulaId = z.string().regex(/^[A-Za-z][A-Za-z0-9_]{0,31}$/);
const number = z.number().finite().min(-1e9).max(1e9);
export const formulaOperators = new Set(['+', '-', '*', '/', 'min', 'max']);
export const formulaLiteral = /^-?(?:\d+(?:\.\d*)?|\.\d+)$/;

function validateTokens(tokens, names) {
  let depth = 0;
  for (const token of tokens) {
    const boundedLiteral = formulaLiteral.test(token) && Number.isFinite(Number(token)) && Math.abs(Number(token)) <= 1e9;
    if ((token.startsWith('@') && names.has(token.slice(1))) || boundedLiteral) {
      depth++;
    } else if (formulaOperators.has(token) && depth >= 2) {
      depth--;
    } else {
      return false;
    }
  }
  return depth === 1;
}

export const formulaSchema = z.object({
  title: interactiveText,
  inputs: z.array(z.object({
    id: formulaId, label: interactiveText, initial: number, min: number, max: number,
    step: z.number().finite().positive().max(1e9),
  }).strict()).min(1).max(8),
  outputs: z.array(z.object({
    label: interactiveText,
    tokens: z.array(z.string().min(1).max(32)).min(1).max(48),
    format: z.enum(['number', 'currency', 'percent']),
    currency: z.enum(['USD', 'CAD', 'EUR', 'GBP']).optional(),
  }).strict()).min(1).max(8),
  caption: interactiveText,
}).strict().superRefine((value, context) => {
  const names = new Set(value.inputs.map(input => input.id));
  if (names.size !== value.inputs.length) context.addIssue({code: 'custom', message: 'Duplicate input'});
  for (const input of value.inputs) {
    if (input.min > input.initial || input.initial > input.max) context.addIssue({code: 'custom', message: 'Initial value outside range'});
  }
  for (const output of value.outputs) {
    if (!validateTokens(output.tokens, names)) context.addIssue({code: 'custom', message: 'Invalid formula'});
  }
});

const routeStop = z.object({
  id: z.string().regex(/^[A-Za-z][A-Za-z0-9_-]{0,31}$/),
  label: z.string().min(1).max(120),
  latitude: z.number().finite().min(-90).max(90),
  longitude: z.number().finite().min(-180).max(180),
  category: z.string().min(1).max(60),
  summary: z.string().max(500),
  suggested: z.boolean(),
}).strict();
export const routeSchema = z.object({
  title: interactiveText,
  stops: z.array(routeStop).min(1).max(20),
  caption: interactiveText,
}).strict().refine(value => new Set(value.stops.map(item => item.id)).size === value.stops.length, 'Duplicate stop');

const pointId = z.string().regex(/^[A-Za-z][A-Za-z0-9_-]{0,31}$/);
const spatialPoint = z.object({
  id: pointId, label: z.string().min(1).max(80),
  x: z.number().finite().min(-100).max(100),
  y: z.number().finite().min(-100).max(100),
  z: z.number().finite().min(-100).max(100),
}).strict();
const spatialEdge = z.object({from: pointId, to: pointId}).strict();
export const spatialSchema = z.object({
  title: interactiveText,
  points: z.array(spatialPoint).min(2).max(40),
  edges: z.array(spatialEdge).min(1).max(100),
  caption: interactiveText,
}).strict().superRefine((value, context) => {
  const names = new Set(value.points.map(item => item.id));
  if (names.size !== value.points.length) context.addIssue({code: 'custom', message: 'Duplicate point'});
  if (value.edges.some(link => !names.has(link.from) || !names.has(link.to) || link.from === link.to)) {
    context.addIssue({code: 'custom', message: 'Invalid edge'});
  }
});

// Pipeline: a read-only run view of a DAG, one row per step.
export const pipelineStates = ["pending", "waiting", "running", "ok", "failed", "skipped"];
const seconds = z.number().finite().min(0).max(1e7);
const pipelineStep = z.object({
  id: pointId,
  label: z.string().min(1).max(120),
  state: z.enum(pipelineStates),
  branch: z.string().min(1).max(24).optional().describe("Condition that routes to this step, such as ok or mismatch"),
  detail: z.string().min(1).max(40).optional().describe("Short progress text, such as 1K/1K or 0/3"),
  progress: z.number().finite().min(0).max(1).optional().describe("Fraction complete from 0 to 1"),
  startSeconds: seconds.optional(),
  durationSeconds: seconds.optional(),
}).strict();
const pipelineEdge = z.object({from: pointId, to: pointId}).strict();
export const pipelineSchema = z.object({
  title: interactiveText,
  steps: z.array(pipelineStep).min(1).max(60),
  edges: z.array(pipelineEdge).max(120),
  caption: interactiveText,
}).strict().superRefine((value, context) => {
  const names = new Set(value.steps.map(item => item.id));
  if (names.size !== value.steps.length) context.addIssue({code: 'custom', message: 'Duplicate step'});
  if (value.edges.some(link => !names.has(link.from) || !names.has(link.to) || link.from === link.to)) {
    context.addIssue({code: 'custom', message: 'Invalid edge'});
  } else if (!orderPipeline(value.steps, value.edges)) {
    context.addIssue({code: 'custom', message: 'Pipeline edges must not form a cycle'});
  }
});

// Figure: one data shape (labels + named series) drawn as one of several chart kinds.
export const figureKinds = ["columns", "lollipop", "waterfall", "treemap", "waffle", "heatmap", "gauge", "radar", "bump", "stacked", "sankey", "ridgeline", "rose", "lines", "paired", "diverging", "scatter", "change", "multiples", "progress", "area", "donut"];
const figureLabel = z.string().min(1).max(40);
const figureNumber = z.number().finite().min(-1e12).max(1e12);
const figureSeries = z.object({ name: z.string().min(1).max(60), values: z.array(figureNumber).max(400) }).strict();
const SINGLE_SERIES = new Set(["waterfall", "treemap", "waffle", "gauge", "rose", "lollipop", "diverging", "progress", "donut"]);
const TWO_SERIES = new Set(["paired", "scatter", "change"]);
const NON_NEGATIVE = new Set(["treemap", "waffle", "heatmap", "radar", "rose", "stacked", "ridgeline", "progress", "area", "donut"]);
export const figureSchema = z.object({
  title: interactiveText,
  kind: z.enum(figureKinds),
  labels: z.array(figureLabel).max(400).describe("Categories, x positions, axes, or nodes, depending on kind"),
  series: z.array(figureSeries).max(12).describe("Named series; each values array matches labels"),
  caption: interactiveText,
  // Optional arguments are positional: pass null for any you skip before one you use.
  reference: z.object({ label: figureLabel, value: figureNumber }).strict().nullable().optional().describe("columns/lines: dashed reference line such as an average"),
  links: z.array(z.object({ from: z.number().int().min(0), to: z.number().int().min(0), value: z.number().finite().gt(0).max(1e12) }).strict()).max(80).nullable().optional().describe("sankey only: flows between label indexes"),
  min: figureNumber.nullable().optional().describe("gauge only, default 0"),
  max: figureNumber.nullable().optional().describe("gauge only, default 100"),
  bands: z.array(z.object({ label: figureLabel, to: figureNumber }).strict()).max(6).nullable().optional().describe("gauge only: colored ranges, ascending"),
}).strict().superRefine((value, context) => {
  const issue = message => context.addIssue({ code: "custom", message });
  const { kind, labels, series } = value;
  if (series.reduce((sum, item) => sum + item.values.length, 0) > 2000) return issue("Figure has too many values");
  if (SINGLE_SERIES.has(kind) && series.length !== 1) return issue(`${kind} takes exactly one series`);
  if (TWO_SERIES.has(kind) && series.length !== 2) return issue(`${kind} takes exactly two series (${kind === "scatter" ? "x then y" : "before then after"})`);
  if (kind === "change" && series.some(item => item.values.some(v => v <= 0))) return issue("change compares positive values on a ratio scale");
  if (kind === "multiples" && series.length < 2) return issue("multiples needs at least two series");
  if (kind === "progress" && series[0].values.some(v => v > (value.max ?? 100))) return issue("progress scores cannot exceed max");
  if (NON_NEGATIVE.has(kind) && series.some(item => item.values.some(v => v < 0))) return issue(`${kind} values must not be negative`);
  if (kind === "sankey") {
    if (!value.links?.length || labels.length < 2) return issue("sankey needs nodes in labels and at least one link");
    if (value.links.some(link => link.from >= labels.length || link.to >= labels.length || link.from === link.to)) return issue("sankey link points at an unknown node");
    return;
  }
  if (kind === "gauge") {
    const min = value.min ?? 0, max = value.max ?? 100;
    if (series[0].values.length !== 1 || !(min < max)) return issue("gauge takes one value and min < max");
    if (value.bands && value.bands.some((band, i) => band.to <= (i ? value.bands[i - 1].to : min) || band.to > max)) return issue("gauge bands must ascend within min..max");
    return;
  }
  if (kind === "waterfall") {
    if (series[0].values.length < 2 || labels.length !== series[0].values.length + 1) return issue("waterfall: values are [start, ...changes]; labels add one final total label");
    return;
  }
  if (!labels.length || !series.length || series.some(item => item.values.length !== labels.length)) return issue("Every series must have one value per label");
  if (kind === "radar" && labels.length < 3) return issue("radar needs at least three axes");
  if (kind === "bump" && series.some(item => item.values.some(v => !Number.isInteger(v) || v < 1 || v > series.length))) return issue("bump values are ranks from 1 to the number of series");
});

// Checklist: grouped tasks with done/active/todo state.
export const checklistSchema = z.object({
  title: interactiveText,
  groups: z.array(z.object({
    title: z.string().min(1).max(120),
    items: z.array(z.object({ text: z.string().min(1).max(200), state: z.enum(["done", "active", "todo"]) }).strict()).min(1).max(40),
  }).strict()).min(1).max(20),
}).strict();

// MemoryTree: the chat memory's view of its summary tree, one row per view line.
export const memoryLineStates = ["built", "building", "waiting", "failed"];
const count = z.number().int().min(0).max(1e9);
const memoryLine = z.object({
  first: count,
  last: count,
  level: z.number().int().min(0).max(52),
  state: z.enum(memoryLineStates),
  bytes: count.optional(),
  summary: z.string().min(1).max(400).optional(),
}).strict();
export const memoryTreeSchema = z.object({
  title: interactiveText,
  messages: count.min(1),
  viewBytes: count,
  viewLimit: z.number().int().min(1).max(1e9),
  lines: z.array(memoryLine).min(1).max(800),
  caption: interactiveText,
}).strict().superRefine((value, context) => {
  // A view is a tiling of tree nodes: node (l, i) covers [i·2^l, (i+1)·2^l).
  let next = 0;
  for (const line of value.lines) {
    const span = 2 ** line.level;
    if (line.first !== next || line.last - line.first + 1 !== span || line.first % span !== 0) {
      context.addIssue({code: 'custom', message: 'Memory lines must tile the log with aligned tree nodes'});
      return;
    }
    next = line.last + 1;
  }
  if (next !== value.messages) context.addIssue({code: 'custom', message: 'Memory lines must cover every message'});
});
