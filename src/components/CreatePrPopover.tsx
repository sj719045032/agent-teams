import React, { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ArrowRight, GitBranch, GitPullRequest, Loader2, X } from "lucide-react";
import { useI18n } from "../i18n";

interface CreatePrPopoverProps {
  branchName: string;
  baseBranch: string;
  defaultTitle: string;
  submitting: boolean;
  disabled?: boolean;
  onConfirm: (options: { title: string; draft: boolean }) => Promise<void> | void;
  children: React.ReactElement<{ onClick?: (e: React.MouseEvent) => void }>;
}

export const CreatePrPopover: React.FC<CreatePrPopoverProps> = ({
  branchName,
  baseBranch,
  defaultTitle,
  submitting,
  disabled = false,
  onConfirm,
  children,
}) => {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [title, setTitle] = useState(defaultTitle);
  const [draft, setDraft] = useState(false);
  const [pos, setPos] = useState<{ top: number; left: number } | null>(null);
  const popRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!open) return;
    setTitle(defaultTitle);
    setDraft(false);
    requestAnimationFrame(() => {
      inputRef.current?.focus();
      inputRef.current?.select();
    });
  }, [open, defaultTitle]);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (submitting) return;
      if (popRef.current?.contains(e.target as Node)) return;
      setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !submitting) {
        e.stopPropagation();
        setOpen(false);
      }
    };
    window.addEventListener("mousedown", onDown, true);
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("mousedown", onDown, true);
      window.removeEventListener("keydown", onKey, true);
    };
  }, [open, submitting]);

  const handleTriggerClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    if (disabled || submitting) return;
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const width = 340;
    const left = Math.max(
      12,
      Math.min(rect.right - width, window.innerWidth - width - 12)
    );
    const top = Math.max(12, Math.min(rect.bottom + 8, window.innerHeight - 250));
    setPos({ top, left });
    setOpen((v) => !v);
  };

  const handleSubmit = async (e?: React.FormEvent) => {
    e?.preventDefault();
    const trimmed = title.trim();
    if (!trimmed || submitting) return;
    try {
      await onConfirm({ title: trimmed, draft });
      setOpen(false);
    } catch {
      // Keep popover closed or let parent show error banner; close cleanly
      setOpen(false);
    }
  };

  return (
    <>
      {React.cloneElement(children, {
        onClick: handleTriggerClick,
      })}

      {open &&
        pos &&
        createPortal(
          <div
            ref={popRef}
            data-confirm-popover="true"
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => e.stopPropagation()}
            style={{ position: "fixed", top: pos.top, left: pos.left, width: 340 }}
            className="z-[9999] rounded-xl bg-[#151a2a] border border-indigo-400/30 shadow-[0_18px_46px_rgba(0,0,0,0.8)] p-3.5 text-slate-200"
          >
            <form onSubmit={(e) => void handleSubmit(e)} className="space-y-3">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-1.5 text-[12.5px] font-semibold text-white">
                  <GitPullRequest className="w-4 h-4 text-indigo-400 shrink-0" />
                  <span>{t("artifactDrawer.pr.popoverTitle")}</span>
                </div>
                <button
                  type="button"
                  disabled={submitting}
                  onClick={() => setOpen(false)}
                  className="p-0.5 rounded text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer disabled:opacity-40"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>

              {/* Branch -> Base Route */}
              <div className="px-2.5 py-1.5 rounded-lg bg-[#0c101b] border border-white/[0.07] flex items-center gap-1.5 text-[11px] font-mono overflow-hidden">
                <GitBranch className="w-3 h-3 text-violet-400 shrink-0" />
                <span className="text-violet-200 truncate" title={branchName}>
                  {branchName}
                </span>
                <ArrowRight className="w-3 h-3 text-slate-500 shrink-0" />
                <span className="text-emerald-300 shrink-0" title={baseBranch}>
                  {baseBranch}
                </span>
              </div>

              {/* Editable PR Title */}
              <div className="space-y-1">
                <label className="block text-[11px] text-slate-400">
                  {t("artifactDrawer.pr.titleLabel")}
                </label>
                <input
                  ref={inputRef}
                  type="text"
                  value={title}
                  disabled={submitting}
                  onChange={(e) => setTitle(e.target.value)}
                  placeholder={t("artifactDrawer.pr.titlePlaceholder")}
                  className="w-full px-2.5 py-1.5 rounded-lg bg-[#0c101b] border border-white/[0.1] focus:border-indigo-400/60 focus:outline-none text-[12px] text-slate-100 placeholder:text-slate-500"
                />
              </div>

              {/* Draft PR Toggle */}
              <label className="flex items-center gap-2 text-[11.5px] text-slate-300 cursor-pointer select-none">
                <input
                  type="checkbox"
                  checked={draft}
                  disabled={submitting}
                  onChange={(e) => setDraft(e.target.checked)}
                  className="rounded border-white/20 bg-[#0c101b] text-indigo-500 focus:ring-indigo-500/40"
                />
                <span>{t("artifactDrawer.pr.draftLabel")}</span>
              </label>

              {/* Actions */}
              <div className="pt-1 flex items-center justify-end gap-1.5">
                <button
                  type="button"
                  disabled={submitting}
                  onClick={() => setOpen(false)}
                  className="px-2.5 py-1 rounded-lg text-[11.5px] text-slate-300 bg-white/[0.06] hover:bg-white/[0.12] transition-colors cursor-pointer disabled:opacity-40"
                >
                  {t("common.actions.cancel")}
                </button>
                <button
                  type="submit"
                  disabled={!title.trim() || submitting}
                  className="inline-flex items-center gap-1.5 px-3 py-1 rounded-lg text-[11.5px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 disabled:opacity-40 transition-colors cursor-pointer"
                >
                  {submitting ? (
                    <Loader2 className="w-3.5 h-3.5 animate-spin" />
                  ) : (
                    <GitPullRequest className="w-3.5 h-3.5" />
                  )}
                  <span>
                    {submitting
                      ? t("artifactDrawer.pr.creating")
                      : t("artifactDrawer.pr.confirmBtn")}
                  </span>
                </button>
              </div>
            </form>
          </div>,
          document.body
        )}
    </>
  );
};
