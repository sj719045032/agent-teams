import React, { useMemo } from "react";
import type { TaskEvent } from "../../types";
import { useAppStore } from "../../store/appStore";
import { CopyButton } from "../CopyButton";
import { resolveLatestTaskOutput } from "./taskDrawerUtils";

/**
 * Isolated copy button subscribing to live task stream so token updates never
 * re-render the surrounding `TaskArtifactDrawer` shell.
 */
export const TaskOutputCopyButton: React.FC<{
  taskId: string;
  finalSummary: string | null | undefined;
  events: TaskEvent[];
  label: string;
}> = React.memo(({ taskId, finalSummary, events, label }) => {
  const liveStreamText = useAppStore((s) => s.taskStreams[taskId] ?? "");
  const latestOutputText = useMemo(
    () => resolveLatestTaskOutput(liveStreamText, finalSummary, events),
    [liveStreamText, finalSummary, events]
  );
  if (!latestOutputText) return null;
  return <CopyButton text={latestOutputText} label={label} />;
});
