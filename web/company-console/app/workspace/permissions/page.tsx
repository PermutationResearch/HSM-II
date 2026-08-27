import { CapabilityHome } from "@/app/components/workspace/CapabilityHome";
import { ProtectedAssignmentPanel } from "@/app/components/workspace/ProtectedAssignmentPanel";

export default function WorkspacePermissionsPage() {
  return (
    <div className="space-y-12">
      <CapabilityHome />
      <ProtectedAssignmentPanel />
    </div>
  );
}
