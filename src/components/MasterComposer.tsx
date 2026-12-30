import React from "react";
import { X } from "lucide-react";
import type {
  AutonomyLevel,
  ModelInfo,
  Project,
  ProviderBinaryStatus,
  Task,
  TeamDetail,
} from "../types";
import { useI18n } from "../i18n";
import { ONBOARDING_TARGETS } from "./onboarding";
import type { NextActionChip } from "./widgets/widgetDirectives";
import { PendingAttachmentBar } from "./AttachmentStrip";
import { SkillIcon } from "./composer/SkillIcon";
import { MentionChipBar } from "./composer/MentionChip";
import type { ComposerPrefill } from "./composer/mentionHelpers";
import type { ComposerQuote } from "./composer/messageQuote";
import { ComposerPalettePopup } from "./composer/ComposerPalettePopup";
import { ComposerQuoteBanner } from "./composer/ComposerQuoteBanner";
import { ComposerNextActions } from "./composer/ComposerNextActions";
import { ComposerToolbar } from "./composer/ComposerToolbar";
import { useMasterComposerController } from "./composer/useMasterComposerController";

interface MasterComposerProps {
  projects: Project[];
  activeTeams?: TeamDetail[];
  activeTasks: Task[];
  models: ModelInfo[];
  providers: ProviderBinaryStatus[];
  defaultWorkerProvider: string;
  workerModel?: string;
  defaultWorkerMode?: string;
  defaultAutonomyLevel?: AutonomyLevel;
  hasMessages: boolean;
  isWorking: boolean;
  nativeDropEnabled: boolean;
  canEscCancelMaster?: boolean;
  nextActions: NextActionChip[];
  prefillInput?: string | ComposerPrefill;
  onClearPrefill?: () => void;
  quotedMessage?: ComposerQuote | null;
  onClearQuote?: () => void;
  onJumpToMessage?: (msgId: string) => void;
  onChangeDefaultWorkerProvider?: (provider: string) => void;
  onChangeWorkerModel?: (model: string) => void;
  onChangeWorkerMode?: (mode: string) => void;
  onChangeAutonomyLevel?: (level: AutonomyLevel) => void;
  onSend: (
    text: string,
    attachmentIds: string[],
    skillId?: string | null,
    quotedMessageId?: string | null,
    relatedTaskIds?: string[]
  ) => Promise<void>;
  onCancelMaster: () => void;
  onReset: () => Promise<void>;
  onSendingChange: (sending: boolean) => void;
  onBeforeSendScroll: () => void;
  onDragOverChange: (over: boolean) => void;
  onOpenOnboarding?: () => void;
  onOpenSettings?: () => void;
}

export const MasterComposer = React.memo<MasterComposerProps>(
  ({
    projects,
    activeTeams = [],
    activeTasks,
    models,
    providers,
    defaultWorkerProvider,
    workerModel = "",
    defaultWorkerMode = "turbo",
    defaultAutonomyLevel = "milestone",
    hasMessages,
    isWorking,
    nativeDropEnabled,
    canEscCancelMaster = true,
    nextActions,
    prefillInput,
    onClearPrefill,
    quotedMessage,
    onClearQuote,
    onJumpToMessage,
    onChangeDefaultWorkerProvider,
    onChangeWorkerModel,
    onChangeWorkerMode,
    onChangeAutonomyLevel,
    onSend,
    onCancelMaster,
    onReset,
    onSendingChange,
    onBeforeSendScroll,
    onDragOverChange,
    onOpenOnboarding,
    onOpenSettings,
  }) => {
    const { t } = useI18n();
    const ctrl = useMasterComposerController({
      projects,
      activeTeams,
      activeTasks,
      isWorking,
      nativeDropEnabled,
      canEscCancelMaster,
      prefillInput,
      onClearPrefill,
      quotedMessage,
      onClearQuote,
      onSend,
      onCancelMaster,
      onReset,
      onSendingChange,
      onBeforeSendScroll,
      onDragOverChange,
      onOpenOnboarding,
      onOpenSettings,
    });

    return (
      <div className="px-4 pt-2.5 pb-3.5 border-t border-line-subtle bg-field shrink-0">
        <div className="max-w-[960px] xl:max-w-[1120px] 2xl:max-w-[1280px] mx-auto w-full relative space-y-1.5">
          {ctrl.paletteItems.length > 0 && ctrl.triggerMatch && (
            <ComposerPalettePopup
              mode={ctrl.triggerMatch.mode}
              paletteListRef={ctrl.paletteListRef}
              safePaletteIdx={ctrl.safePaletteIdx}
              onHoverIdx={ctrl.setPaletteIdx}
              onSelect={ctrl.applyPaletteItem}
              showSkillCategories={ctrl.showSkillCategories}
              filteredSlashSkills={ctrl.filteredSlashSkills}
              groupedSlashSkills={ctrl.groupedSlashSkills}
              allMentionGroups={ctrl.allMentionGroups}
              mentionGroups={ctrl.mentionGroups}
              mentionFilter={ctrl.mentionFilter}
              onMentionFilterChange={ctrl.setMentionFilter}
            />
          )}

          {ctrl.attachError && (
            <p className="text-[11.5px] text-rose-300 px-1">
              {ctrl.attachError}
            </p>
          )}

          {!isWorking &&
            !ctrl.input.trim() &&
            ctrl.mentions.length === 0 &&
            nextActions.length > 0 && (
              <ComposerNextActions
                nextActions={nextActions}
                onSendChip={(prompt) => void ctrl.handleSubmit(prompt)}
                onFillChip={(prompt) => {
                  ctrl.setInput(prompt);
                  ctrl.focusComposer();
                }}
              />
            )}

          <div
            data-onboarding-target={ONBOARDING_TARGETS.COMPOSER_INPUT}
            className="rounded-2xl bg-card border border-line focus-within:border-indigo-500/55 focus-within:shadow-[0_0_0_3px_rgba(99,102,241,0.14)] transition-all overflow-hidden"
          >
            {ctrl.quote && (
              <ComposerQuoteBanner
                quote={ctrl.quote}
                onJumpToMessage={onJumpToMessage}
                onClear={ctrl.clearQuote}
              />
            )}

            {ctrl.attachments.length > 0 && (
              <div className="px-3 pt-2.5">
                <PendingAttachmentBar
                  items={ctrl.attachments}
                  onRemove={ctrl.removeAttachment}
                  onAddClick={ctrl.handlePickImages}
                  uploading={ctrl.uploadingImage}
                />
              </div>
            )}

            {ctrl.selectedSkill && (
              <div className="px-3 pt-2.5 flex items-center gap-2 flex-wrap">
                <span className="inline-flex items-center gap-1.5 pl-2 pr-1.5 py-0.5 rounded-lg text-[11.5px] bg-indigo-500/16 border border-indigo-400/35 text-indigo-100">
                  <SkillIcon
                    icon={ctrl.selectedSkill.icon}
                    className="w-3 h-3"
                  />
                  <span className="font-mono font-semibold text-indigo-300">
                    {ctrl.selectedSkill.cmd}
                  </span>
                  <span className="text-slate-200">
                    {ctrl.selectedSkill.label}
                  </span>
                  {ctrl.selectedSkill.source !== "builtin" && (
                    <span className="px-1.5 py-0.5 rounded text-[10px] bg-tint-strong text-indigo-200/85 leading-none max-w-[120px] truncate">
                      {ctrl.selectedSkill.source === "user"
                        ? t("composer.skillSourceUser")
                        : ctrl.selectedSkill.projectName ||
                          t("composer.skillSourceWorkspace")}
                    </span>
                  )}
                  <button
                    type="button"
                    onClick={ctrl.clearSelectedSkill}
                    title={t("common.actions.cancel")}
                    className="ml-0.5 p-0.5 rounded hover:bg-white/10 text-indigo-200/80 hover:text-slate-100 transition-colors cursor-pointer"
                  >
                    <X className="w-3 h-3" />
                  </button>
                </span>
                <span className="text-[11px] text-slate-500 truncate">
                  {ctrl.selectedSkill.desc}
                </span>
              </div>
            )}

            {ctrl.liveMentions.length > 0 && (
              <div
                className={`px-3 ${ctrl.selectedSkill ? "pt-1.5" : "pt-2.5"}`}
              >
                <MentionChipBar
                  mentions={ctrl.liveMentions}
                  surface="composer"
                  onRemove={ctrl.handleRemoveMention}
                />
              </div>
            )}

            <textarea
              ref={ctrl.textareaRef}
              rows={2}
              value={ctrl.input}
              onChange={(e) => {
                const v = e.target.value;
                ctrl.setInput(v);
                if (
                  ctrl.paletteDismissedFor !== null &&
                  v !== ctrl.paletteDismissedFor
                ) {
                  ctrl.setPaletteDismissedFor(null);
                }
              }}
              onKeyDown={ctrl.handleKeyDown}
              onPaste={ctrl.handlePaste}
              placeholder={
                ctrl.selectedSkill?.placeholder || t("composer.placeholder")
              }
              className={`w-full resize-none bg-transparent px-3.5 ${
                ctrl.quote || ctrl.selectedSkill || ctrl.mentions.length > 0
                  ? "pt-2"
                  : "pt-3"
              } pb-1.5 text-[13.5px] leading-[1.6] text-slate-100 placeholder:text-slate-500 focus:outline-none`}
            />

            <ComposerToolbar
              projects={projects}
              skills={ctrl.skills}
              currentMentions={ctrl.liveMentions}
              currentDraftText={ctrl.input}
              currentSkillId={ctrl.selectedSkill?.id ?? null}
              defaultWorkerProvider={defaultWorkerProvider}
              workerModel={workerModel}
              defaultWorkerMode={defaultWorkerMode}
              defaultAutonomyLevel={defaultAutonomyLevel}
              providers={providers}
              models={models}
              hasMessages={hasMessages}
              isWorking={isWorking}
              uploadingImage={ctrl.uploadingImage}
              hasMentionTargets={ctrl.hasMentionTargets}
              canSend={ctrl.canSend}
              onChangeDefaultWorkerProvider={onChangeDefaultWorkerProvider}
              onChangeWorkerModel={onChangeWorkerModel}
              onChangeWorkerMode={onChangeWorkerMode}
              onChangeAutonomyLevel={onChangeAutonomyLevel}
              onInsertTrigger={ctrl.insertTrigger}
              onApplyTemplate={ctrl.handleApplyTemplate}
              onPickImages={ctrl.handlePickImages}
              onResetSession={ctrl.handleResetSession}
              onCancelMaster={ctrl.handleCancelMaster}
              onSubmit={() => void ctrl.handleSubmit()}
            />
          </div>
        </div>
      </div>
    );
  }
);
