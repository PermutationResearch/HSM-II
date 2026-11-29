import { createMeasuredValues, GROUNDED_VISUAL_TOOLS, visualProblem } from '../../research/core/numeric-grounding.mjs';
import { validateVisual } from '../../research/core/json-runtime/visual-catalog.mjs';
import { presentationHints } from '../../research/core/presentation-hints.mjs';

export function restoredVisualIsGrounded(name, row, question, evidenceStore) {
  try {
    if (GROUNDED_VISUAL_TOOLS.includes(name)) {
      const { source_evidence_ids, ...args } = row.args;
      if (!Array.isArray(source_evidence_ids)) return false;
      const measured = createMeasuredValues(); measured.addText(question);
      for (const id of source_evidence_ids) measured.add(evidenceStore.get(id).payload);
      return visualProblem(name, args, measured) === null;
    }
    if (name === 'present_evidence_visual') {
      const source = evidenceStore.get(row.args.source_evidence_id);
      const options = presentationHints(source.tool, source.payload)?.available || [];
      return options.some(option => JSON.stringify(validateVisual(option.visual)) === JSON.stringify(row.payload));
    }
    return true;
  } catch { return false; }
}
