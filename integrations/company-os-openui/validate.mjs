import { z } from "zod/v4";
import { createParser } from "@openuidev/react-lang";
import { components, library } from "./library.mjs";

export const MAX_SOURCE_BYTES = 256 * 1024;
const byName = new Map(components.map(component => [component.name, component]));

/** Admission is stricter than OpenUI's permissive partial renderer. */
export function validateVisual(response, isStreaming = false) {
  if (!z.string().safeParse(response).success || new TextEncoder().encode(response).length > MAX_SOURCE_BYTES) {
    throw new Error("Visual source exceeds the 256 KiB limit.");
  }
  const result = createParser(library.toJSONSchema()).parse(response);
  if (result.queryStatements.length || result.mutationStatements.length || Object.keys(result.stateDeclarations).length) {
    throw new Error("This visual supports read-only components only.");
  }
  const errors = result.meta.errors.filter(error => !(isStreaming && error.code === "missing-required"));
  if (errors.length || (!isStreaming && (result.meta.incomplete || result.meta.unresolved.length || !result.root))) {
    throw new Error("Visual content is incomplete or contains unsupported components.");
  }
  let count = 0;
  const inspect = (node, depth = 0) => {
    if (node == null) return;
    if (++count > 300 || depth > 24) throw new Error("Visual is too complex.");
    if (node.type !== "element" || !byName.has(node.typeName)) throw new Error("Unsupported visual component.");
    const component = byName.get(node.typeName);
    const admitted = component.props.safeParse(node.props);
    if (!admitted.success || Object.keys(node.props).some(key => !(key in admitted.data))) throw new Error("Invalid visual data.");
    if (node.typeName === "Table" && node.props.rows.some(row => row.length !== node.props.columns.length)) {
      throw new Error("Table cells do not match its columns.");
    }
    if (node.props.children) for (const child of node.props.children) inspect(child, depth + 1);
  };
  if (result.root) inspect(result.root);
  return result;
}
