"use client";

import { useState } from "react";
import { PackagePlus, PlugZap } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { Textarea } from "@/app/components/ui/textarea";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { useCompanyCredentials } from "@/app/lib/hsm-queries";
import { SecretBindingPicker, type SecretBindingValue } from "@/app/components/workspace/SecretBindingPicker";

export function PluginConnectorConfigPanel() {
  const { apiBase, companyId } = useWorkspace();
  const { data: credentials = [] } = useCompanyCredentials(apiBase, companyId);
  const [pluginName, setPluginName] = useState("workspace-diff-reviewer");
  const [resource, setResource] = useState("managed_resource:workspace");
  const [schema, setSchema] = useState('{"mode":"split","requires_approval":true}');
  const [binding, setBinding] = useState<SecretBindingValue>({ scope: "project", providerKey: "", envVar: "" });

  return (
    <div className="space-y-4 rounded-xl border border-admin-border bg-card p-4">
      <div className="flex items-center gap-2">
        <PlugZap className="size-4 text-primary" />
        <h2 className="text-sm font-semibold">Plugin / connector config</h2>
      </div>
      <div className="grid gap-3 sm:grid-cols-2">
        <div className="space-y-2">
          <Label>Plugin package</Label>
          <Input value={pluginName} onChange={(e) => setPluginName(e.target.value)} />
        </div>
        <div className="space-y-2">
          <Label>Managed resource</Label>
          <Input value={resource} onChange={(e) => setResource(e.target.value)} />
        </div>
      </div>
      <SecretBindingPicker credentials={credentials} value={binding} onChange={setBinding} label="Config secret binding" />
      <div className="space-y-2">
        <Label>Config schema preview</Label>
        <Textarea value={schema} onChange={(e) => setSchema(e.target.value)} className="font-mono text-xs" />
      </div>
      <Button className="gap-2">
        <PackagePlus className="size-4" />
        Save plugin config
      </Button>
    </div>
  );
}
