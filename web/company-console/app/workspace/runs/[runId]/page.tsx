import { VerifiedRunTimeline } from "@/app/components/console/VerifiedRunTimeline";

export default async function WorkspaceVerifiedRunPage({ params }: { params: Promise<{ runId: string }> }) {
  const { runId } = await params;
  return (
    <div className="space-y-4">
      <div>
        <p className="pc-page-eyebrow">Evidence</p>
        <h1 className="pc-page-title">Verified run</h1>
        <p className="pc-page-desc">
          Inspect the run envelope, timeline evidence, browser proof, approval record, and mutation firewall before trusting or promoting the result.
        </p>
      </div>
      <VerifiedRunTimeline runId={runId} />
    </div>
  );
}
