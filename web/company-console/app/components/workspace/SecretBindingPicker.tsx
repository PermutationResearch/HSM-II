"use client";

import { useMemo } from "react";
import { KeyRound, ShieldCheck } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Label } from "@/app/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/app/components/ui/select";
import type { HsmCompanyCredential } from "@/app/lib/hsm-api-types";

export type SecretBindingValue = {
  scope: "agent" | "project" | "routine";
  providerKey: string;
  envVar: string;
};

export function SecretBindingPicker({
  credentials,
  value,
  onChange,
  label = "Secret binding",
}: {
  credentials: HsmCompanyCredential[];
  value: SecretBindingValue;
  onChange: (value: SecretBindingValue) => void;
  label?: string;
}) {
  const options = useMemo(
    () =>
      credentials.map((credential) => ({
        providerKey: credential.provider_key,
        envVar: credential.env_var ?? credential.provider_key.toUpperCase(),
        label: credential.label || credential.provider_key,
        redacted: credential.masked_preview || "stored securely",
      })),
    [credentials],
  );

  const selected = options.find((option) => option.providerKey === value.providerKey) ?? options[0];

  return (
    <div className="rounded-xl border border-admin-border bg-muted/20 p-4">
      <div className="flex items-start gap-3">
        <div className="flex size-9 shrink-0 items-center justify-center rounded-lg border border-admin-border bg-background">
          <KeyRound className="size-4 text-primary" strokeWidth={1.7} />
        </div>
        <div className="min-w-0 flex-1 space-y-3">
          <div>
            <Label className="text-sm font-medium">{label}</Label>
            <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
              Bind by safe metadata only. Runtime precedence resolves as agent &lt; project &lt; routine.
            </p>
          </div>

          <div className="grid gap-3 sm:grid-cols-[160px_1fr]">
            <Select
              value={value.scope}
              onValueChange={(scope) =>
                onChange({
                  ...value,
                  scope: scope === "agent" || scope === "project" || scope === "routine" ? scope : "routine",
                })
              }
            >
              <SelectTrigger>
                <SelectValue placeholder="Scope" />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="agent">Agent</SelectItem>
                <SelectItem value="project">Project</SelectItem>
                <SelectItem value="routine">Routine</SelectItem>
              </SelectContent>
            </Select>

            <Select
              value={value.providerKey || selected?.providerKey || ""}
              onValueChange={(providerKey) => {
                const next = options.find((option) => option.providerKey === providerKey);
                onChange({
                  ...value,
                  providerKey,
                  envVar: next?.envVar ?? value.envVar,
                });
              }}
            >
              <SelectTrigger>
                <SelectValue placeholder={options.length ? "Credential" : "No credentials yet"} />
              </SelectTrigger>
              <SelectContent>
                {options.map((option) => (
                  <SelectItem key={option.providerKey} value={option.providerKey}>
                    {option.label} · {option.envVar}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>

          <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <Badge variant="outline" className="gap-1">
              <ShieldCheck className="size-3" />
              metadata only
            </Badge>
            {selected ? (
              <>
                <span>{selected.envVar}</span>
                <span>{selected.redacted}</span>
              </>
            ) : (
              <span>Add credentials in Connectors to bind routines safely.</span>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
