"use client";

import { useEffect, useRef, useState } from "react";
import { useParams } from "next/navigation";
import { CheckCircle2, Loader2 } from "lucide-react";
import { inviteCodeFromFragment, normalizeCompanyIdParam } from "@/app/lib/customer-agent-oauth";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

type Redeemed = { companyName: string; customerName: string | null; resource: string };

/**
 * Landing page for the invitation link a company sends a customer. The code
 * lives in the URL fragment, is handed to the server once, then removed from
 * the address bar; the customer then asks their agent to connect.
 */
export default function CustomerAgentInvitePage() {
  const params = useParams<{ companyId: string }>();
  const companyId = normalizeCompanyIdParam(params.companyId);
  const [redeemed, setRedeemed] = useState<Redeemed | null>(null);
  const [error, setError] = useState<string | null>(null);
  const redeemStarted = useRef(false);

  useEffect(() => {
    // The fragment is read once: a development re-run must not see it removed.
    if (redeemStarted.current) return;
    redeemStarted.current = true;
    const code = inviteCodeFromFragment(window.location.hash);
    window.history.replaceState(null, "", window.location.pathname);
    if (!companyId || !code) {
      setError("This invitation link is incomplete. Ask the company to send it again.");
      return;
    }
    fetch(`/api/oauth/${companyId}/invite`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ code }),
    })
      .then(async (response) => {
        const body: unknown = await response.json().catch(() => null);
        if (!response.ok || !isRecordValue(body)) {
          setError("This invitation is used or expired. Ask the company for a new one.");
          return;
        }
        setRedeemed({
          companyName: isStringValue(body.companyName) ? body.companyName : "the company",
          customerName: isStringValue(body.customerName) ? body.customerName : null,
          resource: isStringValue(body.resource) ? body.resource : "",
        });
      })
      .catch(() => setError("Company OS is not reachable right now. Reopen the link in a moment."));
  }, [companyId]);

  return (
    <main className="mx-auto flex min-h-screen max-w-md items-center px-4 py-12">
      <section className="w-full space-y-4 rounded-xl border border-admin-border bg-card p-6">
        {error ? (
          <>
            <h1 className="text-lg font-semibold">Invitation unavailable</h1>
            <p role="alert" className="text-sm text-muted-foreground">{error}</p>
          </>
        ) : !redeemed ? (
          <p className="flex items-center gap-2 text-sm text-muted-foreground">
            <Loader2 className="size-4 animate-spin" /> Opening your invitation…
          </p>
        ) : (
          <>
            <div className="flex items-center gap-2">
              <CheckCircle2 className="size-5 text-primary" />
              <h1 className="text-lg font-semibold">You’re invited to connect your agent</h1>
            </div>
            <p className="text-sm text-muted-foreground">
              {redeemed.customerName ? `${redeemed.customerName}, ask` : "Ask"} your personal agent to connect to{" "}
              {redeemed.companyName}. Give it this address:
            </p>
            <code className="block break-all rounded-lg bg-muted p-3 text-xs">{redeemed.resource}</code>
            <p className="text-xs text-muted-foreground">
              When your agent sends you back here, approve it in this same browser. The invitation works once.
            </p>
          </>
        )}
      </section>
    </main>
  );
}
