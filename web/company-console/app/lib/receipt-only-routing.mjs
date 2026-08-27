/**
 * True only when the operator explicitly constrains the turn to a supplied
 * receipt and explicitly forbids tool use. Paths and command text inside the
 * receipt are evidence to discuss, not instructions to execute.
 */
export function isReceiptOnlyNoToolReport(text) {
  const normalized = String(text ?? "").trim().toLowerCase();
  if (!normalized || !normalized.includes("receipt")) return false;

  const receiptOnly =
    /\b(?:use|using)\s+only\s+(?:this\s+)?(?:new\s+authoritative\s+|exact\s+|tool\s+|ci\s+)?receipt\b/.test(
      normalized,
    ) ||
    /\bfrom\s+(?:this\s+)?(?:exact\s+)?(?:ci\s+)?receipt\s+only\b/.test(normalized);
  const noTools =
    /\bdo\s+not\s+(?:run|use|call)\s+(?:any\s+)?tools?\b/.test(normalized) ||
    /\bwithout\s+(?:running|using|calling)\s+(?:any\s+)?tools?\b/.test(normalized);

  return receiptOnly && noTools;
}

/**
 * Receipt-only failure audits need enough room to quote the evidence, correct
 * the record, and give the safe next action. Keep this override narrow so
 * ordinary conversational turns retain their existing latency/cost profile.
 */
export function receiptOnlyNoToolGenerationOptions(text) {
  if (!isReceiptOnlyNoToolReport(text)) return null;
  return { maxTokens: 2400, temperature: 0 };
}
