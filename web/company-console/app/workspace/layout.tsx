import { WorkspaceProvider } from "@/app/context/WorkspaceContext";
import { PowerModeProvider } from "@/app/context/PowerModeContext";
import { ConsoleAppShell } from "@/app/components/console/ConsoleAppShell";

export default function WorkspaceLayout({ children }: { children: React.ReactNode }) {
  return (
    <WorkspaceProvider>
      <PowerModeProvider>
        <ConsoleAppShell>{children}</ConsoleAppShell>
      </PowerModeProvider>
    </WorkspaceProvider>
  );
}
