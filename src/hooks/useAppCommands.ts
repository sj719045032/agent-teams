import { useCallback, useMemo, useRef } from "react";
import { api } from "../lib/api";
import {
  formatTaskArchiveReasons,
  formatTeamDisbandReasons,
} from "../components/ClosureSafetyBadge";
import type {
  AppSettings,
  ApprovalDecisionAction,
  AutonomyLevel,
  DeliveryAction,
  PendingApproval,
  Project,
  Task,
  TeamDetail,
} from "../types";
import { appStore, appStoreActions } from "../store/appStore";
import { useI18n } from "../i18n";
import {
  projectToMention,
  taskToMention,
  teamToMention,
  type ComposerPrefill,
} from "../components/composer/mentionHelpers";
import { getAutonomyLevelLabelKey } from "../components/settings/AutonomySettingsSection";
import { createMasterSendGuard } from "../utils/masterSendGuard";

interface UseAppCommandsParams {
  settings: AppSettings;
  pendingApprovals: PendingApproval[];
  showToast: (type: "info" | "success" | "error", text: string) => void;
  setChatPrefill: (prefill: string | ComposerPrefill | undefined) => void;
  onSyncBackendLocale: (language: string | null) => void;
}

export function useAppCommands({
  settings,
  pendingApprovals,
  showToast,
  setChatPrefill,
  onSyncBackendLocale,
}: UseAppCommandsParams) {
  const { t, locale } = useI18n();
  const settingsRef = useRef(settings);
  settingsRef.current = settings;
  const pendingApprovalsRef = useRef(pendingApprovals);
  pendingApprovalsRef.current = pendingApprovals;
  const tRef = useRef(t);
  tRef.current = t;
  const masterSendGuardRef = useRef(createMasterSendGuard());

  const handleSendMaster = useCallback(
    async (
      text: string,
      attachmentIds: string[],
      skillId?: string | null,
      quotedMessageId?: string | null,
      relatedTaskIds?: string[]
    ) => {
      const attempt = masterSendGuardRef.current.begin(
        text,
        attachmentIds,
        skillId
      );
      if (!attempt) return;
      let succeeded = false;
      try {
        await api.sendMasterMessage(
          text,
          attachmentIds,
          skillId,
          attempt.clientMessageId,
          quotedMessageId,
          relatedTaskIds
        );
        succeeded = true;
      } catch (e) {
        showToast(
          "error",
          tRef.current("common.toast.sendFailed", { error: String(e) })
        );
      } finally {
        attempt.finish(succeeded);
      }
    },
    [showToast]
  );

  const handlePromptMaster = useCallback(
    (text: string, autoSend = false) => {
      if (autoSend) {
        void handleSendMaster(text, []);
      } else {
        setChatPrefill(text);
      }
    },
    [handleSendMaster, setChatPrefill]
  );

  const handleCancelMaster = useCallback(async () => {
    try {
      const cancelled = await api.cancelMasterTurn();
      if (cancelled) {
        showToast("info", tRef.current("common.toast.masterCancelled"));
      }
    } catch (e) {
      showToast("error", String(e));
    }
  }, [showToast]);

  const handleChangeDefaultWorkerProvider = useCallback(
    async (provider: string) => {
      try {
        const next: AppSettings = {
          ...settingsRef.current,
          defaultWorkerProvider: provider,
          workerModel:
            (settingsRef.current.defaultWorkerProvider || "agy") === provider
              ? settingsRef.current.workerModel
              : "",
        };
        const saved = await api.saveSettings(next);
        appStoreActions.setSettings(saved);
        showToast(
          "success",
          tRef.current("common.toast.workerProviderSwitched", {
            provider: saved.defaultWorkerProvider || provider,
          })
        );
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleChangeWorkerModel = useCallback(
    async (model: string) => {
      try {
        const saved = await api.saveSettings({
          ...settingsRef.current,
          workerModel: model,
        });
        appStoreActions.setSettings(saved);
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleChangeWorkerMode = useCallback(
    async (mode: string) => {
      try {
        const saved = await api.setDefaultWorkerMode(mode, true);
        appStoreActions.setSettings(saved);
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleChangeAutonomyLevel = useCallback(
    async (level: AutonomyLevel) => {
      try {
        const saved = await api.setDefaultAutonomyLevel(level);
        appStoreActions.setSettings(saved);
        showToast(
          "success",
          tRef.current("autonomy.levelSwitchedToast", {
            level: tRef.current(getAutonomyLevelLabelKey(level)),
          })
        );
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleChangeTaskProvider = useCallback(
    async (taskId: string, provider: string) => {
      try {
        const updated = await api.updateTaskProvider(taskId, provider);
        showToast(
          "success",
          tRef.current("common.toast.taskProviderSwitched", {
            provider: updated.provider || provider,
          })
        );
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleResetMaster = useCallback(async () => {
    try {
      await api.resetMasterContext();
      masterSendGuardRef.current.reset();
      showToast("info", tRef.current("common.toast.masterReset"));
    } catch (e) {
      showToast("error", String(e));
    }
  }, [showToast]);

  const handleStopTask = useCallback(
    async (taskId: string) => {
      try {
        await api.stopTask(taskId);
        showToast("info", tRef.current("common.toast.taskStopRequested"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handlePostTeamMessage = useCallback(
    async (teamId: string, content: string, attachmentIds?: string[]) => {
      try {
        await api.postTeamMessage(teamId, content, null, attachmentIds);
        const refreshed = await api.listTeams();
        appStoreActions.setTeams(refreshed);
      } catch (e) {
        showToast("error", String(e));
        throw e;
      }
    },
    [showToast]
  );

  const handleDisbandTeam = useCallback(
    async (teamId: string, force = false): Promise<boolean> => {
      try {
        const outcome = await api.disbandTeamSafe(teamId, force);
        if (!outcome.disbanded) {
          const reasonsText = formatTeamDisbandReasons(
            outcome.preflight.reasons,
            tRef.current
          );
          showToast(
            "error",
            reasonsText
              ? tRef.current("archiveSafety.singleTeamBlockedToast", {
                  reasons: reasonsText,
                })
              : outcome.preflight.detail
          );
          return false;
        }
        // Apply immediate local team status patch from `outcome.team` to avoid flicker
        // while relying on backend `teams-updated` / `tasks-updated` push (no redundant IPC).
        if (outcome.team) {
          const currentTeams = appStore.getState().teams;
          const patched = currentTeams.map((detail) =>
            detail.team.id === outcome.team!.id
              ? { ...detail, team: outcome.team! }
              : detail
          );
          appStoreActions.setTeams(patched);
        }
        showToast("info", tRef.current("team.statusDisbanded"));
        return true;
      } catch (e) {
        showToast("error", String(e));
        return false;
      }
    },
    [showToast]
  );

  const handleDisbandCompletedTeams = useCallback(
    async (completedTeams: TeamDetail[]) => {
      if (completedTeams.length === 0) return;
      try {
        const report = await api.disbandCompletedTeams({
          teamIds: completedTeams.map((item) => item.team.id),
        });
        // Backend emits a single coalesced `teams-updated` + `tasks-updated` broadcast.
        const skippedReasons = formatTeamDisbandReasons(
          report.skipped.flatMap((item) => item.reasons),
          tRef.current
        );
        if (report.disbandedCount > 0 && report.skippedCount === 0) {
          showToast(
            "info",
            tRef.current("archiveSafety.batchTeamCleanedToast", {
              disbanded: report.disbandedCount,
            })
          );
        } else if (report.disbandedCount > 0) {
          showToast(
            "info",
            tRef.current("archiveSafety.batchTeamSkippedToast", {
              disbanded: report.disbandedCount,
              skipped: report.skippedCount,
              reasons: skippedReasons,
            })
          );
        } else if (report.skippedCount > 0) {
          showToast(
            "info",
            tRef.current("archiveSafety.batchTeamAllSkippedToast", {
              skipped: report.skippedCount,
              reasons: skippedReasons,
            })
          );
        }
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleResumeTeam = useCallback(
    async (teamId: string) => {
      try {
        await api.resumeTeam(teamId);
        const [refreshedTeams, refreshedTasks] = await Promise.all([
          api.listTeams(),
          api.listTasks(true),
        ]);
        appStoreActions.setTeams(refreshedTeams);
        appStoreActions.setTasks(refreshedTasks);
        showToast("success", tRef.current("team.resumedToast"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleRestoreTeam = useCallback(
    async (teamId: string) => {
      try {
        await api.restoreTeam(teamId);
        const [refreshedTeams, refreshedTasks] = await Promise.all([
          api.listTeams(),
          api.listTasks(true),
        ]);
        appStoreActions.setTeams(refreshedTeams);
        appStoreActions.setTasks(refreshedTasks);
        showToast("success", tRef.current("team.restoredToast"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleResumeTask = useCallback(
    async (task: Task) => {
      try {
        await api.resumeTask(task.id, {
          provider: task.provider || undefined,
          model: task.model || undefined,
        });
        showToast(
          "success",
          tRef.current("common.toast.taskResumed", { title: task.title })
        );
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleArchiveAllDone = useCallback(
    async (done: Task[]) => {
      if (done.length === 0) return;
      try {
        const report = await api.archiveCompletedTasks({
          taskIds: done.map((item) => item.id),
          includeUnmerged: false,
        });
        for (const archivedId of report.archivedIds) {
          appStoreActions.removeAttentionItem(`deliver:${archivedId}`);
          appStoreActions.removeAttentionItem(`verify:${archivedId}`);
        }
        const skippedReasons = formatTaskArchiveReasons(
          report.skipped.flatMap((item) => item.reasons),
          tRef.current
        );
        if (report.archivedCount > 0 && report.skippedCount === 0) {
          showToast(
            "info",
            tRef.current("common.toast.tasksArchivedAll", {
              count: report.archivedCount,
            })
          );
        } else if (report.archivedCount > 0) {
          showToast(
            "info",
            tRef.current("archiveSafety.batchTaskSkippedToast", {
              archived: report.archivedCount,
              skipped: report.skippedCount,
              reasons: skippedReasons,
            })
          );
        } else if (report.skippedCount > 0) {
          showToast(
            "info",
            tRef.current("archiveSafety.batchTaskAllSkippedToast", {
              skipped: report.skippedCount,
              reasons: skippedReasons,
            })
          );
        }
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleArchiveTask = useCallback(
    async (taskId: string, force = false): Promise<boolean> => {
      try {
        const outcome = await api.archiveTaskSafe(taskId, force);
        if (!outcome.archived) {
          const reasonsText = formatTaskArchiveReasons(
            outcome.preflight.reasons,
            tRef.current
          );
          showToast(
            "error",
            reasonsText
              ? tRef.current("archiveSafety.singleTaskBlockedToast", {
                  reasons: reasonsText,
                })
              : outcome.preflight.detail
          );
          return false;
        }
        appStoreActions.removeAttentionItem(`deliver:${taskId}`);
        appStoreActions.removeAttentionItem(`verify:${taskId}`);
        showToast("info", tRef.current("common.toast.taskArchived"));
        return true;
      } catch (e) {
        showToast("error", String(e));
        return false;
      }
    },
    [showToast]
  );

  const handleUnarchiveTask = useCallback(
    async (taskId: string) => {
      try {
        await api.unarchiveTask(taskId);
        showToast("success", tRef.current("common.toast.taskUnarchived"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleDeleteTask = useCallback(
    async (taskId: string) => {
      try {
        await api.deleteTask(taskId);
        showToast("info", tRef.current("common.toast.taskDeleted"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleQuickMerge = useCallback(
    async (taskId: string) => {
      try {
        const res = await api.mergeTaskWorktree(taskId);
        showToast(res.success ? "success" : "error", res.message);
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleRefreshAttentionInbox = useCallback(async () => {
    try {
      const snapshot = await api.getAttentionInbox();
      appStoreActions.setAttentionInbox(snapshot);
    } catch {
      // ignore transient refresh failure
    }
  }, []);

  const handleRunTaskVerification = useCallback(
    async (taskId: string) => {
      try {
        const receipt = await api.runTaskVerification(taskId);
        appStoreActions.upsertVerificationReceipt(receipt);
        showToast(
          receipt.passed ? "success" : "error",
          receipt.passed
            ? tRef.current("verification.runSuccessToast")
            : tRef.current("verification.runFailedToast", {
                code: receipt.exitCode,
              })
        );
        void handleRefreshAttentionInbox();
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [handleRefreshAttentionInbox, showToast]
  );

  const handleDeliverTask = useCallback(
    async (taskId: string, action: DeliveryAction) => {
      try {
        const outcome = await api.deliverTask(taskId, action, true);
        if (outcome.downgradedReason) {
          showToast(
            "info",
            tRef.current("delivery.downgradedNotice", {
              reason: outcome.downgradedReason,
            })
          );
        } else if (outcome.merged) {
          showToast(
            "success",
            outcome.cleanedUp
              ? tRef.current("delivery.mergedAndCleanedToast")
              : tRef.current("delivery.mergedOnlyToast")
          );
        } else if (outcome.prUrl) {
          api.openExternalUrl(outcome.prUrl).catch(() => {});
          showToast("success", outcome.prUrl);
        }
        void handleRefreshAttentionInbox();
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [handleRefreshAttentionInbox, showToast]
  );

  const handleResolveApproval = useCallback(
    async (
      approvalId: string,
      decision: ApprovalDecisionAction,
      reason?: string,
      answers?: Record<string, string[]>,
      overrides?: Record<string, unknown>
    ) => {
      try {
        await api.resolveTaskApproval(
          approvalId,
          decision,
          reason,
          answers,
          overrides
        );
        appStoreActions.removePendingApproval(approvalId);
        appStoreActions.removeAttentionItem(`approval:${approvalId}`);
        if (decision === "allow_task") {
          showToast("success", tRef.current("approval.toastAllowedTask"));
        } else if (decision === "allow_once") {
          showToast("success", tRef.current("approval.toastAllowedOnce"));
        } else if (decision === "answer") {
          showToast("success", tRef.current("approval.toastAnswered"));
        } else if (decision === "approve" || decision === "approve_gate") {
          showToast("success", tRef.current("approval.toastGateApproved"));
        } else if (decision === "edit" || decision === "edit_and_continue") {
          showToast("success", tRef.current("approval.toastGateEdited"));
        } else if (decision === "cancel" || decision === "cancel_gate") {
          showToast("info", tRef.current("approval.toastGateCancelled"));
        } else {
          showToast("info", tRef.current("approval.toastDenied"));
        }
        void handleRefreshAttentionInbox();
      } catch (e) {
        showToast("error", String(e));
        api
          .listPendingApprovals()
          .then(appStoreActions.setPendingApprovals)
          .catch(() => {});
        void handleRefreshAttentionInbox();
      }
    },
    [handleRefreshAttentionInbox, showToast]
  );

  const handleQuickApprove = useCallback(
    async (taskId: string) => {
      const live = pendingApprovalsRef.current.find(
        (a) => a.taskId === taskId
      );
      if (live) {
        if (live.interactionType === "question") {
          showToast("info", tRef.current("approval.questionBannerTitle"));
          return;
        }
        await handleResolveApproval(live.approvalId, "allow_once");
        return;
      }
      try {
        await api.sendToTask(
          taskId,
          "我已确认批准，请继续完成剩余工作。",
          undefined,
          false
        );
        showToast("success", tRef.current("common.toast.taskApproved"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [handleResolveApproval, showToast]
  );

  const handleQuoteTaskToMaster = useCallback(
    (task: Task, hint?: string) => {
      setChatPrefill({
        mentions: [taskToMention(task)],
        text: hint?.trim() ?? "",
      });
    },
    [setChatPrefill]
  );

  const handleQuoteTeamToMaster = useCallback(
    (detail: TeamDetail) => {
      setChatPrefill({
        mentions: [teamToMention(detail)],
      });
    },
    [setChatPrefill]
  );

  const handleQuoteProjectToMaster = useCallback(
    (project: Project) => {
      setChatPrefill({
        mentions: [projectToMention(project)],
      });
    },
    [setChatPrefill]
  );

  const handleApplyComposerPrefill = useCallback(
    (prefill: ComposerPrefill) => {
      setChatPrefill(prefill);
    },
    [setChatPrefill]
  );

  const handleDeleteProject = useCallback(
    async (projectId: string) => {
      try {
        await api.deleteProject(projectId);
        showToast("info", tRef.current("common.toast.projectRemoved"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleUpdatePartialSettings = useCallback(
    async (patch: Partial<AppSettings>) => {
      try {
        const next: AppSettings = { ...settingsRef.current, ...patch };
        const modeChanged =
          next.defaultWorkerMode !== settingsRef.current.defaultWorkerMode;
        const saved = await api.saveSettings(next);
        if (modeChanged) {
          await api.setDefaultWorkerMode(saved.defaultWorkerMode, true);
        }
        appStoreActions.setSettings(saved);
        if (saved.language) {
          onSyncBackendLocale(saved.language);
        }
        showToast("success", tRef.current("common.toast.settingsSaved"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast, onSyncBackendLocale]
  );

  const handleRefreshProviders = useCallback(async () => {
    try {
      const detected = await api.detectProviders();
      appStoreActions.setProviders(detected);
      const readyCount = detected.filter((p) => p.installed).length;
      showToast(
        "success",
        tRef.current("onboarding.step1.detected", { count: readyCount })
      );
    } catch (e) {
      showToast("error", String(e));
    }
  }, [showToast]);

  const handlePickFolderForOnboarding = useCallback(async () => {
    const dir = await api.pickDirectory();
    if (!dir) return;
    await handleSendMaster(
      locale === "en-US"
        ? `Connect local directory \`${dir}\` to my project list.`
        : `请把本地目录 \`${dir}\` 接入项目列表。`,
      []
    );
  }, [handleSendMaster, locale]);

  const handleRegisterRepo = useCallback(
    async (repo: { name: string; path: string }) => {
      try {
        const created = await api.saveProject({
          name: repo.name,
          path: repo.path,
          description: "",
          defaultMode: settingsRef.current.defaultWorkerMode,
        });
        showToast("success", `已接入项目「${created.name}」`);
      } catch (e) {
        showToast("error", `接入项目失败: ${String(e)}`);
      }
    },
    [showToast]
  );

  return useMemo(
    () => ({
      handleSendMaster,
      handlePromptMaster,
      handleCancelMaster,
      handleChangeDefaultWorkerProvider,
      handleChangeWorkerModel,
      handleChangeWorkerMode,
      handleChangeAutonomyLevel,
      handleChangeTaskProvider,
      handleResetMaster,
      handleStopTask,
      handlePostTeamMessage,
      handleDisbandTeam,
      handleDisbandCompletedTeams,
      handleResumeTeam,
      handleRestoreTeam,
      handleResumeTask,
      handleArchiveAllDone,
      handleArchiveTask,
      handleUnarchiveTask,
      handleDeleteTask,
      handleQuickMerge,
      handleRefreshAttentionInbox,
      handleRunTaskVerification,
      handleDeliverTask,
      handleResolveApproval,
      handleQuickApprove,
      handleQuoteTaskToMaster,
      handleQuoteTeamToMaster,
      handleQuoteProjectToMaster,
      handleApplyComposerPrefill,
      handleDeleteProject,
      handleUpdatePartialSettings,
      handleRefreshProviders,
      handlePickFolderForOnboarding,
      handleRegisterRepo,
    }),
    [
      handleSendMaster,
      handlePromptMaster,
      handleCancelMaster,
      handleChangeDefaultWorkerProvider,
      handleChangeWorkerModel,
      handleChangeWorkerMode,
      handleChangeAutonomyLevel,
      handleChangeTaskProvider,
      handleResetMaster,
      handleStopTask,
      handlePostTeamMessage,
      handleDisbandTeam,
      handleDisbandCompletedTeams,
      handleResumeTeam,
      handleRestoreTeam,
      handleResumeTask,
      handleArchiveAllDone,
      handleArchiveTask,
      handleUnarchiveTask,
      handleDeleteTask,
      handleQuickMerge,
      handleRefreshAttentionInbox,
      handleRunTaskVerification,
      handleDeliverTask,
      handleResolveApproval,
      handleQuickApprove,
      handleQuoteTaskToMaster,
      handleQuoteTeamToMaster,
      handleQuoteProjectToMaster,
      handleApplyComposerPrefill,
      handleDeleteProject,
      handleUpdatePartialSettings,
      handleRefreshProviders,
      handlePickFolderForOnboarding,
      handleRegisterRepo,
    ]
  );
}
