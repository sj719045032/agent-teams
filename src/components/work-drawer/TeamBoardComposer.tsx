import React from "react";
import { Loader2, Paperclip, Send } from "lucide-react";
import { useI18n } from "../../i18n";
import { PendingAttachmentBar } from "../AttachmentStrip";
import { useImeEnterGuard } from "../composer/imeEnterGuard";
import type { useImageAttachments } from "../../hooks/useImageAttachments";

interface TeamBoardComposerProps {
  input: string;
  sending: boolean;
  inputRef: React.RefObject<HTMLInputElement | null>;
  attachments: ReturnType<typeof useImageAttachments>;
  onInputChange: (value: string) => void;
  onSubmit: (e?: React.FormEvent) => Promise<void> | void;
}

export const TeamBoardComposer: React.FC<TeamBoardComposerProps> = ({
  input,
  sending,
  inputRef,
  attachments,
  onInputChange,
  onSubmit,
}) => {
  const { t } = useI18n();
  const imeGuard = useImeEnterGuard();

  return (
    <form
      onSubmit={(e) => void onSubmit(e)}
      className="px-4 py-3 border-t border-line-subtle bg-card shrink-0 space-y-2"
    >
      {(attachments.attachments.length > 0 || attachments.uploading) && (
        <PendingAttachmentBar
          items={attachments.attachments}
          uploading={attachments.uploading}
          onRemove={attachments.removeAttachment}
          onAddClick={
            attachments.canAddMore ? attachments.pickImages : undefined
          }
        />
      )}
      <div className="flex items-center gap-2">
        <button
          type="button"
          onClick={() => void attachments.pickImages()}
          disabled={sending || attachments.uploading || !attachments.canAddMore}
          title={t("composer.attachImageTitle")}
          className="p-2 rounded-xl text-slate-400 hover:text-slate-100 hover:bg-tint disabled:opacity-40 transition-colors cursor-pointer shrink-0"
        >
          <Paperclip className="w-4 h-4" />
        </button>
        <input
          ref={inputRef}
          type="text"
          value={input}
          onChange={(e) => onInputChange(e.target.value)}
          onPaste={attachments.handlePaste}
          onCompositionStart={imeGuard.markCompositionStart}
          onCompositionEnd={imeGuard.markCompositionEnd}
          onKeyUp={imeGuard.handleKeyUp}
          onKeyDown={(e) => {
            const decision = imeGuard.evaluateKeyDown(e);
            if (decision === "pass_to_ime") return;
            if (decision === "swallow_enter") {
              e.preventDefault();
            }
          }}
          placeholder={t("team.inputPlaceholder")}
          className="flex-1 px-3 py-2 rounded-xl bg-field border border-line text-[12.5px] text-slate-100 placeholder:text-slate-500 focus:outline-none focus:border-indigo-400/60"
        />
        <button
          type="submit"
          disabled={
            sending ||
            attachments.uploading ||
            (!input.trim() && attachments.attachmentIds.length === 0)
          }
          className="inline-flex items-center gap-1 px-3 py-2 rounded-xl text-[12px] font-medium bg-indigo-600 hover:bg-indigo-500 text-white disabled:opacity-40 transition-colors cursor-pointer shrink-0"
        >
          {sending ? (
            <Loader2 className="w-3.5 h-3.5 animate-spin" />
          ) : (
            <Send className="w-3.5 h-3.5" />
          )}
          <span>{t("team.send")}</span>
        </button>
      </div>
    </form>
  );
};
