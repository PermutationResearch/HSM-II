import { RustSpacePanel } from "@/app/components/console/RustSpacePanel";

export default function WorkspaceRustSpacePage() {
  return (
    <div className="space-y-5">
      <header className="border-b border-border pb-4">
        <p className="pc-page-eyebrow">Spend &amp; system</p>
        <h1 className="pc-page-title">Build &amp; disk</h1>
        <p className="pc-page-desc">
          Inspect this workspace’s build output, Cargo caches, and Rust toolchains before reclaiming space.
        </p>
      </header>
      <RustSpacePanel />
    </div>
  );
}
