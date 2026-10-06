"use client";

import { FormEvent, useState } from "react";
import { ShieldCheck } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { checkEmailHref, signInDestination } from "@/app/lib/sign-in-navigation";

declare global {
  interface Window {
    hsmDesktop?: { openSignInBrowser: () => Promise<boolean> };
  }
}

export default function OperatorLoginPage() {
  const [email, setEmail] = useState("");
  const [token, setToken] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [showAdvanced, setShowAdvanced] = useState(false);

  function destinationAfterSignIn(): string {
    return signInDestination(window.location.search);
  }

  async function requestEmailSignIn(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setBusy(true);
    setError("");
    try {
      const response = await fetch("/api/human-email-signin/start", {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ email }),
        cache: "no-store",
      });
      if (!response.ok) {
        setError(response.status === 503
          ? "Email sign-in is unavailable on this Company OS server. Ask your administrator to configure delivery."
          : "Email sign-in could not start. Please try again.");
        return;
      }
      if (window.hsmDesktop) {
        try { await window.hsmDesktop.openSignInBrowser(); } catch { /* The desktop window can still wait for verification. */ }
      }
      window.location.assign(checkEmailHref(window.location.search));
    } catch {
      setError("The Console could not be reached. Check that it is running and try again.");
    } finally {
      setBusy(false);
    }
  }

  async function establishHumanSession() {
    const response = await fetch("/api/human-session", {
      method: "POST",
      credentials: "same-origin",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({}),
    });
    if (!response.ok) {
      throw new Error("This device could not be signed in. Ask your administrator to authorize it.");
    }
  }

  async function continueOnDevice() {
    setBusy(true);
    setError("");
    try {
      const response = await fetch("/api/operator-session", {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ mode: "local_device" }),
      });
      if (!response.ok) {
        setError("Local sign-in is unavailable. Use the advanced operator-key option or ask your administrator.");
        return;
      }
      await establishHumanSession();
      window.location.assign(destinationAfterSignIn());
    } catch (error) {
      setError(error instanceof Error ? error.message : "The Console could not be reached. Check that it is running and try again.");
    } finally {
      setBusy(false);
    }
  }

  async function signIn(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setBusy(true);
    setError("");
    try {
      const response = await fetch("/api/operator-session", {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ token }),
      });
      if (!response.ok) {
        setError(response.status === 401 ? "That operator key is not valid." : "Sign-in is temporarily unavailable.");
        return;
      }
      await establishHumanSession();
      window.location.assign(destinationAfterSignIn());
    } catch (error) {
      setError(error instanceof Error ? error.message : "The Console could not be reached. Check that it is running and try again.");
    } finally {
      setBusy(false);
    }
  }

  return (
    <main className="flex min-h-dvh items-center justify-center bg-background px-4 py-10">
      <Card className="w-full max-w-md rounded-xl">
        <CardHeader>
          <div className="mb-2 flex size-10 items-center justify-center rounded-lg bg-primary/10 text-primary">
            <ShieldCheck className="size-5" aria-hidden />
          </div>
          <CardTitle className="font-serif text-3xl font-normal text-balance">Sign in to Company OS</CardTitle>
          <CardDescription className="text-pretty">
            Use your email to connect this device to your Company OS account.
          </CardDescription>
        </CardHeader>
        <CardContent>
          <div className="space-y-4">
            <form className="space-y-3" onSubmit={requestEmailSignIn}>
              <Label htmlFor="sign-in-email">Work email</Label>
              <Input
                id="sign-in-email"
                type="email"
                value={email}
                onChange={(event) => setEmail(event.target.value)}
                autoComplete="email"
                required
                aria-invalid={Boolean(error)}
                aria-describedby={error ? "operator-login-error" : undefined}
              />
              <Button className="w-full" type="submit" disabled={busy || !email.trim()}>
                {busy ? "Requesting sign-in link…" : "Email me a sign-in link"}
              </Button>
              <p className="text-xs leading-relaxed text-muted-foreground">
                We’ll send a one-time link to sign in or create an account. Company access still follows its invitation and approval rules.
              </p>
            </form>

            <button
              type="button"
              className="text-xs text-muted-foreground underline-offset-2 hover:text-foreground hover:underline"
              onClick={() => setShowAdvanced((value) => !value)}
              aria-expanded={showAdvanced}
            >
              {showAdvanced ? "Hide advanced sign-in" : "Use local or operator sign-in"}
            </button>

            {showAdvanced ? (
              <div className="space-y-4 border-t pt-4">
                <div className="rounded-xl border border-primary/25 bg-primary/5 p-4">
                  <p className="text-sm font-medium text-foreground">Local operator</p>
                  <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
                    Continue with this server’s configured local operator access.
                  </p>
                  <Button className="mt-4 w-full" type="button" onClick={() => void continueOnDevice()} disabled={busy}>
                    {busy ? "Opening Company OS…" : "Continue on this device"}
                  </Button>
                </div>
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
                  The key is stored in an HttpOnly session cookie and is not exposed to workspace scripts.
                </p>
                </form>
              </div>
            ) : null}
            {error ? (
              <p id="operator-login-error" role="alert" className="text-sm text-destructive text-pretty">
                {error}
              </p>
            ) : null}
          </div>
        </CardContent>
      </Card>
    </main>
  );
}
