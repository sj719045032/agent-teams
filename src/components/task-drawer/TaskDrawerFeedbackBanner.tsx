import React from "react";
import { ExternalLink, GitPullRequest, X } from "lucide-react";
import type { CreatePrResult, Task } from "../../types";
import { api } from "../../lib/api";
import { getTaskStatusFlags } from "../../utils/status";
import { useI18n } from "../../i18n";
import { MarkdownBlock } from "../MarkdownBlock";
import { CopyButton } from "../CopyButton";

interface TaskDrawerFeedbackBannerProps {
  task: Task;
  prResult: CreatePrResult | null;
  feedback: { type: "ok" | "err"; text: string } | null;
  onDismissPrResult: () => void;
}

export const TaskDrawerFeedbackBanner: React.FC<
  TaskDrawerFeedbackBannerProps
> = ({ task, prResult, feedback, onDismissPrResult }) => {
  const { t } = useI18n();
  const { isError, isWaiting } = getTaskStatusFlags(task);

  if (!prResult && !feedback && !task.errorMessage && !task.waitingReason) {
    return null;
  }

  return (
    <div className="px-4 py-2 border-b border-line-subtle bg-card text-[12px] space-y-1.5 shrink-0">
      {prResult && (
        <div className="flex items-center justify-between gap-2 flex-wrap">
          <div className="flex items-center gap-2 min-w-0 flex-wrap">
            <span
              className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10.5px] font-medium border shrink-0 ${
                prResult.usedFallbackUrl
                  ? "bg-indigo-500/15 text-indigo-200 border-indigo-400/30"
                  : "bg-emerald-500/15 text-emerald-300 border-emerald-400/30"
              }`}
            >
              <GitPullRequest className="w-3 h-3" />
              {prResult.usedFallbackUrl
                ? t("artifactDrawer.pr.fallbackBadge")
                : prResult.created
                ? t("artifactDrawer.pr.createdBadge")
                : t("artifactDrawer.pr.updatedBadge")}
            </span>
            {prResult.prUrl && (
              <button
                type="button"
                onClick={() => void api.openExternalUrl(prResult.prUrl)}
                title={t("artifactDrawer.pr.openInBrowser")}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11.5px] font-mono text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/28 border border-indigo-400/30 max-w-[340px] truncate transition-colors cursor-pointer"
              >
                <span className="truncate">{prResult.prUrl}</span>
                <ExternalLink className="w-3 h-3 shrink-0" />
              </button>
            )}
            {prResult.prUrl && (
              <CopyButton
                text={prResult.prUrl}
                title={t("artifactDrawer.pr.copyUrl")}
              />
            )}
            {prResult.message && (
              <span className="text-[11.5px] text-slate-300">
                {prResult.message}
              </span>
            )}
          </div>
          <button
            type="button"
            onClick={onDismissPrResult}
            className="p-0.5 rounded text-slate-500 hover:text-slate-200 cursor-pointer shrink-0"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
      )}
      {feedback && (
        <p
          className={
            feedback.type === "ok" ? "text-emerald-300" : "text-rose-300"
          }
        >
          {feedback.text}
        </p>
      )}
      {isError && task.errorMessage && (
        <MarkdownBlock
          content={t("artifactDrawer.errorPrefix", {
            message: task.errorMessage,
          })}
          density="quote"
          tone="inherit"
          baseDir={task.workdir}
          className="text-rose-300"
        />
      )}
      {isWaiting && task.waitingReason && (
        <MarkdownBlock
          content={t("artifactDrawer.waitingPrefix", {
            reason: task.waitingReason,
          })}
          density="quote"
          tone="inherit"
          baseDir={task.workdir}
          className="text-amber-200"
        />
      )}
    </div>
  );
};
