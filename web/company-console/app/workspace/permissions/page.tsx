import { CapabilityHome } from "@/app/components/workspace/CapabilityHome";
import { CustomerAgentAccessPanel } from "@/app/components/workspace/CustomerAgentAccessPanel";
import { ProtectedAssignmentPanel } from "@/app/components/workspace/ProtectedAssignmentPanel";

export default function WorkspacePermissionsPage() {
  return (
    <div className="space-y-12">
      <CapabilityHome />
      <ProtectedAssignmentPanel />
      <CustomerAgentAccessPanel />
    </div>
  );
}
