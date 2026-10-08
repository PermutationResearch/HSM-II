type TurnPhase = "preparing" | "streaming" | "settling" | "completed" | "stopped";
type TurnSlot = { current: AbortController | null };

// The slot survives controller recreation. Keep ownership after completion so a
// delayed run lookup can update this turn, but never a subsequent turn.
const latestTurns = new WeakMap<TurnSlot, AbortSignal>();

export function createAgentChatTurnLifecycle(slot: TurnSlot, signal: AbortSignal) {
  latestTurns.set(slot, signal);
  let phase: TurnPhase = "preparing";
  signal.addEventListener("abort", () => {
    if (phase !== "completed") phase = "stopped";
  }, { once: true });
  const ownsSession = () => latestTurns.get(slot) === signal;
  return {
    startStream() {
      signal.throwIfAborted();
      if (phase !== "preparing") throw new Error("Turn is not preparing");
      phase = "streaming";
    },
    startSettlement() {
      signal.throwIfAborted();
      if (phase !== "streaming") throw new Error("Turn is not streaming");
      phase = "settling";
    },
    complete() {
      if (phase !== "stopped") phase = "completed";
    },
    acceptsStreamEffect: () => ownsSession() && !signal.aborted && phase === "streaming",
    acceptsRunUpdate: () => ownsSession() && !signal.aborted && (phase === "settling" || phase === "completed"),
  };
}
