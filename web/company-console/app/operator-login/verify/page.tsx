"use client";

import { useEffect, useState } from "react";
import Link from "next/link";
import { ShieldCheck } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";

type VerificationState = "verifying" | "verified" | "invalid" | "unavailable";

export default function VerifyEmailPage() {
  const [state, setState] = useState<VerificationState>("verifying");

  useEffect(() => {
    const token = new URLSearchParams(window.location.hash.slice(1)).get("token") ?? "";
    // Fragments never reach the server or Referrer header. Remove the one-time
    // credential from the visible URL before making any further requests.
    window.history.replaceState(null, "", "/operator-login/verify");
    if (!/^[A-Za-z0-9_-]{32,256}$/.test(token)) { setState("invalid"); return; }
    let cancelled = false;
    void (async () => {
      try {
        const response = await fetch("/api/human-email-signin/verify", {
          method: "POST",
          credentials: "same-origin",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ token }),
          cache: "no-store",
          signal: AbortSignal.timeout(15_000),
        });
        if (!cancelled) setState(response.ok ? "verified" : response.status >= 500 ? "unavailable" : "invalid");
      } catch {
        if (!cancelled) setState("unavailable");
      }
    })();
    return () => { cancelled = true; };
  }, []);

  return (
    <main className="flex min-h-dvh items-center justify-center bg-background px-4 py-10">
      <Card className="w-full max-w-md rounded-xl">
        <CardHeader>
          <div className="mb-2 flex size-10 items-center justify-center rounded-lg bg-primary/10 text-primary">
            <ShieldCheck className="size-5" aria-hidden />
          </div>
          <CardTitle className="font-serif text-3xl font-normal text-balance">Verify your email</CardTitle>
          <CardDescription className="text-pretty">This link authorizes only the sign-in request you started.</CardDescription>
        </CardHeader>
        <CardContent className="space-y-4 text-sm">
          {state === "verifying" ? <p role="status">Verifying your link…</p> : null}
          {state === "verified" ? <p role="status">Email verified. Return to the window where you requested the link to finish signing in.</p> : null}
          {state === "invalid" ? <p role="alert">This link is invalid, expired, or already used. Start a new sign-in.</p> : null}
          {state === "unavailable" ? <p role="alert">Verification is temporarily unavailable. Return to sign-in and request a new link.</p> : null}
          <Button asChild variant="outline" className="w-full"><Link href="/operator-login">Back to sign-in</Link></Button>
        </CardContent>
      </Card>
    </main>
  );
}
