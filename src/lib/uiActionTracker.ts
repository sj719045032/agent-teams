import { api } from "./api";
import { isTauriRuntime } from "./appUpdater";

export type UiActionSurface =
  | "top_bar"
  | "composer"
  | "inline_task_card"
  | "topbar_tasks_popover"
  | "topbar_workflows_popover"
  | "workflow_widget"
  | "team_summary_row"
  | "topbar_projects_popover"
  | "projects_widget"
  | "task_drawer"
  | "team_drawer"
  | "settings";

type UiActionSink = (actionId: string, surface: UiActionSurface) => void;

let customSink: UiActionSink | null = null;

/**
 * Overrides the local UI click telemetry sink (for unit tests).
 * Pass `null` to restore the default Tauri SQLite sink.
 */
export function setUiActionTrackerSink(sink: UiActionSink | null): void {
  customSink = sink;
}

/**
 * Lightweight, non-blocking local UI button click counter.
 * Persists `(action_id, surface, click_count, last_clicked_at)` to local SQLite
 * via Tauri IPC when running in the desktop runtime, and never throws or blocks UI.
 */
export function trackUiAction(
  actionId: string,
  surface: UiActionSurface
): void {
  const cleanAction = actionId.trim();
  if (!cleanAction) return;
  if (customSink) {
    try {
      customSink(cleanAction, surface);
    } catch {
      // Never block user interaction on telemetry errors
    }
    return;
  }
  if (!isTauriRuntime()) return;
  void api.recordUiActionClick(cleanAction, surface).catch(() => {
    // Non-blocking best-effort local telemetry
  });
}
