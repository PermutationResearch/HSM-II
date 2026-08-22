"use client";

import { FormEvent, useState } from "react";
import { ShieldCheck } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";

export default function OperatorLoginPage() {
  const [token, setToken] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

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
      window.location.assign("/workspace/start");
    } catch {
      setError("The Console could not be reached. Check that it is running and try again.");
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
          <CardTitle className="font-serif text-3xl font-normal text-balance">Operator sign-in</CardTitle>
          <CardDescription className="text-pretty">
            Enter the private operator key to open the Company OS workspace on this device.
          </CardDescription>
        </CardHeader>
        <CardContent>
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
              {error ? (
                <p id="operator-login-error" role="alert" className="text-sm text-destructive text-pretty">
                  {error}
                </p>
              ) : null}
            </div>
            <Button className="w-full" type="submit" disabled={busy || !token.trim()}>
              {busy ? "Signing in…" : "Open Company OS"}
            </Button>
            <p className="text-xs text-muted-foreground text-pretty">
              The key is stored in an HttpOnly session cookie and is not exposed to workspace scripts.
            </p>
          </form>
        </CardContent>
      </Card>
    </main>
  );
}
