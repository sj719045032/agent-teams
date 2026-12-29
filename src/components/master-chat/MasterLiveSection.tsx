import React from "react";
import {
  Bell,
  CheckCircle2,
  Loader2,
  Sparkles,
  XCircle,
} from "lucide-react";
import type {
  MasterBusyEvent,
  MasterStreamEvent,
  MasterTraceEvent,
} from "../../types";
import { useI18n } from "../../i18n";
import {
  isMasterTraceStepDone,
  isMasterTraceStepError,
  isMasterTraceStepRunning,
} from "../../utils/status";
import { MarkdownBlock } from "../MarkdownBlock";

/**
 * Live Streaming + Trace + Loading Section for MasterChat.
 */
export const MasterLiveSection = React.memo<{
  isWorking: boolean;
  busy: MasterBusyEvent;
  stream: MasterStreamEvent;
  trace: MasterTraceEvent;
}>(({ isWorking, busy, stream, trace }) => {
  const { t } = useI18n();
  if (!isWorking && !stream.active && !trace.active) return null;

  const isSystemStream = stream.role === "system_event";

  return (
    <div className="space-y-3">
      {trace.active && trace.steps.length > 0 && (
        <div className="pl-9">
          <div className="inline-flex flex-wrap items-center gap-1.5 px-3 py-1.5 rounded-xl bg-indigo-500/[0.07] border border-indigo-400/20 text-[11.5px]">
            {trace.steps.map((step, i) => (
              <React.Fragment key={step.id}>
                {i > 0 && <span className="text-slate-600">→</span>}
                <span
                  className={`inline-flex items-center gap-1 ${
                    isMasterTraceStepError(step)
                      ? "text-rose-300"
                      : isMasterTraceStepRunning(step)
                      ? "text-indigo-200 font-medium"
                      : "text-emerald-300/90"
                  }`}
                >
                  {isMasterTraceStepRunning(step) && (
                    <Loader2 className="w-3 h-3 animate-spin text-indigo-300" />
                  )}
                  {isMasterTraceStepDone(step) && (
                    <CheckCircle2 className="w-3 h-3 text-emerald-400" />
                  )}
                  {isMasterTraceStepError(step) && (
                    <XCircle className="w-3 h-3 text-rose-400" />
                  )}
                  <span>{step.title}</span>
                </span>
              </React.Fragment>
            ))}
          </div>
        </div>
      )}

      {stream.active && stream.text ? (
        <div className="flex items-start gap-2.5">
          <div
            className={`w-7 h-7 rounded-full flex items-center justify-center shrink-0 mt-0.5 border ${
              isSystemStream
                ? "bg-emerald-500/18 border-emerald-400/30"
                : "bg-indigo-500/18 border-indigo-400/30"
            }`}
          >
            {isSystemStream ? (
              <Bell className="w-3.5 h-3.5 text-emerald-300" />
            ) : (
              <Sparkles className="w-3.5 h-3.5 text-indigo-300" />
            )}
          </div>
          <div className="flex-1 min-w-0">
            <div className="flex items-center gap-2 mb-1 text-[11.5px]">
              <span
                className={`font-medium ${
                  isSystemStream ? "text-emerald-300" : "text-indigo-300"
                }`}
              >
                {isSystemStream
                  ? t("masterChat.roleSystem")
                  : t("masterChat.roleMaster")}
              </span>
              <span className="text-[10.5px] text-slate-500">
                {t("masterChat.streaming")}
              </span>
            </div>
            <div
              className={`rounded-2xl px-4 py-3 border ${
                isSystemStream
                  ? "border-line-subtle border-l-2 border-l-emerald-400/65 bg-card"
                  : "rounded-tl-sm border-indigo-400/25 bg-card-header"
              }`}
            >
              <MarkdownBlock content={stream.text} isStreaming />
            </div>
            <div className="mt-1 h-[22px]" />
          </div>
        </div>
      ) : isWorking ? (
        <div className="flex items-start gap-2.5">
          <div className="w-7 h-7 rounded-full bg-indigo-500/18 border border-indigo-400/30 flex items-center justify-center shrink-0 mt-0.5">
            <Sparkles className="w-3.5 h-3.5 text-indigo-300" />
          </div>
          <div className="flex-1 min-w-0">
            <div className="flex items-center gap-2 mb-1 text-[11.5px] text-indigo-300">
              <span>{busy.statusText || t("masterChat.thinkingDefault")}</span>
            </div>
            <div className="inline-flex items-center gap-1.5 rounded-2xl rounded-tl-sm px-4 py-3 border border-line-subtle bg-card-header">
              <Loader2 className="w-3.5 h-3.5 animate-spin text-indigo-400" />
              <span className="text-[12.5px] text-slate-400">
                {t("masterChat.processing")}
              </span>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
});
