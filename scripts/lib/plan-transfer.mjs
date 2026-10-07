// Plan-to-Beads transfer audit (bead hsm-flywheel-guide-adoption-ydfh.1).
//
// Pure core: no I/O. The CLI in scripts/beads-verification-gates.mjs reads the
// plan file and the Bead ledger, then calls auditTransfer().
//
// Contract:
//   Plan items come from one of two extraction rules.
//     - Headings (default): every markdown heading at the selected levels
//       (default 2 and 3) becomes an item whose id is its slug; a repeated
//       slug takes GitHub's `-1`, `-2` suffix. A heading inside a fenced code
//       block is not an item.
//     - Item pattern (--item-pattern <regex>): every distinct match of the
//       regex in the plan text, outside fenced code, is an item id. Use this
//       for plans that name work with stable ids such as G1..G11.
//     Items whose id matches --exclude <regex> are dropped (Tracking, Risks).
//   A Bead covers an item when:
//     - its description, acceptance criteria, or notes carry an anchor
//       `Plan: <plan path>#<item id>`; or
//     - an item pattern is in use and the item id appears as a whole token in
//       the Bead title.
//   A Bead that is deliberately outside the plan says so with
//   `Plan-addition: <reason>`; it is listed, not failed.
//   Failures, in both directions:
//     - uncovered_items: plan items no Bead covers (forward gap);
//     - unanchored_beads: Beads that cover no item and are not additions
//       (backward gap);
//     - dangling_anchors: anchors naming an item the plan no longer has.

const DEFAULT_LEVELS = [2, 3];

export function slugify(text) {
  return text
    .toLowerCase()
    .replace(/[`*_~]/g, "")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

// CommonMark fences: a fence closes only on a bare run of the same character at
// least as long as the opener, so a ```` example can show a ``` block inside it.
function stripFencedCode(markdown) {
  const lines = markdown.split(/\r?\n/);
  let fence = null;
  return lines.map((line) => {
    if (fence === null) {
      const open = line.match(/^\s*(`{3,}|~{3,})/);
      if (open) fence = open[1];
      return open ? "" : line;
    }
    const close = line.match(/^\s*(`{3,}|~{3,})\s*$/);
    if (close && close[1][0] === fence[0] && close[1].length >= fence.length) fence = null;
    return "";
  });
}

function compilePattern(pattern, label) {
  try {
    return new RegExp(pattern, "g");
  } catch (error) {
    throw new Error(`${label} is not a valid regex: ${error.message}`);
  }
}

function tokenRegex(pattern) {
  // Whole-token match: the item id must not be glued to other word characters,
  // so `G1` does not match inside `G10` or `G1a`.
  return new RegExp(`(?<![A-Za-z0-9_])(?:${pattern})(?![A-Za-z0-9_])`, "g");
}

export function extractPlanItems(markdown, { levels = DEFAULT_LEVELS, itemPattern = null, exclude = null } = {}) {
  const lines = stripFencedCode(markdown);
  const excludeRe = exclude ? new RegExp(exclude, "i") : null;
  const items = new Map();
  if (itemPattern) {
    compilePattern(itemPattern, "--item-pattern");
    const re = tokenRegex(itemPattern);
    lines.forEach((line, index) => {
      for (const match of line.matchAll(re)) {
        const id = match[0];
        if (!items.has(id)) items.set(id, { id, label: id, line: index + 1 });
      }
    });
  } else {
    // Repeated headings get GitHub's anchor suffixes (`tests`, `tests-1`, ...)
    // so each section needs its own Bead instead of one anchor covering all.
    // As in github-slugger, a suffixed id that is already taken (`## Tests 1`
    // after two `## Tests`) keeps suffixing, giving `tests-1-1`. Every heading
    // level claims its id, since GitHub numbers across the whole document.
    const occurrences = new Map();
    lines.forEach((line, index) => {
      const match = line.match(/^(#{1,6})\s+(.+?)\s*#*\s*$/);
      if (!match) return;
      const slug = slugify(match[2]);
      if (!slug) return;
      let id = slug;
      while (occurrences.has(id)) {
        const count = occurrences.get(slug) + 1;
        occurrences.set(slug, count);
        id = `${slug}-${count}`;
      }
      occurrences.set(id, 0);
      if (levels.includes(match[1].length)) items.set(id, { id, label: match[2], line: index + 1 });
    });
  }
  return [...items.values()].filter((item) => !excludeRe || !excludeRe.test(item.id));
}

function escapeRegex(text) {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

export function beadAnchors(bead, planPath) {
  const text = [bead.description, bead.acceptance_criteria, bead.notes].filter(Boolean).join("\n");
  const re = new RegExp(`Plan:\\s*\`?${escapeRegex(planPath)}#([^\\s\`),;\\]"']+)`, "g");
  return [...new Set([...text.matchAll(re)].map((match) => match[1].replace(/[.]+$/, "")))];
}

export function beadAddition(bead) {
  const text = [bead.description, bead.acceptance_criteria, bead.notes].filter(Boolean).join("\n");
  const match = text.match(/Plan-addition:\s*(.+)/);
  return match ? match[1].trim() : null;
}

export function auditTransfer({ items, beads, planPath, itemPattern = null }) {
  const itemIds = new Set(items.map((item) => item.id));
  const coveredBy = new Map(items.map((item) => [item.id, []]));
  const unanchoredBeads = [];
  const additions = [];
  const danglingAnchors = [];
  const titleRe = itemPattern ? tokenRegex(itemPattern) : null;

  for (const bead of beads) {
    const anchors = beadAnchors(bead, planPath);
    const titleIds = titleRe ? [...(bead.title ?? "").matchAll(titleRe)].map((m) => m[0]) : [];
    const covered = new Set();
    for (const anchor of anchors) {
      if (itemIds.has(anchor)) covered.add(anchor);
      else danglingAnchors.push({ bead: bead.id, anchor });
    }
    for (const id of titleIds) if (itemIds.has(id)) covered.add(id);
    for (const id of covered) coveredBy.get(id).push(bead.id);

    const addition = beadAddition(bead);
    if (covered.size === 0) {
      if (addition) additions.push({ bead: bead.id, title: bead.title, reason: addition });
      else unanchoredBeads.push({ bead: bead.id, title: bead.title, status: bead.status });
    }
  }

  const matched = items
    .filter((item) => coveredBy.get(item.id).length > 0)
    .map((item) => ({ item: item.id, beads: coveredBy.get(item.id) }));
  const uncoveredItems = items
    .filter((item) => coveredBy.get(item.id).length === 0)
    .map((item) => ({ item: item.id, label: item.label, line: item.line }));

  return {
    passed: uncoveredItems.length === 0 && unanchoredBeads.length === 0 && danglingAnchors.length === 0,
    counts: {
      plan_items: items.length,
      beads: beads.length,
      matched: matched.length,
      uncovered_items: uncoveredItems.length,
      unanchored_beads: unanchoredBeads.length,
      dangling_anchors: danglingAnchors.length,
      additions: additions.length,
    },
    matched,
    uncovered_items: uncoveredItems,
    unanchored_beads: unanchoredBeads,
    dangling_anchors: danglingAnchors,
    additions,
  };
}

// Descendants of an epic through parent-child edges. `lookup(id)` returns the
// `br show <id> --json` issue, whose `dependents` list points down. (`br list`
// rows carry only dependency counts, not edges.)
export function descendantsOf(epicId, lookup) {
  const childIds = (issue) =>
    (issue?.dependents ?? []).filter((dep) => dep.dependency_type === "parent-child").map((dep) => dep.id);
  const seen = new Set([epicId]);
  const out = [];
  const stack = childIds(lookup(epicId));
  while (stack.length) {
    const id = stack.pop();
    if (seen.has(id)) continue;
    seen.add(id);
    const issue = lookup(id);
    if (!issue) throw new Error(`child ${id} could not be loaded`);
    if (issue.status !== "tombstone") out.push(issue);
    stack.push(...childIds(issue));
  }
  return out.sort((a, b) => a.id.localeCompare(b.id, "en", { numeric: true }));
}
