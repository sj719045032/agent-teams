import type React from "react";
import { useCallback, useEffect, useRef, useSyncExternalStore } from "react";
import { isTauriRuntime } from "../lib/appUpdater";
import {
  FrontendAnomalyKind,
  frontendTelemetry,
  type FrontendTelemetrySnapshot,
  type FrontendTelemetryStore,
} from "../lib/frontendTelemetry";
import { formatDurationCompact } from "../components/settings/diagnostics/telemetryFormatters";
import type { TranslationKey } from "../i18n";

type TranslateFn = (
  key: TranslationKey,
  vars?: Record<string, string | number>
) => string;

export function useFrontendTelemetry(
  store: FrontendTelemetryStore = frontendTelemetry
): FrontendTelemetrySnapshot {
  return useSyncExternalStore(
    store.subscribe,
    store.getSnapshot,
    store.getSnapshot
  );
}

export function useFrontendTelemetrySelector<T>(
  selector: (snapshot: FrontendTelemetrySnapshot) => T,
  isEqual: (a: T, b: T) => boolean = Object.is,
  store: FrontendTelemetryStore = frontendTelemetry
): T {
  const selectorRef = useRef(selector);
  selectorRef.current = selector;
  const isEqualRef = useRef(isEqual);
  isEqualRef.current = isEqual;

  const cacheRef = useRef<{
    hasValue: boolean;
    snapshot?: FrontendTelemetrySnapshot;
    selector?: (snapshot: FrontendTelemetrySnapshot) => T;
    value?: T;
  }>({ hasValue: false });

  const getSelectedSnapshot = useCallback((): T => {
    const snap = store.getSnapshot();
    const sel = selectorRef.current;
    const cache = cacheRef.current;

    if (
      cache.hasValue &&
      Object.is(cache.snapshot, snap) &&
      Object.is(cache.selector, sel)
    ) {
      return cache.value as T;
    }

    const nextValue = sel(snap);
    cache.snapshot = snap;
    cache.selector = sel;
    if (cache.hasValue && isEqualRef.current(cache.value as T, nextValue)) {
      return cache.value as T;
    }

    cache.hasValue = true;
    cache.value = nextValue;
    return nextValue;
  }, [store]);

  return useSyncExternalStore(
    store.subscribe,
    getSelectedSnapshot,
    getSelectedSnapshot
  );
}

export function useFrontendObservability(
  showToast: (type: "info" | "success" | "error", text: string) => void,
  t: TranslateFn
): React.ProfilerOnRenderCallback {
  const tRef = useRef(t);
  tRef.current = t;

  useEffect(() => {
    return frontendTelemetry.onAnomalyAlert((evt) => {
      if (evt.kind === FrontendAnomalyKind.SlowIpc && isTauriRuntime()) {
        showToast(
          "info",
          tRef.current("settings.diagnostics.slowIpcToast", {
            command: evt.source,
            duration: formatDurationCompact(evt.durationMs ?? 0),
          })
        );
      } else if (evt.kind === FrontendAnomalyKind.RenderError) {
        showToast(
          "error",
          tRef.current("settings.diagnostics.renderErrorToast", {
            source: evt.source,
          })
        );
      }
    });
  }, [showToast]);

  return useCallback<React.ProfilerOnRenderCallback>(
    (id, phase, actualDuration) => {
      frontendTelemetry.recordRenderTiming({
        id,
        phase,
        actualDurationMs: actualDuration,
      });
    },
    []
  );
}
