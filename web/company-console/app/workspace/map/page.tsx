import { CodeMapPanel } from "@/app/components/console/CodeMapPanel";

export default function WorkspaceCodeMapPage() {
  return (
    <div className="space-y-5">
      <header className="border-b border-border pb-4">
        <p className="pc-page-eyebrow">Spend &amp; system</p>
        <h1 className="pc-page-title">Code map</h1>
        <p className="pc-page-desc">
          Every source file in this checkout, sized by lines and colored by how often it changed recently.
        </p>
      </header>
      <CodeMapPanel />
    </div>
  );
}
