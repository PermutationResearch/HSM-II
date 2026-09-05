// Disclosure for bounded Beads Viewer graph exports.
//
// The graph projection caps how many nodes and edges it will carry so a large
// ledger cannot blow up an export. The cap is legitimate; hiding it is not.
// A capped graph that renders as a complete graph is a truthfulness bug, not a
// performance trade-off: the reader has no way to know a dependency is missing
// because it was dropped rather than because it does not exist. Every export
// format therefore carries the same summary, and these numbers are what make
// "500 of 912" sayable instead of a bare 500.

export const GRAPH_EXPORT_ITEM_LIMIT = 500;

export type GraphTruncation = {
  truncated: boolean;
  limit: number;
  nodes_shown: number;
  nodes_total: number;
  edges_shown: number;
  edges_total: number;
  // False when the cap stopped traversal before the whole input was seen, which
  // makes the totals a floor rather than a count.
  totals_exact: boolean;
};

export type GraphTruncationCounts = {
  nodesShown: number;
  edgesShown: number;
  omittedNodes: number;
  omittedEdges: number;
  totalsExact: boolean;
};

export function summarizeGraphTruncation(
  counts: GraphTruncationCounts,
  limit = GRAPH_EXPORT_ITEM_LIMIT,
): GraphTruncation {
  const omittedNodes = Math.max(0, counts.omittedNodes);
  const omittedEdges = Math.max(0, counts.omittedEdges);
  const truncated = omittedNodes > 0 || omittedEdges > 0;
  return {
    truncated,
    limit,
    nodes_shown: counts.nodesShown,
    nodes_total: counts.nodesShown + omittedNodes,
    edges_shown: counts.edgesShown,
    edges_total: counts.edgesShown + omittedEdges,
    // A projection that dropped nothing saw everything, whatever the traversal
    // flag says, so it can always report exact totals.
    totals_exact: truncated ? counts.totalsExact : true,
  };
}

function count(value: number): string {
  return value.toLocaleString("en-US");
}

// Human-readable disclosure, or null when nothing was dropped. Null means the
// caller renders no banner, comment, or note row -- not that it may stay silent
// about a cap that did fire.
export function graphTruncationNotice(truncation: GraphTruncation): string | null {
  if (!truncation.truncated) return null;
  const approx = truncation.totals_exact ? "" : "at least ";
  const parts: string[] = [];
  if (truncation.nodes_total > truncation.nodes_shown) {
    parts.push(`${count(truncation.nodes_shown)} of ${approx}${count(truncation.nodes_total)} nodes`);
  }
  if (truncation.edges_total > truncation.edges_shown) {
    parts.push(`${count(truncation.edges_shown)} of ${approx}${count(truncation.edges_total)} edges`);
  }
  const shown = parts.length > 0 ? parts.join(" and ") : `${count(truncation.limit)} items`;
  const bound = truncation.totals_exact ? "" : " Totals are a lower bound: traversal stopped at the cap.";
  return `Showing ${shown} - export capped at ${count(truncation.limit)} items per list.${bound}`;
}
