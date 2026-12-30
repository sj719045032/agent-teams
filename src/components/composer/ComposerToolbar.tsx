import React from "react";
import { ArrowUp, Paperclip, RotateCcw, Square } from "lucide-react";
import type {
  AutonomyLevel,
  ModelInfo,
  Project,
  ProviderBinaryStatus,
  SkillDef,
} from "../../types";
import { useI18n } from "../../i18n";
import { ConfirmPopover } from "../ConfirmPopover";
import { EngineConfigPopover } from "../EngineConfigPopover";
import { AutonomyLevelPopover } from "../AutonomyLevelPopover";
import type { ComposerMention } from "./mentionHelpers";
import type { AppliedTemplatePlan } from "../../utils/promptTemplates";
import { ComposerTemplateMenu } from "./ComposerTemplateMenu";

interface ComposerToolbarProps {
  projects: Project[];
  skills: SkillDef[];
  currentMentions: ComposerMention[];
  currentDraftText: string;
  currentSkillId: string | null;
  defaultWorkerProvider: string;
  workerModel: string;
  defaultWorkerMode: string;
  defaultAutonomyLevel: AutonomyLevel;
  providers: ProviderBinaryStatus[];
  models: ModelInfo[];
  hasMessages: boolean;
  isWorking: boolean;
  uploadingImage: boolean;
  hasMentionTargets: boolean;
  canSend: boolean;
  onChangeDefaultWorkerProvider?: (provider: string) => void;
  onChangeWorkerModel?: (model: string) => void;
  onChangeWorkerMode?: (mode: string) => void;
  onChangeAutonomyLevel?: (level: AutonomyLevel) => void;
  onInsertTrigger: (char: "@" | "/") => void;
  onApplyTemplate: (plan: AppliedTemplatePlan) => void;
  onPickImages: () => void;
  onResetSession: () => Promise<void>;
  onCancelMaster: () => void;
  onSubmit: () => void;
}

export const ComposerToolbar: React.FC<ComposerToolbarProps> = ({
  projects,
  skills,
  currentMentions,
  currentDraftText,
  currentSkillId,
  defaultWorkerProvider,
  workerModel,
  defaultWorkerMode,
  defaultAutonomyLevel,
  providers,
  models,
  hasMessages,
  isWorking,
  uploadingImage,
  hasMentionTargets,
  canSend,
  onChangeDefaultWorkerProvider,
  onChangeWorkerModel,
  onChangeWorkerMode,
  onChangeAutonomyLevel,
  onInsertTrigger,
  onApplyTemplate,
  onPickImages,
  onResetSession,
  onCancelMaster,
  onSubmit,
}) => {
  const { t } = useI18n();

  return (
    <div className="px-2.5 pb-2 pt-1 flex items-center justify-between gap-2">
      <div className="flex items-center gap-1.5 min-w-0 flex-wrap">
        {onChangeDefaultWorkerProvider && (
          <EngineConfigPopover
            role="worker"
            providerId={defaultWorkerProvider}
            modelValue={workerModel}
            modeValue={defaultWorkerMode}
            autonomyValue={defaultAutonomyLevel}
            providers={providers}
            agyModels={models}
            onChangeProvider={onChangeDefaultWorkerProvider}
            onChangeModel={onChangeWorkerModel ?? (() => {})}
            onChangeMode={onChangeWorkerMode}
            onChangeAutonomyLevel={onChangeAutonomyLevel}
          />
        )}

        {onChangeAutonomyLevel && (
          <AutonomyLevelPopover
            value={defaultAutonomyLevel}
            onChange={onChangeAutonomyLevel}
          />
        )}

        <button
          type="button"
          onClick={() => onInsertTrigger("@")}
          disabled={isWorking || !hasMentionTargets}
          title={t("composer.mentionProjectTitle")}
          className="group inline-flex items-center gap-1.5 px-2 py-1 rounded-md text-[11.5px] text-slate-400 hover:text-indigo-200 hover:bg-tint transition-colors cursor-pointer disabled:opacity-35"
        >
          <kbd className="inline-flex items-center justify-center w-4 h-4 rounded bg-tint border border-line group-hover:border-indigo-400/40 group-hover:text-indigo-200 font-mono text-[10.5px] leading-none text-slate-300 transition-colors">
            @
          </kbd>
          <span className="hidden sm:inline">
            {t("composer.mentionProject")}
          </span>
        </button>

        <button
          type="button"
          onClick={() => onInsertTrigger("/")}
          disabled={isWorking}
          title={t("composer.slashMenuTitle")}
          className="group inline-flex items-center gap-1.5 px-2 py-1 rounded-md text-[11.5px] text-slate-400 hover:text-indigo-200 hover:bg-tint transition-colors cursor-pointer disabled:opacity-35"
        >
          <kbd className="inline-flex items-center justify-center w-4 h-4 rounded bg-tint border border-line group-hover:border-indigo-400/40 group-hover:text-indigo-200 font-mono text-[10.5px] leading-none text-slate-300 transition-colors">
            /
          </kbd>
          <span className="hidden sm:inline">{t("composer.slashMenu")}</span>
        </button>

        <ComposerTemplateMenu
          projects={projects}
          skills={skills}
          currentMentions={currentMentions}
          currentDraftText={currentDraftText}
          currentSkillId={currentSkillId}
          disabled={isWorking}
          onApplyTemplate={onApplyTemplate}
        />

        <button
          type="button"
          onClick={onPickImages}
          disabled={uploadingImage || isWorking}
          title={t("composer.attachImageTitle")}
          className="inline-flex items-center gap-0.5 px-2 py-1 rounded-md text-[11.5px] text-slate-400 hover:text-indigo-200 hover:bg-tint transition-colors cursor-pointer disabled:opacity-35"
        >
          <Paperclip className="w-3.5 h-3.5" />
        </button>

        {hasMessages && (
          <ConfirmPopover
            title={t("common.confirm.resetMasterTitle")}
            description={t("common.confirm.resetMasterDesc")}
            okText={t("common.confirm.resetMasterOk")}
            cancelText={t("common.actions.cancel")}
            onConfirm={onResetSession}
            disabled={isWorking}
          >
            <button
              type="button"
              disabled={isWorking}
              title={t("composer.newSessionTitle")}
              className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11.5px] text-slate-500 hover:text-slate-200 hover:bg-tint transition-colors cursor-pointer disabled:opacity-35"
            >
              <RotateCcw className="w-3 h-3" />
              <span className="hidden sm:inline">
                {t("composer.newSession")}
              </span>
            </button>
          </ConfirmPopover>
        )}
      </div>

      <div className="flex items-center gap-2 shrink-0">
        {!hasMessages && (
          <span className="hidden md:inline text-[10.5px] text-slate-500 font-mono">
            {t("composer.shortcutHint")}
          </span>
        )}
        {isWorking ? (
          <button
            type="button"
            onClick={onCancelMaster}
            title={t("composer.stopTurnTitle")}
            className="w-8 h-8 rounded-full flex items-center justify-center bg-rose-500/20 text-rose-300 border border-rose-400/35 hover:bg-rose-500/30 transition-colors cursor-pointer"
          >
            <Square className="w-3 h-3 fill-current" />
          </button>
        ) : (
          <button
            type="button"
            onClick={onSubmit}
            disabled={!canSend}
            title={t("composer.sendTitle")}
            className="w-8 h-8 rounded-full flex items-center justify-center bg-indigo-500 hover:bg-indigo-400 text-white disabled:bg-tint-strong disabled:text-slate-400 disabled:hover:bg-tint-strong disabled:cursor-not-allowed transition-colors cursor-pointer"
          >
            <ArrowUp className="w-4 h-4" />
          </button>
        )}
      </div>
    </div>
  );
};
