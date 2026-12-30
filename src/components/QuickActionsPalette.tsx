import React, { useEffect, useMemo, useRef, useState } from "react";
import type {
  ApprovalDecisionAction,
  AttentionInboxSnapshot,
  PendingApproval,
  Project,
  Task,
  TeamDetail,
} from "../types";
import { useI18n } from "../i18n";
import { useTheme } from "../theme";
import {
  isAttentionReadyForDelivery,
  isAttentionVerificationExhausted,
  selectActiveTeams,
  selectStandaloneTasks,
  useAppStore,
} from "../store/appStore";
import {
  getTaskStatusFlags,
  isTaskDone,
  isTaskUnarchived,
  isTeamCompleted,
} from "../utils/status";
import { resolveTaskCardCapabilities } from "../utils/cardQuickActions";
import {
  buildPromptTemplateApplication,
  getBuiltinPromptTemplateById,
  loadCustomPromptTemplates,
  loadPinnedTemplateIds,
  loadRecentTemplateIds,
  recordRecentTemplateUse,
  resolvePromptTemplates,
} from "../utils/promptTemplates";
import {
  buildQuickActionGroups,
  flattenQuickActionGroups,
  shouldQuickActionsHandleEnterKey,
  type QuickActionCategory,
  type QuickActionCategoryFilter,
  type QuickActionItem,
} from "../utils/quickActions";
import {
  serializeComposerMentions,
  type ComposerPrefill,
} from "./composer/mentionHelpers";
import {
  QuickActionRow,
  type QuickActionRowCallbacks,
} from "./quick-actions/QuickActionRow";
import { useTaskArchivePreflights } from "../hooks/useTaskArchivePreflights";
import {
  QuickActionsHeader,
  type QuickActionCategoryTab,
} from "./quick-actions/QuickActionsHeader";
import type { ArtifactTab } from "./TaskArtifactDrawer";

export interface QuickActionsPaletteProps {
  open: boolean;
  onClose: () => void;
  attentionInbox: AttentionInboxSnapshot;
  tasks: Task[];
  teams: TeamDetail[];
  projects: Project[];
  pendingApprovals: PendingApproval[];
  hasMessages: boolean;
  compact: boolean;
  onOpenAttentionInbox: () => void;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onOpenTeamBoard: (teamId: string) => void;
  onResolveApproval: (
    approvalId: string,
    decision: ApprovalDecisionAction
  ) => Promise<void>;
  onRunTaskVerification: (taskId: string) => Promise<void>;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onArchiveAllDone: (doneTasks: Task[]) => void;
  onResumeTeam: (teamId: string) => void;
  onDisbandCompletedTeams: (completedTeams: TeamDetail[]) => void;
  onQuoteTaskToMaster: (task: Task) => void;
  onQuoteTeamToMaster: (detail: TeamDetail) => void;
  onQuoteProjectToMaster: (project: Project) => void;
  onConfigureProject: (projectId: string) => void;
  onApplyComposerPrefill: (prefill: ComposerPrefill) => void;
  onSendMaster: (
    text: string,
    attachmentIds: string[],
    skillId?: string | null
  ) => Promise<void>;
  onPromptMaster: (text: string, autoSend?: boolean) => void;
  onPickFolder: () => Promise<void>;
  onResetMaster: () => Promise<void>;
  onToggleCompact: () => void;
  onOpenSettings: () => void;
  onOpenOnboarding: () => void;
}

export const QuickActionsPalette: React.FC<QuickActionsPaletteProps> = ({
  open,
  onClose,
  attentionInbox,
  tasks,
  teams,
  projects,
  pendingApprovals,
  hasMessages,
  compact,
  onOpenAttentionInbox,
  onInspectTask,
  onOpenTeamBoard,
  onResolveApproval,
  onRunTaskVerification,
  onStopTask,
  onResumeTask,
  onQuickApprove,
  onArchiveAllDone,
  onResumeTeam,
  onDisbandCompletedTeams,
  onQuoteTaskToMaster,
  onQuoteTeamToMaster,
  onQuoteProjectToMaster,
  onConfigureProject,
  onApplyComposerPrefill,
  onSendMaster,
  onPromptMaster,
  onPickFolder,
  onResetMaster,
  onToggleCompact,
  onOpenSettings,
  onOpenOnboarding,
}) => {
  const { t, locale } = useI18n();
  const { theme, cycleTheme } = useTheme();
  const skills = useAppStore((s) => s.skills);
  const workflowRuns = useAppStore((s) => s.workflowRuns);
  const pendingContinuations = useAppStore((s) => s.pendingContinuations);
  const livePreflights = useAppStore((s) => s.taskArchivePreflights);
  const verificationsByTask = useAppStore((s) => s.verificationsByTask);
  const isMasterWorking = useAppStore((s) => s.masterBusy);

  const [query, setQuery] = useState("");
  const [categoryFilter, setCategoryFilter] =
    useState<QuickActionCategoryFilter>("all");
  const [activeIdx, setActiveIdx] = useState(0);
  const [pendingConfirmReset, setPendingConfirmReset] = useState(false);
  const [storageVersion, setStorageVersion] = useState(0);

  const searchInputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  const themeLabel =
    theme === "light"
      ? t("topBar.theme.light")
      : theme === "system"
      ? t("topBar.theme.system")
      : t("topBar.theme.dark");

  useEffect(() => {
    if (!open) return;
    setQuery("");
    setCategoryFilter("all");
    setActiveIdx(0);
    setPendingConfirmReset(false);
    setStorageVersion((v) => v + 1);
    requestAnimationFrame(() => {
      searchInputRef.current?.focus();
    });
  }, [open]);

  const templates = useMemo(() => {
    void storageVersion;
    return resolvePromptTemplates(locale, {
      customTemplates: loadCustomPromptTemplates(),
      pinnedIds: loadPinnedTemplateIds(),
      recentIds: loadRecentTemplateIds(),
    });
  }, [locale, storageVersion]);

  const groups = useMemo(
    () =>
      buildQuickActionGroups({
        locale,
        query,
        categoryFilter,
        attentionInbox,
        tasks,
        teams,
        projects,
        workflowRuns,
        pendingContinuations,
        pendingApprovals,
        livePreflights,
        verificationsByTask,
        hasMessages,
        isMasterWorking,
        compact,
        themeLabel,
        customTemplates: templates,
      }),
    [
      locale,
      query,
      categoryFilter,
      attentionInbox,
      tasks,
      teams,
      projects,
      workflowRuns,
      pendingContinuations,
      pendingApprovals,
      livePreflights,
      verificationsByTask,
      hasMessages,
      isMasterWorking,
      compact,
      themeLabel,
      templates,
    ]
  );

  const flatItems = useMemo(() => flattenQuickActionGroups(groups), [groups]);
  const safeIdx =
    flatItems.length > 0 ? Math.min(activeIdx, flatItems.length - 1) : 0;

  useEffect(() => {
    setActiveIdx(0);
    setPendingConfirmReset(false);
  }, [query, categoryFilter]);

  useEffect(() => {
    if (!open || flatItems.length === 0) return;
    const activeEl = listRef.current?.querySelector<HTMLElement>(
      '[data-qa-active="true"]'
    );
    activeEl?.scrollIntoView({ block: "nearest" });
  }, [open, safeIdx, flatItems.length]);

  const standaloneActiveTasks = useMemo(
    () => selectStandaloneTasks(tasks).filter(isTaskUnarchived),
    [tasks]
  );
  useTaskArchivePreflights(standaloneActiveTasks, open);
  const doneStandaloneTasks = useMemo(
    () => standaloneActiveTasks.filter(isTaskDone),
    [standaloneActiveTasks]
  );
  const activeTeams = useMemo(() => selectActiveTeams(teams), [teams]);
  const completedTeams = useMemo(
    () => activeTeams.filter(isTeamCompleted),
    [activeTeams]
  );

  const runAndClose = (fn: () => void | Promise<void>) => {
    setPendingConfirmReset(false);
    onClose();
    void fn();
  };

  const applyTemplateAction = (
    item: Extract<QuickActionItem, { kind: "template" }>,
    forceEdit = false
  ) => {
    recordRecentTemplateUse(item.template.id);
    const defaultProject = projects.length === 1 ? projects[0] : null;
    const plan = buildPromptTemplateApplication(item.template, {
      targetProject: item.template.needsProject ? defaultProject : null,
      availableSkills: skills,
      forceEdit,
      replaceProjectMentions: Boolean(item.template.needsProject),
    });
    setPendingConfirmReset(false);
    onClose();
    if (plan.mode === "send" && !isMasterWorking) {
      const payloadText = serializeComposerMentions(
        plan.mentions,
        plan.text,
        locale
      );
      void onSendMaster(payloadText, [], plan.skillId);
    } else {
      onApplyComposerPrefill(plan.prefill);
    }
  };

  const runBuiltinTemplatePrompt = (templateId: string) => {
    const tpl = getBuiltinPromptTemplateById(templateId, locale);
    if (!tpl) return;
    runAndClose(() => onSendMaster(tpl.prompt, [], tpl.skillId ?? null));
  };

  const executeItem = (entry: QuickActionItem, shiftKey = false) => {
    if (
      pendingConfirmReset &&
      !(entry.kind === "workspace" && entry.actionId === "new_master_session")
    ) {
      setPendingConfirmReset(false);
    }

    switch (entry.kind) {
      case "attention": {
        const it = entry.item;
        if (
          (isAttentionReadyForDelivery(it) ||
            isAttentionVerificationExhausted(it)) &&
          it.taskId
        ) {
          runAndClose(() => onInspectTask(it.taskId!, "diff"));
        } else {
          runAndClose(() => onOpenAttentionInbox());
        }
        return;
      }
      case "template":
        applyTemplateAction(entry, shiftKey);
        return;
      case "workspace": {
        if (entry.disabled) return;
        switch (entry.actionId) {
          case "open_attention_inbox":
            runAndClose(() => onOpenAttentionInbox());
            break;
          case "archive_done_tasks":
            runAndClose(() => onArchiveAllDone(doneStandaloneTasks));
            break;
          case "disband_completed_teams":
            runAndClose(() => onDisbandCompletedTeams(completedTeams));
            break;
          case "run_status_check":
            runBuiltinTemplatePrompt("builtin-global-status");
            break;
          case "run_clean_workspaces":
            runBuiltinTemplatePrompt("builtin-clean-workspaces");
            break;
          case "scan_local_repos":
            runAndClose(() =>
              onPromptMaster(t("composer.scanReposTemplate"), false)
            );
            break;
          case "pick_project_folder":
            runAndClose(() => onPickFolder());
            break;
          case "new_master_session":
            if (!pendingConfirmReset) {
              setPendingConfirmReset(true);
            } else {
              runAndClose(() => onResetMaster());
            }
            break;
          case "toggle_compact":
            runAndClose(() => onToggleCompact());
            break;
          case "cycle_theme":
            runAndClose(() => cycleTheme());
            break;
          case "open_settings":
            runAndClose(() => onOpenSettings());
            break;
          case "open_onboarding":
            runAndClose(() => onOpenOnboarding());
            break;
        }
        return;
      }
      case "task": {
        const flags = getTaskStatusFlags(entry.task);
        const caps = resolveTaskCardCapabilities(entry.task, {
          project: entry.project ?? null,
          latestVerification: entry.latestVerification ?? null,
        });
        runAndClose(() =>
          onInspectTask(
            entry.task.id,
            flags.isRunning ? "timeline" : caps.hasDiff ? "diff" : "summary"
          )
        );
        return;
      }
      case "team":
        runAndClose(() => onOpenTeamBoard(entry.detail.team.id));
        return;
      case "project":
        runAndClose(() => onQuoteProjectToMaster(entry.project));
        return;
    }
  };

  const executeItemRef = useRef(executeItem);
  executeItemRef.current = executeItem;

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        if (pendingConfirmReset) {
          setPendingConfirmReset(false);
        } else {
          onClose();
        }
        return;
      }
      if (flatItems.length === 0) return;
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setPendingConfirmReset(false);
        setActiveIdx((i) => (i + 1) % flatItems.length);
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        setPendingConfirmReset(false);
        setActiveIdx((i) => (i - 1 + flatItems.length) % flatItems.length);
      } else if (e.key === "Enter") {
        const activeEl = document.activeElement;
        if (
          !shouldQuickActionsHandleEnterKey({
            isComposing: e.isComposing,
            keyCode: e.keyCode,
            activeElementTagName: activeEl?.tagName ?? null,
            activeElementIsSearchInput: activeEl === searchInputRef.current,
          })
        ) {
          return;
        }
        e.preventDefault();
        const chosen = flatItems[safeIdx] ?? flatItems[0];
        if (chosen) executeItemRef.current(chosen, e.shiftKey);
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [open, onClose, flatItems, safeIdx, pendingConfirmReset]);

  if (!open) return null;

  const sectionLabel = (cat: QuickActionCategory): string => {
    switch (cat) {
      case "attention":
        return t("quickActions.sectionAttention");
      case "templates":
        return t("quickActions.sectionTemplates");
      case "workspace":
        return t("quickActions.sectionWorkspace");
      case "tasks":
        return t("quickActions.sectionTasks");
      case "teams":
        return t("quickActions.sectionTeams");
      case "projects":
        return t("quickActions.sectionProjects");
    }
  };

  const categoryTabs: QuickActionCategoryTab[] = [
    { key: "all", label: t("quickActions.tabAll") },
    {
      key: "attention",
      label: t("quickActions.tabAttention"),
      count: attentionInbox.counts.total || undefined,
      urgent:
        attentionInbox.counts.pendingApprovals > 0 ||
        attentionInbox.counts.verificationExhausted > 0,
    },
    { key: "templates", label: t("quickActions.tabTemplates") },
    { key: "workspace", label: t("quickActions.tabWorkspace") },
    {
      key: "tasks",
      label: t("quickActions.tabTasks"),
      count: standaloneActiveTasks.length || undefined,
    },
    {
      key: "teams",
      label: t("quickActions.tabTeams"),
      count: activeTeams.length || undefined,
    },
    {
      key: "projects",
      label: t("quickActions.tabProjects"),
      count: projects.length || undefined,
    },
  ];

  const rowCallbacks: QuickActionRowCallbacks = {
    runAndClose,
    applyTemplateAction,
    onOpenAttentionInbox,
    onInspectTask,
    onOpenTeamBoard,
    onResolveApproval,
    onRunTaskVerification,
    onStopTask,
    onResumeTask,
    onQuickApprove,
    onResumeTeam,
    onQuoteTaskToMaster,
    onQuoteTeamToMaster,
    onConfigureProject,
  };

  let flatCursor = 0;

  return (
    <div
      data-testid="quick-actions-palette"
      role="dialog"
      aria-modal="true"
      aria-label={t("quickActions.dialogLabel")}
      onClick={onClose}
      className="fixed inset-0 z-[80] flex items-start justify-center bg-black/55 backdrop-blur-[2px] pt-[10vh] px-4"
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="w-full max-w-[680px] rounded-2xl bg-card border border-line-strong shadow-[0_24px_80px_rgba(0,0,0,0.78)] overflow-hidden flex flex-col max-h-[76vh]"
      >
        <QuickActionsHeader
          query={query}
          onQueryChange={setQuery}
          searchInputRef={searchInputRef}
          onClose={onClose}
          categoryFilter={categoryFilter}
          onCategoryChange={setCategoryFilter}
          tabs={categoryTabs}
        />

        {/* Results List */}
        <div
          ref={listRef}
          className="flex-1 min-h-0 overflow-y-auto p-2 space-y-2.5 scroll-stable"
        >
          {groups.length === 0 ? (
            <div className="py-12 px-4 text-center space-y-1.5">
              <p className="text-[13px] font-medium text-slate-200">
                {t("quickActions.emptyTitle")}
              </p>
              <p className="text-[12px] text-slate-500">
                {t("quickActions.emptyDesc")}
              </p>
            </div>
          ) : (
            groups.map((group) => (
              <section key={group.category} className="space-y-1">
                <div className="px-2.5 flex items-center justify-between text-[11px] font-medium text-slate-500 select-none">
                  <span>{sectionLabel(group.category)}</span>
                  {group.totalCount > group.items.length && (
                    <button
                      type="button"
                      onClick={() => setCategoryFilter(group.category)}
                      className="text-indigo-300 hover:text-indigo-200 cursor-pointer"
                    >
                      {t("quickActions.moreCount", { count: group.totalCount })}
                    </button>
                  )}
                </div>

                <div className="space-y-0.5">
                  {group.items.map((entry) => {
                    const idx = flatCursor++;
                    return (
                      <QuickActionRow
                        key={entry.id}
                        entry={entry}
                        active={idx === safeIdx}
                        compact={compact}
                        confirmingReset={
                          pendingConfirmReset &&
                          entry.kind === "workspace" &&
                          entry.actionId === "new_master_session"
                        }
                        onConfirmReset={() => runAndClose(() => onResetMaster())}
                        onCancelConfirmReset={() =>
                          setPendingConfirmReset(false)
                        }
                        onHover={() => setActiveIdx(idx)}
                        onExecute={(shiftKey) => executeItem(entry, shiftKey)}
                        callbacks={rowCallbacks}
                      />
                    );
                  })}
                </div>
              </section>
            ))
          )}
        </div>

        {/* Footer Hints */}
        <div className="px-4 py-2 border-t border-line-subtle bg-panel text-[10.5px] font-mono text-slate-500">
          {t("quickActions.footerHint")}
        </div>
      </div>
    </div>
  );
};
