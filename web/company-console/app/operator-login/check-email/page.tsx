"use client";

import { useEffect, useRef, useState } from "react";
import Link from "next/link";
import { MailCheck } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { signInDestination } from "@/app/lib/sign-in-navigation";

type WaitingState = "pending" | "finishing" | "expired" | "unavailable" | "limited" | "external";

export default function CheckEmailPage() {
  const [state, setState] = useState<WaitingState>("pending");
  const finishing = useRef(false);

  useEffect(() => {
    if (new URLSearchParams(window.location.search).get("desktop") === "1") {
      setState("external");
      return;
    }
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;

    async function poll() {
      try {
        const response = await fetch("/api/human-email-signin/status", {
          method: "POST",
          credentials: "same-origin",
          headers: { "content-type": "application/json" },
          body: "{}",
          cache: "no-store",
          signal: AbortSignal.timeout(10_000),
        });
        if (!response.ok) throw new Error("status_unavailable");
        const body: unknown = await response.json();
        const status = typeof body === "object" && body !== null && "state" in body ? body.state : null;
        if (cancelled) return;
        if (status === "expired") { setState("expired"); return; }
        if (status === "verified") {
          if (finishing.current) return;
          finishing.current = true;
          setState("finishing");
          const complete = await fetch("/api/human-email-signin/complete", {
            method: "POST",
            credentials: "same-origin",
            headers: { "content-type": "application/json" },
            body: "{}",
            cache: "no-store",
            signal: AbortSignal.timeout(20_000),
          });
          if (!complete.ok) { setState("unavailable"); return; }
          // A host-issued device session must also pass the Console's normal
          // human gate before the workspace can be presented as signed in.
          const session = await fetch("/api/human-session", { credentials: "same-origin", cache: "no-store" });
          if (!session.ok) { setState("limited"); return; }
          window.location.assign(signInDestination(window.location.search));
          return;
        }
        if (status !== "pending") throw new Error("invalid_status");
        setState("pending");
      } catch {
        if (!cancelled) setState("unavailable");
      }
      if (!cancelled) timer = setTimeout(() => void poll(), 3_000);
    }

    void poll();
    return () => { cancelled = true; if (timer) clearTimeout(timer); };
  }, []);

  return (
    <main className="flex min-h-dvh items-center justify-center bg-background px-4 py-10">
      <Card className="w-full max-w-md rounded-xl">
        <CardHeader>
          <div className="mb-2 flex size-10 items-center justify-center rounded-lg bg-primary/10 text-primary">
            <MailCheck className="size-5" aria-hidden />
          </div>
          <CardTitle className="font-serif text-3xl font-normal text-balance">Check your email</CardTitle>
          <CardDescription className="text-pretty">
            Open the one-time link sent to your work email. This window will finish signing in after you verify it.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4 text-sm">
          {state === "pending" ? <p role="status">Waiting for your email link to be verified…</p> : null}
          {state === "external" ? <p role="status">Open the sign-in link from your email in this browser, then return to the Company OS desktop window. It will connect automatically.</p> : null}
          {state === "finishing" ? <p role="status">Email verified. Authorizing this device…</p> : null}
          {state === "expired" ? <p role="status">No pending sign-in is available in this browser. If you started in the desktop app, return to that window. Otherwise, start again.</p> : null}
          {state === "unavailable" ? <p role="alert">Sign-in status is temporarily unavailable. This window will keep checking while the request is active.</p> : null}
          {state === "limited" ? <p role="alert">This device was verified, but workspace access is unavailable on this server. Ask your administrator to check the human session gate.</p> : null}
          <Button asChild variant="outline" className="w-full"><Link href="/operator-login">Start a new sign-in</Link></Button>
        </CardContent>
      </Card>
    </main>
  );
}
