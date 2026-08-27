"use client";

import { DbCxoPanel } from "@/app/components/workspace/DbCxoPanel";
import { TabsContent } from "@/app/components/ui/tabs";

export function IntelligenceDbCxoTab({ apiBase, companyId }: { apiBase: string; companyId: string }) {
  return <TabsContent value="db-cxo" className="pt-2"><DbCxoPanel apiBase={apiBase} companyId={companyId} /></TabsContent>;
}
