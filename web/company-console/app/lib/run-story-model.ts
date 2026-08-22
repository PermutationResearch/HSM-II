export function frameForSelection<T extends { id: string }>(
  story: { frames: T[] },
  selectedFrameId: string | null,
): T | null {
  if (selectedFrameId) {
    const selected = story.frames.find((frame) => frame.id === selectedFrameId);
    if (selected) return selected;
  }
  return story.frames[0] ?? null;
}

export function evidenceLabel(ref: {
  kind: string;
  id: string;
  event_seq?: number;
}): string {
  const suffix = ref.event_seq == null ? ref.id : `${ref.id} · seq ${ref.event_seq}`;
  return `${ref.kind.replaceAll("_", " ")} · ${suffix}`;
}
