export const EXPLAINER_VOICE_NAME = process.env.COMPANY_OS_VOICE_NAME ?? "Flo (English (US))";
export const EXPLAINER_VOICE_RATE = Number(process.env.COMPANY_OS_VOICE_RATE ?? 162);
export const EXPLAINER_VOICE_LABEL = `Apple Speech · ${EXPLAINER_VOICE_NAME}`;

export function toSpeechText(text) {
  return text
    .replaceAll("hsm_console", "H S M console")
    .replaceAll("AgentChat", "Agent chat")
    .replaceAll("execute-worker", "execute worker")
    .replaceAll("RuntimeSession", "runtime session")
    .replaceAll("TurnExecutor", "turn executor")
    .replaceAll("Turn Executor", "turn executor")
    .replaceAll("Next.js", "Next J S")
    .replaceAll("PostgreSQL", "Postgres");
}
