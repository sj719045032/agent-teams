import React, { useMemo, useState } from "react";
import { FastForward, Pencil, Plus, Trash2, X } from "lucide-react";
import type { ContinuationUpdateMode } from "../types";
import { api } from "../lib/api";
import {
  appStoreActions,
  selectContinuationsForTrigger,
  useAppStore,
} from "../store/appStore";
import { useI18n } from "../i18n";

export interface ContinuationBannerProps {
  /** Canonical trigger ID: `<taskId>` for standalone task or `team:<teamId>` for team. */
  triggerId: string;
  /** Whether the target is currently active/running (determines empty-state CTA visibility). */
  targetActive: boolean;
}

/**
 * Single shared dynamic continuation strip mounted in both `TaskArtifactDrawer` and
 * `TeamBoardDrawer` (`AGENTS.md §1.9`). Allows inspecting, dynamically appending/replacing,
 * or clearing follow-up continuation goals while a task or team is running.
 */
export const ContinuationBanner: React.FC<ContinuationBannerProps> = ({
  triggerId,
  targetActive,
}) => {
  const { t } = useI18n();
  const allContinuations = useAppStore((s) => s.pendingContinuations);
  const matching = useMemo(
    () => selectContinuationsForTrigger(allContinuations, triggerId),
    [allContinuations, triggerId]
  );

  const [editing, setEditing] = useState(false);
  const [editingTargets, setEditingTargets] = useState<string[]>([triggerId]);
  const [goalInput, setGoalInput] = useState("");
  const [mode, setMode] = useState<ContinuationUpdateMode>("append");
  const [submitting, setSubmitting] = useState(false);

  if (matching.length === 0 && !targetActive && !editing) {
    return null;
  }

  const openEditorFor = (targets: string[], hasExisting: boolean) => {
    setEditingTargets(targets.length > 0 ? targets : [triggerId]);
    setMode(hasExisting ? "append" : "replace");
    setEditing(true);
  };

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = goalInput.trim();
    if (!trimmed || submitting) return;
    setSubmitting(true);
    try {
      const res = await api.attachContinuationGoal({
        targets: editingTargets.length > 0 ? editingTargets : [triggerId],
        goal: trimmed,
        mode,
      });
      setGoalInput("");
      setEditing(false);
      appStoreActions.pushToast({
        type: "success",
        text:
          res.outcome === "already_settled"
            ? t("continuation.triggeredNowToast")
            : res.outcome === "updated"
            ? t("continuation.updatedToast")
            : t("continuation.attachedToast"),
      });
    } catch (err) {
      appStoreActions.pushToast({ type: "error", text: String(err) });
    } finally {
      setSubmitting(false);
    }
  };

  const handleClear = async (continuationId: string) => {
    if (submitting) return;
    setSubmitting(true);
    try {
      await api.clearContinuationGoal({ continuationId });
      appStoreActions.pushToast({
        type: "info",
        text: t("continuation.clearedToast"),
      });
    } catch (err) {
      appStoreActions.pushToast({ type: "error", text: String(err) });
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div
      data-testid="continuation-banner"
      className="rounded-xl border border-indigo-400/25 bg-indigo-500/[0.06] px-2.5 py-2 space-y-1.5"
    >
      <div className="flex items-center justify-between gap-2 text-[11px]">
        <span className="inline-flex items-center gap-1.5 font-medium text-indigo-300 min-w-0">
          <FastForward className="w-3 h-3 shrink-0" />
          <span className="truncate">
            {matching.length > 0
              ? t("continuation.headerActive", { count: matching.length })
              : t("continuation.headerEmpty")}
          </span>
        </span>
        {!editing && (
          <button
            type="button"
            onClick={() => {
              const singleEntry =
                matching.length === 1 ? matching[0] : undefined;
              openEditorFor(
                singleEntry ? singleEntry.triggerIds : [triggerId],
                matching.length > 0
              );
            }}
            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[10.5px] font-medium text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/25 transition-colors cursor-pointer shrink-0"
          >
            <Plus className="w-2.5 h-2.5" />
            <span>
              {matching.length > 0
                ? t("continuation.editBtn")
                : t("continuation.addBtn")}
            </span>
          </button>
        )}
      </div>

      {matching.length > 0 && (
        <div className="space-y-1">
          {matching.map((entry) => (
            <div
              key={entry.id}
              data-testid={`continuation-item-${entry.id}`}
              className="flex items-start justify-between gap-2 rounded-lg bg-card/85 border border-line-subtle px-2 py-1.5 text-[11.5px]"
            >
              <div className="min-w-0 flex-1 space-y-0.5">
                <p className="text-slate-200 whitespace-pre-wrap break-words leading-snug">
                  {entry.goal}
                </p>
                {entry.triggerIds.length > 1 && (
                  <span className="inline-block px-1.5 py-0.2 rounded bg-tint text-[10px] text-slate-400">
                    {t("continuation.multiTriggerBadge", {
                      count: entry.triggerIds.length,
                    })}
                  </span>
                )}
              </div>
              <div className="flex items-center gap-0.5 shrink-0">
                <button
                  type="button"
                  disabled={submitting}
                  onClick={() => openEditorFor(entry.triggerIds, true)}
                  title={t("continuation.editBtn")}
                  aria-label={t("continuation.editBtn")}
                  className="p-1 rounded-md text-slate-400 hover:text-indigo-200 hover:bg-indigo-500/12 disabled:opacity-40 transition-colors cursor-pointer shrink-0"
                >
                  <Pencil className="w-3 h-3" />
                </button>
                <button
                  type="button"
                  disabled={submitting}
                  onClick={() => void handleClear(entry.id)}
                  title={t("continuation.clearBtn")}
                  aria-label={t("continuation.clearBtn")}
                  className="p-1 rounded-md text-slate-400 hover:text-rose-300 hover:bg-rose-500/12 disabled:opacity-40 transition-colors cursor-pointer shrink-0"
                >
                  <Trash2 className="w-3 h-3" />
                </button>
              </div>
            </div>
          ))}
        </div>
      )}

      {editing && (
        <form onSubmit={(e) => void handleSave(e)} className="space-y-1.5 pt-0.5">
          <div className="flex items-center gap-1.5">
            {matching.length > 0 && (
              <div className="inline-flex rounded-lg bg-field border border-line-subtle p-0.5 text-[10.5px] shrink-0">
                <button
                  type="button"
                  onClick={() => setMode("append")}
                  className={`px-2 py-0.5 rounded-md cursor-pointer transition-colors ${
                    mode === "append"
                      ? "bg-indigo-500/25 text-indigo-100 font-medium"
                      : "text-slate-400 hover:text-slate-200"
                  }`}
                >
                  {t("continuation.appendMode")}
                </button>
                <button
                  type="button"
                  onClick={() => setMode("replace")}
                  className={`px-2 py-0.5 rounded-md cursor-pointer transition-colors ${
                    mode === "replace"
                      ? "bg-indigo-500/25 text-indigo-100 font-medium"
                      : "text-slate-400 hover:text-slate-200"
                  }`}
                >
                  {t("continuation.replaceMode")}
                </button>
              </div>
            )}
            <input
              type="text"
              value={goalInput}
              onChange={(e) => setGoalInput(e.target.value)}
              placeholder={t("continuation.inputPlaceholder")}
              className="flex-1 min-w-0 px-2.5 py-1 rounded-lg bg-field border border-line-subtle text-[11.5px] text-slate-100 placeholder:text-slate-500 focus:outline-none focus:border-indigo-400/50"
            />
            <button
              type="submit"
              disabled={!goalInput.trim() || submitting}
              className="px-2.5 py-1 rounded-lg text-[11px] font-medium text-indigo-100 bg-indigo-600/85 hover:bg-indigo-500 disabled:opacity-45 cursor-pointer shrink-0"
            >
              {t("continuation.saveBtn")}
            </button>
            <button
              type="button"
              onClick={() => {
                setEditing(false);
                setGoalInput("");
              }}
              aria-label={t("continuation.cancelBtn")}
              className="p-1 rounded-md text-slate-400 hover:text-slate-200 hover:bg-tint cursor-pointer shrink-0"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
        </form>
      )}
    </div>
  );
};
