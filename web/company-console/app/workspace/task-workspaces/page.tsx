import { Suspense } from "react";
import { TaskWorkspaceViews } from "@/app/components/workspace/TaskWorkspaceViews";

export default function TaskWorkspacesPage() {
  return <Suspense fallback={<p role="status">Opening task workspace…</p>}><TaskWorkspaceViews /></Suspense>;
}
