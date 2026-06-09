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
import {
  defaultPowerModeState,
  isFeatureVisible,
  POWER_MODE_COOKIE_KEY,
  POWER_MODE_OFF_FEATURES,
  POWER_MODE_ON_FEATURES,
  readPowerModeFromStorage,
  serializePowerModeCookie,
  writePowerModeToStorage,
  type PowerFeatureKey,
  type PowerModeState,
} from "@/app/lib/power-mode";
import { isLabFeatureConfigurable } from "@/app/lib/lab-capabilities";

type PowerModeContextValue = {
  state: PowerModeState;
  setPowerMode: (on: boolean) => void;
  setFeature: (key: PowerFeatureKey, enabled: boolean) => void;
  setRalphIterations: (n: number) => void;
  disableDangerousFeatures: () => void;
  isFeatureVisible: (key: PowerFeatureKey) => boolean;
};

const PowerModeContext = createContext<PowerModeContextValue | null>(null);

function syncCookie(state: PowerModeState) {
  if (typeof document === "undefined") return;
  const value = serializePowerModeCookie(state);
  const maxAge = 60 * 60 * 24 * 30;
  document.cookie = `${POWER_MODE_COOKIE_KEY}=${value}; path=/; max-age=${maxAge}; SameSite=Lax`;
}

export function PowerModeProvider({ children }: { children: ReactNode }) {
  const [state, setState] = useState<PowerModeState>(defaultPowerModeState);
  const [hydrated, setHydrated] = useState(false);

  useEffect(() => {
    setState(readPowerModeFromStorage());
    setHydrated(true);
  }, []);

  useEffect(() => {
    if (!hydrated) return;
    writePowerModeToStorage(state);
    syncCookie(state);
  }, [state, hydrated]);

  const setPowerMode = useCallback((on: boolean) => {
    setState((prev) => ({
      ...prev,
      powerMode: on,
      enabledFeatures: on ? { ...POWER_MODE_ON_FEATURES } : { ...POWER_MODE_OFF_FEATURES },
      ralphIterations: on && prev.enabledFeatures.ralphLoop ? Math.max(prev.ralphIterations, 2) : 0,
    }));
  }, []);

  const setFeature = useCallback((key: PowerFeatureKey, enabled: boolean) => {
    if (enabled && !isLabFeatureConfigurable(key)) return;
    setState((prev) => ({
      ...prev,
      enabledFeatures: { ...prev.enabledFeatures, [key]: enabled },
    }));
  }, []);

  const setRalphIterations = useCallback((n: number) => {
    setState((prev) => ({
      ...prev,
      ralphIterations: Math.max(0, Math.min(5, Math.round(n))),
    }));
  }, []);

  const disableDangerousFeatures = useCallback(() => {
    setState((prev) => ({
      ...prev,
      powerMode: true,
      enabledFeatures: {
        ...prev.enabledFeatures,
        rlmRepl: false,
        ralphLoop: false,
        browserSnapshots: false,
      },
      ralphIterations: 0,
    }));
  }, []);

  const value = useMemo(
    () => ({
      state,
      setPowerMode,
      setFeature,
      setRalphIterations,
      disableDangerousFeatures,
      isFeatureVisible: (key: PowerFeatureKey) => isFeatureVisible(state, key),
    }),
    [state, setPowerMode, setFeature, setRalphIterations, disableDangerousFeatures],
  );

  return <PowerModeContext.Provider value={value}>{children}</PowerModeContext.Provider>;
}

export function usePowerMode(): PowerModeContextValue {
  const ctx = useContext(PowerModeContext);
  if (!ctx) {
    throw new Error("usePowerMode must be used within PowerModeProvider");
  }
  return ctx;
}
