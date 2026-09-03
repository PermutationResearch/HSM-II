import { InvestorDemoAccept } from "@/app/components/investor-demo/InvestorDemoAccept";

export const dynamic = "force-dynamic";

export default async function InvestorDemoAcceptPage({
  searchParams,
}: {
  searchParams: Promise<{ code?: string | string[] }>;
}) {
  const params = await searchParams;
  const code = Array.isArray(params.code) ? params.code[0] : params.code;
  return <InvestorDemoAccept initialCode={code ?? ""} />;
}
