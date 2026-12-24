"use client";

import { FormEvent, useCallback, useEffect, useState } from "react";
import { ShieldCheck } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

function destinationAfterSignIn(): string {
  const candidate = new URLSearchParams(window.location.search).get("next") ?? "";
  const allowed =
    candidate.startsWith("/workspace/") ||
    /^\/outside-agents(?:\/authorize)?(?:\?|$)/.test(candidate) ||
    /^\/cli\/(authorize|device)(\?|$)/.test(candidate);
  return allowed && !candidate.startsWith("//") ? candidate : "/workspace/start";
}

async function establishHumanSession() {
  const response = await fetch("/api/human-session", {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({}),
  });
  if (!response.ok) {
    const body: unknown = await response.json().catch(() => null);
    const reason = isRecordValue(body) && isStringValue(body.error) ? body.error : "";
    throw new Error(
      reason
        ? `This device could not be signed in: ${reason}`
        : "This device could not be signed in. Ask your administrator to authorize it.",
    );
  }
}

export default function OperatorLoginForm({
  localLoginAvailable,
  keyLoginAvailable,
}: {
  localLoginAvailable: boolean;
  keyLoginAvailable: boolean;
}) {
  const [token, setToken] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  const openSession = useCallback(
    async (credentials: Record<string, string>, refused: (status: number) => string) => {
      setBusy(true);
      setError("");
      try {
        const response = await fetch("/api/operator-session", {
          method: "POST",
          credentials: "same-origin",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(credentials),
        });
        if (!response.ok) {
          setError(refused(response.status));
          return;
        }
        await establishHumanSession();
        window.location.assign(destinationAfterSignIn());
      } catch (error) {
        setError(
          error instanceof Error
            ? error.message
            : "The Console could not be reached. Check that it is running and try again.",
        );
      } finally {
        setBusy(false);
      }
    },
    [],
  );

  // The local launcher opens this page with a one-time ticket. It works once, so
  // it leaves the address before it is used: a reload cannot replay it.
  useEffect(() => {
    const url = new URL(window.location.href);
    const ticket = url.searchParams.get("ticket");
    if (!ticket) return;
    url.searchParams.delete("ticket");
    window.history.replaceState(null, "", url);
    void openSession(
      { ticket },
      () =>
        "That sign-in link has expired. Open the workspace again from Company OS, or use the operator key.",
    );
  }, [openSession]);

  function continueOnDevice() {
    void openSession(
      { mode: "local_device" },
      () =>
        "Local sign-in is unavailable. Use the advanced operator-key option or ask your administrator.",
    );
  }

  function signIn(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    void openSession({ token }, (status) =>
      status === 401 ? "That operator key is not valid." : "Sign-in is temporarily unavailable.",
    );
  }

  return (
    <main className="flex min-h-dvh items-center justify-center bg-background px-4 py-10">
      <Card className="w-full max-w-md rounded-xl">
        <CardHeader>
          <div className="mb-2 flex size-10 items-center justify-center rounded-lg bg-primary/10 text-primary">
            <ShieldCheck className="size-5" aria-hidden />
          </div>
          <CardTitle className="font-serif text-3xl font-normal text-balance">
            Operator sign-in
          </CardTitle>
          <CardDescription className="text-pretty">
            Open the Company OS workspace on this device.
          </CardDescription>
        </CardHeader>
        <CardContent>
          <div className="space-y-4">
            {localLoginAvailable ? (
              <div className="rounded-xl border border-primary/25 bg-primary/5 p-4">
                <p className="text-sm font-medium text-foreground">
                  This device is running Company OS locally.
                </p>
                <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
                  Continue without copying a key. Your sign-in stays on this device.
                </p>
                <Button
                  className="mt-4 w-full"
                  type="button"
                  onClick={continueOnDevice}
                  disabled={busy}
                >
                  {busy ? "Opening Company OS…" : "Continue on this device"}
                </Button>
              </div>
            ) : null}

            {!localLoginAvailable && !keyLoginAvailable ? (
              <p role="alert" className="text-sm text-destructive">
                Sign-in is not configured. Start Company OS with its local launcher, or configure an
                operator key before opening the workspace.
              </p>
            ) : null}

            {keyLoginAvailable ? (
              <form className="space-y-4" onSubmit={signIn}>
                <div className="space-y-2">
                  <Label htmlFor="operator-key">Operator key</Label>
                  <Input
                    id="operator-key"
                    type="password"
                    value={token}
                    onChange={(event) => setToken(event.target.value)}
                    autoComplete="current-password"
                    autoFocus
                    required
                    aria-invalid={Boolean(error)}
                    aria-describedby={error ? "operator-login-error" : undefined}
                  />
                </div>
                <Button className="w-full" type="submit" disabled={busy || !token.trim()}>
                  {busy ? "Signing in…" : "Open Company OS"}
                </Button>
                <p className="text-xs text-muted-foreground text-pretty">
                  The key is stored in an HttpOnly session cookie and is not exposed to workspace
                  scripts. On the computer that runs Company OS, <code>company-os open</code> signs
                  you in without it.
                </p>
              </form>
            ) : null}
            {error ? (
              <p
                id="operator-login-error"
                role="alert"
                className="text-sm text-destructive text-pretty"
              >
                {error}
              </p>
            ) : null}
          </div>
        </CardContent>
      </Card>
    </main>
  );
}
