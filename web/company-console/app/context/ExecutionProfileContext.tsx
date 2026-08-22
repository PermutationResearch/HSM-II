"use client";

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { usePowerMode } from "@/app/context/PowerModeContext";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { listExecutionBackends } from "@/app/lib/execution-controller-client";
import {
  DEFAULT_EXECUTION_PROFILE,
  EXECUTION_PROFILE_COOKIE_KEY,
  normalizeExecutionProfileId,
  operatorTierFromPowerMode,
  previewAutoLaneLabel,
  profilesForConsole,
  readExecutionProfileFromStorage,
  serializeExecutionProfileCookie,
  writeExecutionProfileToStorage,
  type ExecutionProfileId,
  type ExecutionProfileTier,
  type RegistryBackendRow,
} from "@/app/lib/execution-profiles";

type ExecutionProfileContextValue = {
  profileId: ExecutionProfileId;
  setProfileId: (id: ExecutionProfileId) => void;
  tier: ExecutionProfileTier;
  registry: RegistryBackendRow[];
  registryLoading: boolean;
  /** What Auto would pick given current registry (header subtitle). */
  autoLanePreview: string;
};

const ExecutionProfileContext = createContext<ExecutionProfileContextValue | null>(null);

function syncProfileCookie(profileId: ExecutionProfileId) {
  if (!globalThis.document) return;
  const value = encodeURIComponent(serializeExecutionProfileCookie(profileId));
  const maxAge = 60 * 60 * 24 * 30;
  globalThis.document.cookie = `${EXECUTION_PROFILE_COOKIE_KEY}=${value}; path=/; max-age=${maxAge}; SameSite=Lax`;
}

export function ExecutionProfileProvider({ children }: { children: ReactNode }) {
  const { companyId, apiBase } = useWorkspace();
  const { state: power } = usePowerMode();
  const [profileId, setProfileIdState] = useState<ExecutionProfileId>(DEFAULT_EXECUTION_PROFILE);
  const [registry, setRegistry] = useState<RegistryBackendRow[]>([]);
  const [registryLoading, setRegistryLoading] = useState(false);

  const tier = useMemo(
    () =>
      operatorTierFromPowerMode(
        power.powerMode,
        Boolean(power.enabledFeatures.traceRouter),
      ),
    [power.powerMode, power.enabledFeatures.traceRouter],
  );

  const autoLanePreview = useMemo(() => previewAutoLaneLabel(registry), [registry]);

  useEffect(() => {
    if (!companyId) {
      setProfileIdState(DEFAULT_EXECUTION_PROFILE);
      return;
    }
    const stored = readExecutionProfileFromStorage(companyId);
    setProfileIdState(stored === "standard" ? DEFAULT_EXECUTION_PROFILE : stored);
  }, [companyId]);

  useEffect(() => {
    syncProfileCookie(profileId);
  }, [profileId]);

  useEffect(() => {
    if (!apiBase) {
      setRegistry([]);
      return;
    }
    setRegistryLoading(true);
    const tick = () =>
      listExecutionBackends(apiBase)
        .then((r) =>
          setRegistry(r.backends.map((b) => ({ id: b.id, available: b.available }))),
        )
        .catch(() => setRegistry([]))
        .finally(() => setRegistryLoading(false));

    tick();
    const id = window.setInterval(tick, 30_000);
    return () => window.clearInterval(id);
  }, [apiBase]);

  const setProfileId = useCallback(
    (id: ExecutionProfileId) => {
      const normalized = normalizeExecutionProfileId(id);
      const allowed = profilesForConsole(
        power.powerMode,
        Boolean(power.enabledFeatures.traceRouter),
      ).some((p) => p.id === normalized);
      const next = allowed ? normalized : DEFAULT_EXECUTION_PROFILE;
      setProfileIdState(next);
      if (companyId) writeExecutionProfileToStorage(companyId, next);
      syncProfileCookie(next);
    },
    [companyId, power.powerMode, power.enabledFeatures.traceRouter],
  );

  const value = useMemo(
    () => ({
      profileId,
      setProfileId,
      tier,
      registry,
      registryLoading,
      autoLanePreview,
    }),
    [profileId, setProfileId, tier, registry, registryLoading, autoLanePreview],
  );

  return (
    <ExecutionProfileContext.Provider value={value}>{children}</ExecutionProfileContext.Provider>
  );
}

export function useExecutionProfile(): ExecutionProfileContextValue {
  const ctx = useContext(ExecutionProfileContext);
  if (!ctx) {
    throw new Error("useExecutionProfile must be used within ExecutionProfileProvider");
  }
  return ctx;
}
