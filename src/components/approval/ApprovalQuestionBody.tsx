import React from "react";
import { Check, Loader2, Send, X } from "lucide-react";
import type { InteractionQuestion } from "../../types";
import { useI18n } from "../../i18n";
import { MarkdownBlock } from "../MarkdownBlock";

interface ApprovalQuestionBodyProps {
  questions: InteractionQuestion[];
  selectedMap: Record<string, string[]>;
  otherTextMap: Record<string, string>;
  isBusy: boolean;
  canSubmit: boolean;
  onToggleOption: (q: InteractionQuestion, optionId: string) => void;
  onChangeOtherText: (q: InteractionQuestion, value: string) => void;
  onCancel: () => void;
  onSubmit: () => void;
}

export const ApprovalQuestionBody: React.FC<ApprovalQuestionBodyProps> = ({
  questions,
  selectedMap,
  otherTextMap,
  isBusy,
  canSubmit,
  onToggleOption,
  onChangeOtherText,
  onCancel,
  onSubmit,
}) => {
  const { t } = useI18n();

  return (
    <div className="px-3 py-2.5 flex flex-col gap-3">
      <div className="max-h-64 overflow-y-auto space-y-3 pr-0.5">
        {questions.map((q) => {
          const picked = selectedMap[q.id] ?? [];
          const otherVal = otherTextMap[q.id] ?? "";
          return (
            <div key={q.id} className="space-y-1.5">
              <div className="flex items-center gap-1.5 flex-wrap">
                {q.header && (
                  <span className="px-1.5 py-0.2 rounded text-[10.5px] font-medium bg-indigo-500/20 text-indigo-200 border border-indigo-400/25">
                    {q.header}
                  </span>
                )}
                <MarkdownBlock
                  content={q.question}
                  density="quote"
                  tone="inherit"
                  inline
                  className="text-[12.5px] font-medium text-slate-100 leading-snug"
                />
                {q.multiSelect && (
                  <span className="text-[10.5px] text-slate-400">
                    ({t("approval.multiSelectHint")})
                  </span>
                )}
              </div>

              {q.options.length > 0 && (
                <div className="grid grid-cols-1 sm:grid-cols-2 gap-1.5">
                  {q.options.map((opt) => {
                    const isSelected =
                      picked.includes(opt.id) &&
                      (q.multiSelect || !otherVal.trim());
                    return (
                      <button
                        key={opt.id}
                        type="button"
                        disabled={isBusy}
                        onClick={() => onToggleOption(q, opt.id)}
                        className={`text-left px-2.5 py-2 rounded-lg border transition-all cursor-pointer disabled:opacity-50 ${
                          isSelected
                            ? "bg-indigo-500/22 border-indigo-400/55 text-slate-100 shadow-[0_0_0_1px_rgba(129,140,248,0.25)]"
                            : "bg-tint-subtle hover:bg-tint border-line text-slate-200"
                        }`}
                      >
                        <div className="flex items-center gap-2">
                          <span
                            className={`w-3.5 h-3.5 border flex items-center justify-center shrink-0 ${
                              q.multiSelect ? "rounded-sm" : "rounded-full"
                            } ${
                              isSelected
                                ? "bg-indigo-500 border-indigo-400 text-white"
                                : "border-slate-500/70"
                            }`}
                          >
                            {isSelected && <Check className="w-2.5 h-2.5" />}
                          </span>
                          <MarkdownBlock
                            content={opt.label}
                            density="quote"
                            tone="inherit"
                            inline
                            disableLinks
                            className="text-[12px] font-medium leading-tight"
                          />
                        </div>
                        {opt.description && (
                          <MarkdownBlock
                            content={opt.description}
                            density="quote"
                            tone="inherit"
                            inline
                            disableLinks
                            className="mt-1 pl-5.5 text-[11px] text-slate-400 leading-snug block"
                          />
                        )}
                      </button>
                    );
                  })}
                </div>
              )}

              {(q.allowOther || q.options.length === 0) && (
                <input
                  type={q.isSecret ? "password" : "text"}
                  disabled={isBusy}
                  value={otherVal}
                  onChange={(e) => onChangeOtherText(q, e.target.value)}
                  onKeyDown={(e) => {
                    if (
                      e.key === "Enter" &&
                      !e.nativeEvent.isComposing &&
                      canSubmit
                    ) {
                      e.preventDefault();
                      onSubmit();
                    }
                  }}
                  placeholder={t("approval.otherPlaceholder")}
                  className="w-full rounded-lg bg-canvas border border-line focus:border-indigo-400/55 px-2.5 py-1.5 text-[12px] text-slate-100 placeholder:text-slate-500 focus:outline-none"
                />
              )}
            </div>
          );
        })}
      </div>

      <div className="flex items-center justify-end gap-2 flex-wrap pt-0.5">
        <button
          type="button"
          disabled={isBusy}
          onClick={onCancel}
          className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-slate-300 bg-tint hover:bg-tint-strong border border-line transition-colors cursor-pointer disabled:opacity-45"
        >
          <X className="w-3.5 h-3.5" />
          <span>{t("approval.cancelQuestion")}</span>
        </button>

        <button
          type="button"
          disabled={isBusy || !canSubmit}
          onClick={onSubmit}
          className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-semibold text-white bg-indigo-500 hover:bg-indigo-400 border border-indigo-400/50 transition-colors cursor-pointer disabled:opacity-40 disabled:hover:bg-indigo-500"
        >
          {isBusy ? (
            <Loader2 className="w-3.5 h-3.5 animate-spin" />
          ) : (
            <Send className="w-3.5 h-3.5" />
          )}
          <span>{t("approval.submitAnswer")}</span>
        </button>
      </div>
    </div>
  );
};
