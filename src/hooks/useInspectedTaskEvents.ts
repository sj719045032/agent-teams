import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../lib/api";
import type { TaskEvent } from "../types";

export function useInspectedTaskEvents(inspectedTaskId: string | null) {
  const [events, setEvents] = useState<TaskEvent[]>([]);
  const inspectedTaskIdRef = useRef<string | null>(null);
  const reqSeqRef = useRef(0);

  const loadTaskEvents = useCallback(async (taskId: string) => {
    const reqSeq = ++reqSeqRef.current;
    setEvents((prev) =>
      prev.length > 0 && prev[0].taskId === taskId ? prev : []
    );
    try {
      const evs = await api.getTaskEvents(taskId);
      if (
        inspectedTaskIdRef.current !== taskId ||
        reqSeq !== reqSeqRef.current
      ) {
        return;
      }
      setEvents((prev) => {
        const byId = new Map<number, TaskEvent>();
        for (const item of evs) byId.set(item.id, item);
        for (const live of prev) {
          if (live.taskId === taskId && !byId.has(live.id)) {
            byId.set(live.id, live);
          }
        }
        return Array.from(byId.values()).sort((a, b) => a.id - b.id);
      });
    } catch {
      // ignore
    }
  }, []);

  useEffect(() => {
    inspectedTaskIdRef.current = inspectedTaskId;
    if (!inspectedTaskId) {
      reqSeqRef.current += 1;
      setEvents([]);
      return;
    }
    void loadTaskEvents(inspectedTaskId);
  }, [inspectedTaskId, loadTaskEvents]);

  const handleBridgeTaskEvent = useCallback((ev: TaskEvent) => {
    if (inspectedTaskIdRef.current !== ev.taskId) return;
    setEvents((prev) => {
      if (prev.length > 0 && prev[0].taskId !== ev.taskId) return [ev];
      if (prev.some((x) => x.id === ev.id)) return prev;
      return [...prev, ev];
    });
  }, []);

  return {
    inspectedTaskEvents: events,
    loadTaskEvents,
    handleBridgeTaskEvent,
  };
}
