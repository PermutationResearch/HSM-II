// Preserve the four-character cadence for short replies. At 18 ms per tick,
// even a long completed reply takes at most 60 ticks to reveal.
export function nextAgentReplyIndex(text: string, current: number): number {
  const stride = Math.max(4, Math.ceil(text.length / 60));
  const next = Math.min(current + stride, text.length);
  // slice() counts UTF-16 units. Include both halves of a surrogate pair.
  return (text.codePointAt(next - 1) ?? 0) > 0xffff ? next + 1 : next;
}
