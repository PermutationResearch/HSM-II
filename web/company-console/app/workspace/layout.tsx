import { WorkspaceProvider } from "@/app/context/WorkspaceContext";
import { ExecutionProfileProvider } from "@/app/context/ExecutionProfileContext";
import { PowerModeProvider } from "@/app/context/PowerModeContext";
import { ConsoleAppShell } from "@/app/components/console/ConsoleAppShell";

export default function WorkspaceLayout({ children }: { children: React.ReactNode }) {
  return (
    <WorkspaceProvider>
      <PowerModeProvider>
        <ExecutionProfileProvider>
          <ConsoleAppShell>{children}</ConsoleAppShell>
        </ExecutionProfileProvider>
      </PowerModeProvider>
    </WorkspaceProvider>
  );
}
