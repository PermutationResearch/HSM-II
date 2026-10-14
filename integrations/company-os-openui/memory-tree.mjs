import React from "react";
import { defineComponent } from "@openuidev/react-lang";
import { catalogByName } from "./catalog.mjs";

const h = React.createElement;
const STATE_LABEL = { built: "Summarized", building: "Summarizing", waiting: "Waiting", failed: "Failed" };

function kilobytes(bytes) {
  return bytes < 1024 ? `${bytes} B` : `${Math.round(bytes / 102.4) / 10} KB`;
}

function messageRange(line) {
  return line.first === line.last ? `#${line.first}` : `#${line.first}–${line.last}`;
}

function covers(level) {
  const span = 2 ** level;
  return span === 1 ? "1 message" : `${span} messages`;
}

export const MemoryTree = defineComponent({
  ...catalogByName.get("MemoryTree"),
  component: ({ props }) => {
    const lines = props.lines ?? [];
    const messages = Math.max(1, props.messages ?? 1);
    const used = props.viewLimit ? Math.min(100, Math.round((props.viewBytes / props.viewLimit) * 100)) : 0;
    const pending = lines.filter(line => line.state !== "built").length;
    const deepest = lines.reduce((max, line) => Math.max(max, line.level), 0);
    const summary = `${props.messages} messages in ${lines.length} lines · view ${kilobytes(props.viewBytes ?? 0)} of ${kilobytes(props.viewLimit ?? 0)} (${used}%)${pending ? ` · ${pending} not summarized` : ""}`;

    const strip = h("div", { className: "oui-memtree-strip", role: "img", "aria-label": `Coverage: ${lines.map(line => `${messageRange(line)} at level ${line.level}`).join("; ")}` },
      lines.map(line => h("span", {
        key: line.first,
        className: `oui-memtree-seg is-${line.state}`,
        style: { flexGrow: 2 ** line.level },
        title: `${messageRange(line)} · level ${line.level}`,
      })));

    const header = h("div", { className: "oui-memtree-row is-header", role: "row" },
      ["Messages", "Level", "State", "Size", "Summary"].map(label => h("span", { key: label, role: "columnheader" }, label)));
    const rows = lines.map(line => h("div", { key: line.first, className: "oui-memtree-row", role: "row" },
      h("span", { role: "cell", className: "oui-memtree-range" },
        messageRange(line),
        h("span", { className: "oui-memtree-track" },
          h("span", { style: { left: `${(line.first / messages) * 100}%`, width: `${Math.max(0.5, (2 ** line.level / messages) * 100)}%` } }))),
      h("span", { role: "cell", className: "oui-memtree-level", title: covers(line.level) },
        h("span", { className: "oui-memtree-depth", style: { width: `${deepest ? (line.level / deepest) * 100 : 0}%` } }),
        h("span", null, `L${line.level} · ${covers(line.level)}`)),
      h("span", { role: "cell", className: `oui-memtree-state is-${line.state}` }, STATE_LABEL[line.state] ?? line.state),
      h("span", { role: "cell", className: "oui-memtree-size" }, Number.isInteger(line.bytes) ? `${line.bytes} B` : "—"),
      h("span", { role: "cell", className: "oui-memtree-summary", title: line.summary ?? "" }, line.summary ?? "Not summarized yet")));

    return h("figure", { className: "oui-card oui-memtree" },
      h("h3", null, props.title),
      h("p", { className: "oui-memtree-totals" }, summary),
      h("div", { className: "oui-memtree-budget", role: "meter", "aria-valuemin": 0, "aria-valuemax": 100, "aria-valuenow": used, "aria-label": "View budget used" },
        h("span", { style: { width: `${used}%` } })),
      strip,
      h("div", { className: "oui-table-scroll oui-memtree-scroll" },
        h("div", { role: "table", "aria-label": props.title, className: "oui-memtree-table" }, header, rows)),
      h("figcaption", null, props.caption));
  },
});

export const memoryTreeStyle = `.oui-memtree-totals{font-size:12px;color:var(--zeron-muted)}.oui-memtree-budget{height:4px;border-radius:2px;background:var(--zeron-border)}.oui-memtree-budget span{display:block;height:4px;border-radius:2px;background:var(--zeron-accent)}.oui-memtree-strip{display:flex;gap:1px;height:14px;border-radius:3px;overflow:hidden}.oui-memtree-seg{flex-basis:0;min-width:1px;background:#6fcf97;opacity:.85}.oui-memtree-seg.is-building{background:var(--zeron-accent)}.oui-memtree-seg.is-waiting{background:var(--zeron-border)}.oui-memtree-seg.is-failed{background:#eb7a7a}.oui-memtree-scroll{max-height:420px}.oui-memtree-table{min-width:620px}.oui-memtree-row{display:grid;grid-template-columns:120px 150px 96px 56px minmax(200px,1fr);align-items:center;gap:10px;min-height:32px;font-size:12px;border-bottom:1px solid var(--zeron-border)}.oui-memtree-row.is-header{position:sticky;top:0;min-height:28px;background:var(--zeron-surface);color:var(--zeron-muted);font-size:11px}.oui-memtree-range{display:grid;gap:3px;font-variant-numeric:tabular-nums}.oui-memtree-track{position:relative;display:block;height:3px;background:var(--zeron-border);border-radius:2px}.oui-memtree-track span{position:absolute;top:0;height:3px;border-radius:2px;background:var(--zeron-accent)}.oui-memtree-level{display:grid;gap:3px;color:var(--zeron-muted)}.oui-memtree-depth{display:block;height:3px;min-width:2px;border-radius:2px;background:var(--zeron-muted)}.oui-memtree-state.is-built{color:#6fcf97}.oui-memtree-state.is-building{color:var(--zeron-accent)}.oui-memtree-state.is-waiting{color:var(--zeron-muted)}.oui-memtree-state.is-failed{color:#eb7a7a}.oui-memtree-size{text-align:right;font-variant-numeric:tabular-nums;color:var(--zeron-muted)}.oui-memtree-summary{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}`;
