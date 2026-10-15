import { createLibrary, defineComponent } from "@openuidev/lang-core";
import { z } from "zod/v4";
import { formSchema } from "./form-values.mjs";
import { pricingSchema, groundedRecordSchema, formulaSchema, routeSchema, spatialSchema, pipelineSchema, memoryTreeSchema, figureSchema, checklistSchema } from "./schemas.mjs";
const text = z.string().max(8000);
const children = z.array(z.any()).max(80).describe("Nested visual components");
export const components = [
defineComponent({ name: "Stack", description: "Vertical layout; use as the root", props: z.object({ children }) }),
defineComponent({ name: "Row", description: "Responsive row of related components", props: z.object({ children }) }),
defineComponent({ name: "Text", description: "Plain explanatory text; never HTML or Markdown", props: z.object({ text }) }),
defineComponent({ name: "Card", description: "Titled section with nested components", props: z.object({ title: text, children }) }),
defineComponent({ name: "Metric", description: "A measured value, label, and explanatory detail", props: z.object({ label: text, value: text, detail: text }) }),
defineComponent({ name: "Table", description: "Table with matching columns and row cells", props: z.object({
  columns: z.array(text).min(1).max(12), rows: z.array(z.array(text).max(12)).max(100),
}) }),
defineComponent({ name: "Chart", description: "Bar or line chart of measured values; include units and the data source in caption", props: z.object({
  title: text,
  kind: z.enum(["bar", "line"]),
  points: z.array(z.object({ label: text, value: z.number().finite().min(-1e15).max(1e15) })).min(1).max(60),
  caption: text,
}) }),
defineComponent({name:"PricingCalculator",description:"Local seat slider and price estimate. No model call or purchase. Always identify the source and billing period in caption.",props:pricingSchema}),
defineComponent({name:"FormulaTool",description:"Local interactive arithmetic tool. Output tokens use postfix notation: @input, numeric constants, then + - * / min max. No code, network call, or action. State data source and assumptions in caption.",props:formulaSchema}),
defineComponent({name:"RouteExplorer",description:"Editable local itinerary with coordinate map, categories, and optional suggested stops. Provide sourced coordinates. Connections are illustrative, never travel directions. No images or network requests.",props:routeSchema}),
defineComponent({name:"SpatialExplorer",description:"Interactive 3D wireframe diagram with yaw and pitch controls. Define labeled points and edges from known geometry; state whether coordinates are illustrative. No assets, code, or network.",props:spatialSchema}),
defineComponent({name:"Form",description:"Local validated form; submitting sends values for governed host review.",props:formSchema}),
defineComponent({name:"Pipeline",description:"Read-only run view of a pipeline or DAG: one row per step, ordered by dependencies, with state, progress, timing, and edge arrows. Edges must not form a cycle. Times are seconds from the run start. State the run and data source in caption.",props:pipelineSchema}),
defineComponent({name:"Figure",description:"Rich chart. Pick the kind that makes the comparison clearest: columns (one measure across categories; add reference for an average), lollipop (ranked values), waterfall (values=[start,...changes], labels add the end label), treemap/waffle (parts of a whole), heatmap (series=rows over label columns), gauge (one value in min..max with bands), radar (series over 3+ axes), bump (ranks 1..N per round), stacked (100% split per label across series), sankey (labels=nodes, links=flows), ridgeline (series=distributions over labels), rose (cyclical values like months), lines (series over time), area (100% shares over time), donut (parts of a whole, few parts), paired (series [before, after] per label), diverging (signed changes around zero), scatter (series [x, y], labels name the points), change (series [before, after]; ratio on a log scale for mixed-unit metrics vs a baseline), multiples (each series its own small chart, for mixed units), progress (scores out of max). Values must be real data or labeled illustrative in caption.",props:figureSchema}),
defineComponent({name:"Checklist",description:"Grouped task list with done, active, and todo items and per-group progress.",props:checklistSchema}),
defineComponent({name:"MemoryTree",description:"Read-only view of a conversation's summary-tree memory. Only display a MemoryTree supplied by the memory service; never write one from recollection.",props:memoryTreeSchema}),
defineComponent({name:"GroundedRecord",description:"Display a trusted server record by an authorized binding identifier. Never supply record values.",props:groundedRecordSchema}),
];
export const catalogByName = new Map(components.map(component => [component.name, component]));
export const library = createLibrary({components,root:"Stack"});
export const libraryVersion = "company-os-openui.v3";
/**
 * Versions whose compiled documents this library still renders; v3 only adds components.
 * Pipeline and MemoryTree were added within v3: the desktop engine accepts exactly v3.
 */
export const supportedVersions = ["company-os-openui.v2", libraryVersion];
