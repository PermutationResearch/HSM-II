import OutsideAgents from "./OutsideAgents";

export const dynamic = "force-dynamic";

export default async function OutsideAgentsPage({ searchParams }: { searchParams: Promise<{ company_id?: string }> }) {
  const params = await searchParams;
  return <OutsideAgents companyId={params.company_id ?? ""} />;
}
