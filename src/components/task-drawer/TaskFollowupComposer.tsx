import React, { useEffect, useRef } from "react";
import { Clock, Loader2, Paperclip, Send, X, Zap } from "lucide-react";
import type { QueuedTaskFollowup } from "../../types";
import { useI18n } from "../../i18n";
import { PendingAttachmentBar } from "../AttachmentStrip";
import { useImeEnterGuard } from "../composer/imeEnterGuard";
import type { useImageAttachments } from "../../hooks/useImageAttachments";

interface TaskFollowupComposerProps {
  isRunning: boolean;
  isSteerMode: boolean;
  steerKeyHeld: boolean;
  queuedFollowups: QueuedTaskFollowup[];
  steeringFollowupId: string | null;
  followupInput: string;
  sendingFollowup: boolean;
  imageAttachments: ReturnType<typeof useImageAttachments>;
  onFollowupInputChange: (value: string) => void;
  onSendFollowup: (opts?: { steerNow?: boolean }) => Promise<void>;
  onSteerQueuedNow: (followupId: string) => Promise<void>;
  onCancelQueuedFollowup: (followupId: string) => Promise<void>;
}

export const TaskFollowupComposer: React.FC<TaskFollowupComposerProps> = ({
  isRunning,
  isSteerMode,
  steerKeyHeld,
  queuedFollowups,
  steeringFollowupId,
  followupInput,
  sendingFollowup,
  imageAttachments,
  onFollowupInputChange,
  onSendFollowup,
  onSteerQueuedNow,
  onCancelQueuedFollowup,
}) => {
  const { t } = useI18n();
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const imeGuard = useImeEnterGuard();

  useEffect(() => {
    const ta = textareaRef.current;
    if (!ta) return;
    ta.style.height = "auto";
    ta.style.height = `${Math.min(96, Math.max(30, ta.scrollHeight))}px`;
  }, [followupInput]);

  return (
    <div className="px-4 py-2.5 border-t border-line-subtle bg-panel shrink-0 space-y-2">
      {queuedFollowups.length > 0 && (
        <div
          data-testid="queued-followups-panel"
          className="rounded-xl border border-sky-400/25 bg-sky-500/[0.06] px-2.5 py-2 space-y-1.5"
        >
          <div className="flex items-center justify-between gap-2 text-[11px]">
            <span className="inline-flex items-center gap-1.5 font-medium text-sky-300">
              <Clock className="w-3 h-3 shrink-0" />
              <span>
                {t("artifactDrawer.queuedHeader", {
                  count: queuedFollowups.length,
                })}
              </span>
            </span>
            {isRunning && (
              <span className="text-[10.5px] text-slate-400 truncate">
                {t("artifactDrawer.queuedAutoHint")}
              </span>
            )}
          </div>
          <div className="space-y-1 max-h-28 overflow-y-auto">
            {queuedFollowups.map((item) => (
              <div
                key={item.id}
                data-testid="queued-followup-item"
                className="flex items-center justify-between gap-2 rounded-lg bg-card/85 border border-line-subtle px-2 py-1 text-[11.5px]"
              >
                <div className="min-w-0 flex-1 flex items-center gap-1.5">
                  <span className="truncate text-slate-200" title={item.message}>
                    {item.message}
                  </span>
                  {item.attachmentIds.length > 0 && (
                    <span className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded bg-tint text-[10px] text-slate-400 shrink-0">
                      <Paperclip className="w-2.5 h-2.5" />
                      {t("artifactDrawer.queuedAttachmentsCount", {
                        count: item.attachmentIds.length,
                      })}
                    </span>
                  )}
                </div>
                <div className="flex items-center gap-1 shrink-0">
                  <button
                    type="button"
                    disabled={steeringFollowupId !== null}
                    onClick={() => void onSteerQueuedNow(item.id)}
                    title={
                      isRunning
                        ? t("artifactDrawer.queuedSteerNowTitle")
                        : t("artifactDrawer.queuedSendNow")
                    }
                    className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10.5px] font-medium text-amber-200 bg-amber-500/15 hover:bg-amber-500/25 border border-amber-400/30 disabled:opacity-40 transition-colors cursor-pointer"
                  >
                    {steeringFollowupId === item.id ? (
                      <Loader2 className="w-2.5 h-2.5 animate-spin" />
                    ) : (
                      <Zap className="w-2.5 h-2.5" />
                    )}
                    <span>
                      {isRunning
                        ? t("artifactDrawer.queuedSteerNow")
                        : t("artifactDrawer.queuedSendNow")}
                    </span>
                  </button>
                  <button
                    type="button"
                    disabled={steeringFollowupId === item.id}
                    onClick={() => void onCancelQueuedFollowup(item.id)}
                    title={t("artifactDrawer.queuedCancelTitle")}
                    aria-label={t("artifactDrawer.queuedCancelTitle")}
                    className="p-0.5 rounded text-slate-400 hover:text-rose-300 hover:bg-rose-500/15 transition-colors cursor-pointer"
                  >
                    <X className="w-3 h-3" />
                  </button>
                </div>
              </div>
            ))}
          </div>
        </div>
      )}
      {imageAttachments.error && (
        <p className="text-[11.5px] text-rose-300 px-1">
          {imageAttachments.error}
        </p>
      )}
      <div
        className={`rounded-xl bg-canvas border overflow-hidden transition-colors ${
          isSteerMode
            ? "border-amber-400/55 focus-within:border-amber-400/80"
            : "border-line focus-within:border-indigo-400/55"
        }`}
      >
        {(imageAttachments.attachments.length > 0 ||
          imageAttachments.uploading) && (
          <PendingAttachmentBar
            items={imageAttachments.attachments}
            onRemove={imageAttachments.removeAttachment}
            onAddClick={
              imageAttachments.canAddMore
                ? imageAttachments.pickImages
                : undefined
            }
            uploading={imageAttachments.uploading}
          />
        )}
        <div className="flex items-end gap-2 p-1.5">
          <button
            type="button"
            onClick={() => void imageAttachments.pickImages()}
            disabled={
              sendingFollowup ||
              imageAttachments.uploading ||
              !imageAttachments.canAddMore
            }
            title={t("composer.attachImageTitle")}
            aria-label={t("composer.attachImageTitle")}
            className="p-2 rounded-lg text-slate-400 hover:text-indigo-200 hover:bg-tint disabled:opacity-35 transition-colors cursor-pointer shrink-0"
          >
            <Paperclip className="w-4 h-4" />
          </button>
          <textarea
            ref={textareaRef}
            rows={1}
            value={followupInput}
            disabled={sendingFollowup}
            onChange={(e) => onFollowupInputChange(e.target.value)}
            onPaste={imageAttachments.handlePaste}
            onCompositionStart={imeGuard.markCompositionStart}
            onCompositionEnd={imeGuard.markCompositionEnd}
            onKeyUp={imeGuard.handleKeyUp}
            onKeyDown={(e) => {
              const imeDecision = imeGuard.evaluateKeyDown(e);
              if (imeDecision === "pass_to_ime") return;
              if (imeDecision === "swallow_enter") {
                e.preventDefault();
                return;
              }
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                void onSendFollowup({
                  steerNow: isRunning && (e.metaKey || e.ctrlKey),
                });
              }
            }}
            placeholder={
              isRunning
                ? t("artifactDrawer.directChatRunningPlaceholder")
                : t("artifactDrawer.directChatPlaceholder")
            }
            className="flex-1 resize-none max-h-24 bg-transparent px-1.5 py-1.5 text-[12.5px] leading-[1.45] text-slate-100 placeholder:text-slate-500 focus:outline-none disabled:opacity-50"
          />
          <button
            type="button"
            onClick={(e) =>
              void onSendFollowup({
                steerNow:
                  isRunning && (steerKeyHeld || e.metaKey || e.ctrlKey),
              })
            }
            title={
              isRunning
                ? isSteerMode
                  ? t("artifactDrawer.queuedSteerNowTitle")
                  : t("artifactDrawer.directChatQueueTitle")
                : undefined
            }
            disabled={
              sendingFollowup ||
              imageAttachments.uploading ||
              (!followupInput.trim() &&
                imageAttachments.attachments.length === 0)
            }
            className={`inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-white disabled:opacity-35 transition-colors cursor-pointer shrink-0 ${
              isSteerMode
                ? "bg-amber-600 hover:bg-amber-500"
                : isRunning
                ? "bg-sky-600 hover:bg-sky-500"
                : "bg-indigo-600 hover:bg-indigo-500"
            }`}
          >
            {sendingFollowup ? (
              <Loader2 className="w-3.5 h-3.5 animate-spin" />
            ) : isSteerMode ? (
              <Zap className="w-3.5 h-3.5" />
            ) : isRunning ? (
              <Clock className="w-3.5 h-3.5" />
            ) : (
              <Send className="w-3.5 h-3.5" />
            )}
            <span>
              {isSteerMode
                ? t("artifactDrawer.directChatSteer")
                : isRunning
                ? t("artifactDrawer.directChatQueue")
                : t("artifactDrawer.directChatSend")}
            </span>
          </button>
        </div>
      </div>
    </div>
  );
};
