import React, { useMemo } from "react";
import { Loader2, Sparkles } from "lucide-react";
import type { Task, TaskEvent } from "../../types";
import { useAppStore } from "../../store/appStore";
import { useI18n } from "../../i18n";
import { MarkdownBlock } from "../MarkdownBlock";
import { CopyButton } from "../CopyButton";
import { StepActivityText } from "../StepActivityText";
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

/**
 * Isolated Summary tab panel subscribing to live task stream only while active.
 */
export const TaskSummaryPanel: React.FC<{
  task: Task;
  events: TaskEvent[];
  isRunning: boolean;
  onSwitchToTimeline: () => void;
}> = React.memo(({ task, events, isRunning, onSwitchToTimeline }) => {
  const { t, formatRelativeTime } = useI18n();
  const liveStreamText = useAppStore((s) => s.taskStreams[task.id] ?? "");
  const latestOutputText = useMemo(
    () => resolveLatestTaskOutput(liveStreamText, task.finalSummary, events),
    [liveStreamText, task.finalSummary, events]
  );

  if (!latestOutputText) {
    return (
      <div className="h-full flex flex-col items-center justify-center text-center text-slate-500 py-16 space-y-2">
        {isRunning ? (
          <>
            <Loader2 className="w-5 h-5 animate-spin text-indigo-400" />
            <div className="text-[13px] text-slate-300 max-w-md px-4 flex justify-center">
              <StepActivityText
                text={task.latestStepText}
                kind={task.latestStepKind}
                fallback={t("artifactDrawer.runningNoSummary")}
              />
            </div>
            <button
              onClick={onSwitchToTimeline}
              className="text-[12px] text-indigo-300 hover:underline cursor-pointer"
            >
              {t("artifactDrawer.switchToTimeline")}
            </button>
          </>
        ) : (
          <p className="text-[13px]">{t("artifactDrawer.noSummary")}</p>
        )}
      </div>
    );
  }

  return (
    <div className="w-full max-w-[1160px] mx-auto">
      <div className="flex items-center justify-between mb-3 text-[11px] text-slate-500">
        <span className="inline-flex items-center gap-1.5">
          <Sparkles className="w-3.5 h-3.5 text-indigo-400" />
          {isRunning
            ? t("artifactDrawer.livePreview")
            : t("artifactDrawer.finalOutput")}
        </span>
        <span>
          {t("artifactDrawer.updatedAt", {
            time: formatRelativeTime(task.lastActivityAt),
          })}
        </span>
      </div>
      <div className="rounded-2xl border border-line-subtle bg-card p-5">
        <MarkdownBlock
          content={latestOutputText}
          isStreaming={Boolean(liveStreamText && isRunning)}
          baseDir={task.workdir}
        />
      </div>
    </div>
  );
});
