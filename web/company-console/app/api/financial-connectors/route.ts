import { FINANCIAL_CONNECTORS } from "@/app/lib/financial-connectors";

export async function GET() {
  return Response.json({
    version: 1,
    name: "Financial Agent Connections",
    description: "Curated discovery metadata. Listings do not imply configured credentials or live connectivity.",
    count: FINANCIAL_CONNECTORS.length,
    connectors: FINANCIAL_CONNECTORS,
  }, {
    headers: { "cache-control": "public, max-age=300" },
  });
}
