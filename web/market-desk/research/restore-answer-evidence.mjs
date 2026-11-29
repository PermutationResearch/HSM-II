// Recheck the recorded value, field, source, and claim before showing a saved answer.
import { createNumericReferences } from '../../research/core/grounded-numbers.mjs';
import { hasNumericClaim, numbersInQuestion } from '../../research/core/numeric-grounding.mjs';

const CITATION = /(-?\d[\d,]*(?:\.\d+)?(?:e[+-]?\d+)?) \(([a-z][a-z0-9_]{0,63}): ([A-Za-z0-9_.\[\]]{1,200}); (ev_[0-9a-f]{16})\)/gi;

export function restoredAnswerIsGrounded(text, question, evidenceStore) {
  const refs = createNumericReferences(); let invalid = false, count = 0;
  const draft = String(text).replace(CITATION, (whole, value, tool, path, id) => {
    try {
      const row = evidenceStore.get(id);
      if (row.tool !== tool) throw Error('tool mismatch');
      const ref = refs.add(tool, row.payload, id).find(item => item.path === path && item.value === Number(value.replaceAll(',', '')));
      if (!ref) throw Error('field mismatch');
      count++; return ref.token;
    } catch { invalid = true; return whole; }
  });
  return !invalid && count > 0 && !/\bev_[0-9a-f]{16}\b/i.test(draft) && !hasNumericClaim(draft, { allow: numbersInQuestion(question) }) && draft.split(/(?<=[.!?])\s+(?=[A-Z`*[(])/).every(sentence => refs.resolve(sentence) !== null);
}
