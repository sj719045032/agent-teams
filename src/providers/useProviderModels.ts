import { useCallback, useEffect, useState } from "react";
import type { ModelInfo } from "../types";
import type { DarkSelectOption } from "../components/DarkSelect";
import { api } from "../lib/api";
import { normalizeProviderId } from "./registry";

export function buildModelSelectOptions(
  models: ModelInfo[],
  currentValue: string,
  defaultLabel: string
): DarkSelectOption[] {
  const opts: DarkSelectOption[] = [
    { value: "", label: defaultLabel },
    ...models.map((m) => ({ value: m.id, label: m.label })),
  ];
  if (currentValue && !opts.some((o) => o.value === currentValue)) {
    opts.push({ value: currentValue, label: currentValue });
  }
  return opts;
}

interface UseProviderModelsResult {
  models: ModelInfo[];
  loading: boolean;
  refresh: () => Promise<ModelInfo[]>;
}

/**
 * Unified hook for discovering available models for any CLI provider (`agy`,
 * `codex`, `claude`, or future registered providers).
 */
export function useProviderModels(
  providerId: string | undefined,
  agyModels: ModelInfo[]
): UseProviderModelsResult {
  const normalized = normalizeProviderId(providerId);
  const [models, setModels] = useState<ModelInfo[]>(() =>
    normalized === "agy" ? agyModels : []
  );
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    let cancelled = false;
    if (normalized === "agy") {
      setModels(agyModels);
      setLoading(false);
      return;
    }
    setLoading(true);
    api
      .listAvailableModels(false, normalized)
      .then((list) => {
        if (!cancelled) setModels(list);
      })
      .catch(() => {
        if (!cancelled) setModels([]);
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [normalized, agyModels]);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const list = await api.listAvailableModels(true, normalized);
      setModels(list);
      return list;
    } finally {
      setLoading(false);
    }
  }, [normalized]);

  return { models, loading, refresh };
}
