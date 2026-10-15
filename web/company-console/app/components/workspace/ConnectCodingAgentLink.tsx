import Link from "next/link";
import { Terminal } from "lucide-react";
import { outsideAgentUuid } from "@/app/lib/outside-agent-consent";

/** Entry point from the post-sign-in workspace to the copyable agent setup prompt for this company. */
export function ConnectCodingAgentLink({ companyId }: { companyId: string | null }) {
  if (!outsideAgentUuid(companyId)) return null;
  return (
    <Link
      href={`/outside-agents?${new URLSearchParams({ company_id: companyId })}`}
      className="mr-1 flex h-8 items-center gap-1.5 rounded-md px-2 text-[11.5px] font-medium text-[color:var(--apple-label)] hover:bg-[color:var(--apple-surface-2)]"
      title="Copy a setup prompt that connects Claude Code, Codex, Cursor, or another coding agent to Company OS"
    >
      <Terminal className="size-3.5" strokeWidth={1.5} aria-hidden />
      Connect your coding agent
    </Link>
  );
}
