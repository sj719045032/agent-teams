import React from "react";
import { ArrowUp, Sparkles } from "lucide-react";
import { useI18n } from "../../i18n";
import type { NextActionChip } from "../widgets/widgetDirectives";

interface ComposerNextActionsProps {
  nextActions: NextActionChip[];
  onSendChip: (prompt: string) => void;
  onFillChip: (prompt: string) => void;
}

export const ComposerNextActions: React.FC<ComposerNextActionsProps> = ({
  nextActions,
  onSendChip,
  onFillChip,
}) => {
  const { t } = useI18n();

  return (
    <div className="flex items-center gap-1.5 flex-wrap pb-1">
      <span className="inline-flex items-center gap-1 text-[11px] text-slate-500 mr-0.5 select-none">
        <Sparkles className="w-3 h-3 text-indigo-400/80" />
        {t("masterChat.nextActionsLabel")}
      </span>
      {nextActions.map((chip, idx) => (
        <button
          key={`${chip.label}-${idx}`}
          type="button"
          title={
            chip.send
              ? t("masterChat.nextActionSendHint", { prompt: chip.prompt })
              : t("masterChat.nextActionFillHint", { prompt: chip.prompt })
          }
          onClick={(e) => {
            if (chip.send && !e.shiftKey) {
              onSendChip(chip.prompt);
            } else {
              onFillChip(chip.prompt);
            }
          }}
          className="inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] text-indigo-200/95 bg-indigo-500/[0.09] hover:bg-indigo-500/[0.2] border border-indigo-400/25 hover:border-indigo-400/45 transition-colors cursor-pointer"
        >
          <span>{chip.label}</span>
          {chip.send && <ArrowUp className="w-3 h-3 opacity-60 rotate-45" />}
        </button>
      ))}
    </div>
  );
};
