import { useEffect, useMemo } from "react";
import type { Task, TaskArchivePreflight } from "../types";
import { api } from "../lib/api";
import { appStore, useAppStore, type AppStore } from "../store/appStore";
import {
  computeTaskArchiveFingerprint,
  isTaskArchivePreflightCandidate,
} from "../utils/closureSafety";

export const DEFAULT_ARCHIVE_PREFLIGHT_TTL_MS = 10_000;

export interface RefreshTaskArchivePreflightsOptions {
  store?: AppStore;
  fetcher?: (taskIds: string[]) => Promise<TaskArchivePreflight[]>;
  ttlMs?: number;
  now?: () => number;
  inFlightIds?: Set<string>;
}

const defaultInFlightIds = new Set<string>();

/**
 * Pure, non-blocking batch preflight coordinator for archive-eligible tasks
 * (`done` tasks, plus `stopped`/`error` tasks owning an isolated worktree).
 *
 * - Never blocks initial list rendering (sync fallback from `assessTaskArchiveSafety`
 *   paints immediately; this runs asynchronously in the background).
 * - Deduplicates overlapping requests via `inFlightIds`.
 * - Guards against stale IPC races by verifying each task's archive fingerprint still
 *   matches before committing results into `appStore`.
 */
export async function refreshTaskArchivePreflights(
  tasks: Task[],
  options: RefreshTaskArchivePreflightsOptions = {}
): Promise<TaskArchivePreflight[]> {
  const store = options.store ?? appStore;
  const fetcher = options.fetcher ?? ((ids: string[]) => api.preflightArchiveTasks(ids));
  const ttlMs = options.ttlMs ?? DEFAULT_ARCHIVE_PREFLIGHT_TTL_MS;
  const nowFn = options.now ?? (() => Date.now());
  const inFlight = options.inFlightIds ?? defaultInFlightIds;

  const state = store.getState();
  const now = nowFn();

  const fingerprintsById = new Map<string, string>();
  const targetIds: string[] = [];

  for (const task of tasks) {
    if (!isTaskArchivePreflightCandidate(task)) continue;
    if (fingerprintsById.has(task.id) || inFlight.has(task.id)) continue;

    const fp = computeTaskArchiveFingerprint(task);
    const meta = state.taskArchivePreflightMeta[task.id];
    const hasPreflight = task.id in state.taskArchivePreflights;
    const isFresh =
      hasPreflight &&
      meta !== undefined &&
      meta.fingerprint === fp &&
      now - meta.fetchedAt < ttlMs;

    if (isFresh) continue;

    fingerprintsById.set(task.id, fp);
    targetIds.push(task.id);
  }

  if (targetIds.length === 0) {
    return [];
  }

  for (const id of targetIds) {
    inFlight.add(id);
  }

  try {
    const fetched = await fetcher(targetIds);
    const latestTasksById = new Map<string, Task>();
    for (const t of store.getState().tasks) {
      latestTasksById.set(t.id, t);
    }

    const fetchedAt = nowFn();
    const validEntries: Array<{
      preflight: TaskArchivePreflight;
      fingerprint: string;
      fetchedAt: number;
    }> = [];

    for (const preflight of fetched) {
      const expectedFp = fingerprintsById.get(preflight.taskId);
      if (!expectedFp) continue;
      const currentTask = latestTasksById.get(preflight.taskId);
      // If the task exists in store and has mutated since the request started, discard stale data.
      if (
        currentTask &&
        computeTaskArchiveFingerprint(currentTask) !== expectedFp
      ) {
        continue;
      }
      validEntries.push({
        preflight,
        fingerprint: expectedFp,
        fetchedAt,
      });
    }

    if (validEntries.length > 0) {
      store.upsertTaskArchivePreflights(validEntries);
    }
    return validEntries.map((e) => e.preflight);
  } catch {
    // Non-blocking background enrichment: silent fallback to synchronous local preflight.
    return [];
  } finally {
    for (const id of targetIds) {
      inFlight.delete(id);
    }
  }
}

/**
 * Triggers non-blocking background `preflight_archive_tasks` reconciliation for
 * archive-eligible tasks whenever a task list surface is visible, candidate task
 * fingerprints change, or orchestration context (`workflowRuns` / `pendingContinuations`)
 * invalidates cached entries.
 */
export function useTaskArchivePreflights(
  tasks: Task[],
  enabled: boolean,
  options?: { ttlMs?: number }
): void {
  const workflowRuns = useAppStore((s) => s.workflowRuns);
  const pendingContinuations = useAppStore((s) => s.pendingContinuations);

  const candidates = useMemo(
    () => (enabled ? tasks.filter(isTaskArchivePreflightCandidate) : []),
    [enabled, tasks]
  );
  const queryKey = useMemo(() => {
    if (!enabled || candidates.length === 0) return "";
    return candidates
      .map((t) => `${t.id}:${computeTaskArchiveFingerprint(t)}`)
      .sort()
      .join(";");
  }, [enabled, candidates]);

  const orchestrationKey = useMemo(() => {
    if (!enabled || candidates.length === 0) return "";
    const wfKey = workflowRuns
      .map((r) => `${r.id}:${r.status}`)
      .sort()
      .join(",");
    const contKey = pendingContinuations
      .map((c) => c.id)
      .sort()
      .join(",");
    return `${wfKey}|${contKey}`;
  }, [enabled, candidates.length, workflowRuns, pendingContinuations]);

  const ttlMs = options?.ttlMs;

  useEffect(() => {
    if (!enabled || !queryKey) return;
    void refreshTaskArchivePreflights(candidates, { ttlMs });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [enabled, queryKey, orchestrationKey, ttlMs]);
}
