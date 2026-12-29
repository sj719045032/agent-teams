import React, { useMemo } from "react";
import { Loader2 } from "lucide-react";
import type { Task, TaskEvent } from "../types";
import { formatDuration } from "../lib/format";
import { useI18n } from "../i18n";
import { useAppStore } from "../store/appStore";
import { isTaskRunning } from "../utils/status";
import { StepActivityText } from "./StepActivityText";
import {
  BACKGROUND_TOOL_AGE_DELTA_MS,
  QUIET_WAIT_THRESHOLD_MS,
  ToolStatus,
  buildTimelineItems,
  parseToolEvent,
  resolveStandaloneRunningStatus,
  type StandaloneRunningStatus,
  type ToolSeverity,
} from "./timeline/timelineParser";
import {
  AgentLiveStreamBubble,
  TimelineItemRow,
} from "./timeline/TimelineItemRow";

export {
  ToolStatus,
  parseToolEvent,
  resolveStandaloneRunningStatus,
  type StandaloneRunningStatus,
  type ToolSeverity,
};

interface AgentTimelineProps {
  task: Task;
  events: TaskEvent[];
  liveStreamText?: string;
  /** Optional current epoch ms (from parent 5s ticker) used to render silent-wait duration while running. */
  nowTs?: number;
}

export const AgentTimeline: React.FC<AgentTimelineProps> = React.memo(
  ({ task, events, liveStreamText, nowTs }) => {
    const { t } = useI18n();
    const nonZeroExitLabel = t("artifactDrawer.timeline.commandNonZeroExit");
    const isRunning = isTaskRunning(task);
    const storeHasLiveStream = useAppStore((s) =>
      liveStreamText !== undefined
        ? false
        : Boolean((s.taskStreams[task.id] ?? "").trim())
    );
    const hasLiveStream =
      liveStreamText !== undefined
        ? Boolean(liveStreamText.trim())
        : storeHasLiveStream;

    const items = useMemo(
      () =>
        buildTimelineItems(events, task, nonZeroExitLabel, (agent) =>
          t("artifactDrawer.timeline.subagentReported", { agent })
        ),
      [events, task.prompt, task.createdAt, nonZeroExitLabel, t]
    );

    const lastAssistantIdx = useMemo(() => {
      for (let i = items.length - 1; i >= 0; i--) {
        if (items[i].kind === "assistant") return i;
      }
      return -1;
    }, [items]);

    const lastItemIsToolGroup =
      items.length > 0 && items[items.length - 1].kind === "tool_group";

    const standaloneRunningStatus = useMemo(
      () =>
        resolveStandaloneRunningStatus(
          items,
          task.latestStepText,
          task.latestStepKind
        ),
      [items, task.latestStepText, task.latestStepKind]
    );

    const hasCurrentTurnStallWarning = useMemo(() => {
      for (let i = items.length - 1; i >= 0; i--) {
        const item = items[i];
        if (
          item.kind === "user" ||
          item.kind === "team_handoff" ||
          (item.kind === "assistant" && item.isFinal)
        ) {
          break;
        }
        if (item.kind === "alert" && item.id.startsWith("stall-")) {
          return true;
        }
      }
      return false;
    }, [items]);

    const lastActivityTs = useMemo(() => {
      const lastNonStallEvTs = (() => {
        for (let i = events.length - 1; i >= 0; i--) {
          const ev = events[i];
          if (
            ev.eventType !== "stall_warning" &&
            ev.stepType !== "stall_warning"
          ) {
            return ev.createdAt;
          }
        }
        return 0;
      })();
      return Math.max(task.lastActivityAt || 0, lastNonStallEvTs);
    }, [task.lastActivityAt, events]);

    const quietElapsedText = useMemo(() => {
      if (!isRunning || nowTs === undefined || lastActivityTs <= 0) return null;
      const diffMs = nowTs - lastActivityTs;
      if (diffMs < QUIET_WAIT_THRESHOLD_MS) return null;
      if (
        standaloneRunningStatus.mode === "background_tool" &&
        standaloneRunningStatus.startedAt &&
        standaloneRunningStatus.startedAt > 0 &&
        lastActivityTs - standaloneRunningStatus.startedAt >=
          BACKGROUND_TOOL_AGE_DELTA_MS
      ) {
        return t("artifactDrawer.timeline.backgroundToolElapsed", {
          toolDuration: formatDuration(
            standaloneRunningStatus.startedAt,
            nowTs
          ),
          quietDuration: formatDuration(lastActivityTs, nowTs),
        });
      }
      return t("artifactDrawer.timeline.quietElapsed", {
        duration: formatDuration(lastActivityTs, nowTs),
      });
    }, [isRunning, nowTs, lastActivityTs, standaloneRunningStatus, t]);

    return (
      <div className="w-full max-w-[1360px] mx-auto space-y-5 pb-6">
        {items.map((item, idx) => (
          <TimelineItemRow
            key={item.id}
            item={item}
            workdir={task.workdir}
            isLast={idx === items.length - 1}
            isLatestAssistant={idx === lastAssistantIdx}
            isRunning={isRunning}
            hasLiveStream={hasLiveStream}
            liveStepText={task.latestStepText}
            liveStepKind={task.latestStepKind}
            quietElapsedText={quietElapsedText}
          />
        ))}

        <AgentLiveStreamBubble
          taskId={task.id}
          workdir={task.workdir}
          isRunning={isRunning}
          overrideStreamText={liveStreamText}
        />

        {isRunning && !hasLiveStream && !lastItemIsToolGroup && (
          <div className="pl-9" data-testid="standalone-running-indicator">
            <div
              className={`rounded-2xl px-4 py-3 flex items-center gap-2.5 text-[12.5px] min-w-0 border ${
                hasCurrentTurnStallWarning
                  ? "bg-amber-500/[0.08] border-amber-400/35"
                  : "bg-sky-500/[0.06] border-sky-400/20"
              }`}
            >
              <Loader2
                className={`w-4 h-4 animate-spin shrink-0 ${
                  hasCurrentTurnStallWarning ? "text-amber-400" : "text-sky-400"
                }`}
              />
              {standaloneRunningStatus.mode === "background_tool" ? (
                <>
                  <span
                    className={`font-medium shrink-0 ${
                      hasCurrentTurnStallWarning
                        ? "text-amber-200"
                        : "text-sky-200"
                    }`}
                  >
                    {t("artifactDrawer.timeline.waitingBackgroundTool")}
                  </span>
                  <span className="text-slate-300/90 font-medium shrink-0">
                    {standaloneRunningStatus.label}
                  </span>
                  {standaloneRunningStatus.detail && (
                    <span
                      className="font-mono text-[11.5px] text-slate-400 truncate min-w-0 flex-1"
                      title={standaloneRunningStatus.detail}
                    >
                      {standaloneRunningStatus.detail}
                    </span>
                  )}
                </>
              ) : standaloneRunningStatus.mode === "continuation" ? (
                <>
                  <span className="font-medium text-sky-200 shrink-0">
                    {t("artifactDrawer.timeline.workerRunning")}
                  </span>
                  <span className="text-slate-400 truncate min-w-0 flex-1">
                    {t("artifactDrawer.timeline.waitingContinuation")}
                  </span>
                </>
              ) : (
                <>
                  <span className="font-medium text-sky-200 shrink-0">
                    {t("artifactDrawer.timeline.workerRunning")}
                  </span>
                  <StepActivityText
                    text={standaloneRunningStatus.detail}
                    kind={
                      standaloneRunningStatus.mode === "thinking"
                        ? "thinking"
                        : "step"
                    }
                    className="text-slate-400 min-w-0 flex-1"
                  />
                </>
              )}
              {quietElapsedText && (
                <span
                  data-testid="running-quiet-elapsed"
                  className="ml-auto text-[11px] font-mono tabular-nums text-slate-500 shrink-0"
                >
                  {quietElapsedText}
                </span>
              )}
            </div>
          </div>
        )}
      </div>
    );
  }
);
