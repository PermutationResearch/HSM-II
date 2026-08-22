"use client";

import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Card, CardContent, CardHeader, CardTitle, CardDescription } from "@/app/components/ui/card";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Badge } from "@/app/components/ui/badge";
import { ScrollArea } from "@/app/components/ui/scroll-area";
import { isRecordValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";

type DashboardResponse = { dashboards: JsonObject[] };
type CheckResponse = { checks: JsonObject[] };

function readJsonValue(response: Response): Promise<JsonValue | null> {
  return response.json().catch(() => null);
}

function responseObject(value: JsonValue | null): JsonObject {
  return isRecordValue(value) ? value : {};
}

function responseRows(value: JsonValue | null, key: "dashboards" | "checks"): JsonObject[] {
  const body = responseObject(value);
  return Array.isArray(body[key]) ? body[key].filter(isRecordValue) : [];
}

export function DbCxoPanel({ apiBase, companyId }: { apiBase: string; companyId: string }) {
  const qc = useQueryClient();
  const [dbUrl, setDbUrl] = useState("");
  const [previewJson, setPreviewJson] = useState<string>("");

  const dashboards = useQuery({
    queryKey: ["hsm", "cxo-dashboards", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/intelligence/dashboards`);
      if (!r.ok) throw new Error(`${r.status}`);
      return { dashboards: responseRows(await readJsonValue(r), "dashboards") } satisfies DashboardResponse;
    },
    enabled: !!companyId,
  });

  const checks = useQuery({
    queryKey: ["hsm", "cxo-checks", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/intelligence/checks`);
      if (!r.ok) throw new Error(`${r.status}`);
      return { checks: responseRows(await readJsonValue(r), "checks") } satisfies CheckResponse;
    },
    enabled: !!companyId,
  });

  const preview = useMutation({
    mutationFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/intelligence/db-preview`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ database_url: dbUrl.trim(), max_tables: 8, sample_rows: 2 }),
      });
      const j = responseObject(await readJsonValue(r));
      if (!r.ok) throw new Error(String(j.error ?? r.status));
      return j;
    },
    onSuccess: (data) => {
      setPreviewJson(JSON.stringify(data, null, 2));
    },
  });

  const promote = useMutation({
    mutationFn: async () => {
      let previewData: JsonValue = {};
      if (previewJson.trim()) {
        try {
          previewData = JSON.parse(previewJson);
        } catch {
          throw new Error("Preview JSON is invalid.");
        }
      }
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/intelligence/db-preview/promote`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ preview: previewData, promoted_by: "operator-ui" }),
        },
      );
      const j = responseObject(await readJsonValue(r));
      if (!r.ok) throw new Error(String(j.error ?? r.status));
      return j;
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["hsm", "cxo-dashboards", apiBase, companyId] });
      void qc.invalidateQueries({ queryKey: ["hsm", "cxo-checks", apiBase, companyId] });
    },
  });

  return (
    <div className="space-y-4">
      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-2">
          <CardTitle className="text-base">DB → CXO preview</CardTitle>
          <CardDescription>
            Inspect a Postgres database (credentials not stored), then promote dashboards and scheduled checks.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-3">
          <Input
            className="h-8 border-admin-border bg-black/20 font-mono text-xs"
            placeholder="postgres://user:pass@host:5432/dbname"
            value={dbUrl}
            onChange={(e) => setDbUrl(e.target.value)}
          />
          <div className="flex flex-wrap gap-2">
            <Button
              size="sm"
              variant="outline"
              className="h-7 border-admin-border text-[11px]"
              disabled={!dbUrl.trim() || preview.isPending}
              onClick={() => preview.mutate()}
            >
              {preview.isPending ? "Scanning…" : "Run db-preview"}
            </Button>
            <Button
              size="sm"
              variant="outline"
              className="h-7 border-admin-border text-[11px]"
              disabled={!previewJson.trim() || promote.isPending}
              onClick={() => promote.mutate()}
            >
              {promote.isPending ? "Promoting…" : "Promote to product"}
            </Button>
          </div>
          {preview.isError ? (
            <p className="text-[11px] text-destructive">
              {preview.error instanceof Error ? preview.error.message : "Preview failed"}
            </p>
          ) : null}
          {promote.isSuccess ? (
            <p className="text-[11px] text-green-400">Promoted — activate dashboard from list below.</p>
          ) : null}
          <textarea
            className="min-h-40 w-full resize-y rounded border border-admin-border bg-black/20 p-2 font-mono text-[10px] text-foreground/90"
            value={previewJson}
            onChange={(e) => setPreviewJson(e.target.value)}
            placeholder="db-preview JSON appears here…"
          />
        </CardContent>
      </Card>

      <div className="grid gap-4 lg:grid-cols-2">
        <Card className="pc-panel border-admin-border">
          <CardHeader className="pb-2">
            <CardTitle className="text-base">Persisted dashboards</CardTitle>
          </CardHeader>
          <CardContent className="p-0">
            <ScrollArea className="h-48">
              {(dashboards.data?.dashboards ?? []).map((d) => (
                <div
                  key={String(d.id)}
                  className="flex items-center justify-between border-b border-admin-border px-3 py-2 text-[11px]"
                >
                  <span>{String(d.title ?? d.version)}</span>
                  <Badge variant="outline" className="text-[9px]">
                    {String(d.status ?? "draft")}
                  </Badge>
                </div>
              ))}
              {!dashboards.data?.dashboards?.length ? (
                <p className="px-3 py-4 text-sm text-muted-foreground">No persisted dashboards yet.</p>
              ) : null}
            </ScrollArea>
          </CardContent>
        </Card>
        <Card className="pc-panel border-admin-border">
          <CardHeader className="pb-2">
            <CardTitle className="text-base">Scheduled checks</CardTitle>
          </CardHeader>
          <CardContent className="p-0">
            <ScrollArea className="h-48">
              {(checks.data?.checks ?? []).map((c) => (
                <div
                  key={String(c.id)}
                  className="flex items-center justify-between border-b border-admin-border px-3 py-2 text-[11px]"
                >
                  <span>{String(c.title)}</span>
                  <Badge variant="outline" className="text-[9px]">
                    {String(c.status ?? "active")}
                  </Badge>
                </div>
              ))}
              {!checks.data?.checks?.length ? (
                <p className="px-3 py-4 text-sm text-muted-foreground">No installed checks yet.</p>
              ) : null}
            </ScrollArea>
          </CardContent>
        </Card>
      </div>
    </div>
  );
}
