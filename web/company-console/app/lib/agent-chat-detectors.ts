/**
 * Client-safe detection helpers — no server-only imports.
 * Shared by WorkspaceRightRail (client) and agent-chat-server (server).
 */

const CREDENTIAL_PATTERNS: { pattern: RegExp; provider: string }[] = [
  { pattern: /stripe/i, provider: "Stripe" },
  { pattern: /github/i, provider: "GitHub" },
  { pattern: /slack/i, provider: "Slack" },
  { pattern: /openai|gpt/i, provider: "OpenAI" },
  { pattern: /anthropic/i, provider: "Anthropic" },
  { pattern: /linear/i, provider: "Linear" },
  { pattern: /notion/i, provider: "Notion" },
  { pattern: /jira/i, provider: "Jira" },
  { pattern: /sendgrid|mailgun/i, provider: "Email" },
  { pattern: /twilio/i, provider: "Twilio" },
];

const AUTH_ERROR_RE =
  /\b(401|403|unauthorized|authentication\s+required|invalid\s+api\s+key|no\s+api\s+key|api\s+key\s+(required|missing|not\s+found)|bad\s+credentials|not_authed|invalid_auth|permission\s+denied|access\s+denied|token\s+(invalid|expired|missing)|connection\s+refused)\b/i;

export function detectMissingCredential(
  toolName: string | null | undefined,
  message: string | null | undefined,
): { provider: string; toolName: string } | null {
  if (!message || !AUTH_ERROR_RE.test(message)) return null;
  const haystack = `${toolName ?? ""} ${message}`;
  for (const { pattern, provider } of CREDENTIAL_PATTERNS) {
    if (pattern.test(haystack)) return { provider, toolName: toolName ?? "tool" };
  }
  return { provider: "external service", toolName: toolName ?? "tool" };
}

export function detectAgentInviteSignal(
  text: string,
): { persona: string; reason: string } | null {
  const jsonM = /\{[^}]*"action"\s*:\s*"invite_specialist"[^}]*\}/i.exec(text);
  if (jsonM) {
    try {
      // SAFETY: the regex first constrains this fragment to the invite_specialist object shape.
      const parsed = JSON.parse(jsonM[0]) as { persona?: string; reason?: string };
      if (parsed.persona) {
        return { persona: parsed.persona.trim(), reason: parsed.reason?.trim() ?? "" };
      }
    } catch { /* ignore */ }
  }
  const tagM = /@(?:invite|specialist):(\w[\w-]{0,40})/i.exec(text);
  if (tagM) return { persona: tagM[1].trim(), reason: "" };
  return null;
}
