import { api } from "./client";
import type { DashboardSummary } from "./types";
import type {
  HsmCompanyHealth,
  HsmCompanyStats,
  HsmHealthResponse,
} from "../lib/hsm-api-types";

export async function getHealth(): Promise<{ status: string }> {
  return api.get<HsmHealthResponse>("/api/health");
}

export async function getDashboardSummary(): Promise<DashboardSummary> {
  const stats = await api.get<HsmCompanyStats>("/api/console/stats");
  return {
    companyOsEnabled: stats.company_os,
    agentsEnabled: stats.agents_enabled,
    tasksInProgress: stats.tasks_in_progress,
    trailLines: stats.trail_lines,
    memoryFiles: stats.memory_markdown_files,
  };
}

export async function getCompanyHealth(): Promise<HsmCompanyHealth> {
  return api.get<HsmCompanyHealth>("/api/company/health");
}
