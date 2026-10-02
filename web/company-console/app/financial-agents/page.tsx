import type { Metadata } from "next";
import { FinancialAgentHub } from "./FinancialAgentHub";

export const metadata: Metadata = {
  title: "Financial Agent Connections · Company OS",
  description: "A curated directory of market data, trading venue, on-chain and agent interfaces.",
};

export default function FinancialAgentsPage() {
  return <FinancialAgentHub />;
}
