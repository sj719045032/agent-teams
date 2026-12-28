import React, { useCallback, useEffect, useState } from "react";
import {
  BookOpen,
  Check,
  Loader2,
  Play,
  RefreshCw,
  Shield,
  ShieldCheck,
  ShieldOff,
  Sparkles,
  Terminal,
} from "lucide-react";
import type {
  AutonomyLevel,
  DeliveryPolicy,
  Project,
  ProjectRunbook,
  WorkflowRun,
} from "../../types";
import { api } from "../../lib/api";
import { appStore, appStoreActions } from "../../store/appStore";
import { useI18n } from "../../i18n";
import { getAutonomyLevelLabelKey } from "./AutonomySettingsSection";

export interface ProjectAutonomySectionProps {
  project: Project;
  globalAutonomyLevel?: AutonomyLevel;
  density?: "compact" | "full";
  initialRunbooks?: ProjectRunbook[];
  onSaved?: (project: Project) => void;
  onRunbookStarted?: (run: WorkflowRun) => void;
}

/**
 * Single source of truth for per-project verification gate, delivery policy,
 * autonomy override, and Project Runbooks authorization/execution.
 * Shared across `SettingsModal` (`PreferencesTab`, `density="full"`) and
 * `ProjectsWidget` (`density="compact"`).
 */
export const ProjectAutonomySection: React.FC<ProjectAutonomySectionProps> = ({
  project,
  globalAutonomyLevel = "milestone",
  density = "full",
  initialRunbooks,
  onSaved,
  onRunbookStarted,
}) => {
  const { t } = useI18n();
  const isCompact = density === "compact";

  const [verifyCommand, setVerifyCommand] = useState(
    project.verifyCommand ?? ""
  );
  const [deliveryPolicy, setDeliveryPolicy] = useState<DeliveryPolicy>(
    project.deliveryPolicy ?? "keep_worktree_for_review"
  );
  const [autonomyOverride, setAutonomyOverride] = useState<string>(
    project.autonomyOverride ?? "inherit"
  );
  const [detecting, setDetecting] = useState(false);
  const [saving, setSaving] = useState(false);

  const [runbooks, setRunbooks] = useState<ProjectRunbook[]>(
    initialRunbooks ?? []
  );
  const [loadingRunbooks, setLoadingRunbooks] = useState(false);
  const [discoveringRunbooks, setDiscoveringRunbooks] = useState(false);
  const [busyRunbookId, setBusyRunbookId] = useState<string | null>(null);

  useEffect(() => {
    setVerifyCommand(project.verifyCommand ?? "");
    setDeliveryPolicy(project.deliveryPolicy ?? "keep_worktree_for_review");
    setAutonomyOverride(project.autonomyOverride ?? "inherit");
  }, [
    project.id,
    project.verifyCommand,
    project.deliveryPolicy,
    project.autonomyOverride,
  ]);

  const loadRunbooks = useCallback(async () => {
    setLoadingRunbooks(true);
    try {
      const list = await api.listProjectRunbooks(project.id);
      setRunbooks(list);
    } catch {
      // Gracefully keep current runbooks list when backend is unavailable (e.g. preview)
    } finally {
      setLoadingRunbooks(false);
    }
  }, [project.id]);

  useEffect(() => {
    if (initialRunbooks !== undefined) {
      setRunbooks(initialRunbooks);
      return;
    }
    void loadRunbooks();
  }, [initialRunbooks, loadRunbooks]);

  const handleAutoDetect = async () => {
    if (detecting) return;
    setDetecting(true);
    try {
      const detected = await api.detectProjectVerifyCommand(project.id);
      if (detected && detected.trim()) {
        setVerifyCommand(detected.trim());
        appStoreActions.pushToast({
          type: "success",
          text: t("autonomy.project.detectedToast"),
        });
      } else {
        appStoreActions.pushToast({
          type: "info",
          text: t("autonomy.project.detectNotFoundToast"),
        });
      }
    } catch (err) {
      appStoreActions.pushToast({ type: "error", text: String(err) });
    } finally {
      setDetecting(false);
    }
  };

  const handleSave = async () => {
    if (saving) return;
    setSaving(true);
    try {
      const updated = await api.updateProjectAutonomySettings({
        projectId: project.id,
        verifyCommand: verifyCommand.trim() || null,
        deliveryPolicy,
        autonomyOverride:
          autonomyOverride === "inherit"
            ? null
            : (autonomyOverride as AutonomyLevel),
      });
      const prevProjects = appStore.getState().projects;
      if (prevProjects.some((p) => p.id === updated.id)) {
        appStoreActions.setProjects(
          prevProjects.map((p) => (p.id === updated.id ? updated : p))
        );
      }
      appStoreActions.pushToast({
        type: "success",
        text: t("autonomy.project.savedToast", { name: updated.name }),
      });
      onSaved?.(updated);
    } catch (err) {
      appStoreActions.pushToast({ type: "error", text: String(err) });
    } finally {
      setSaving(false);
    }
  };

  const handleDiscoverRunbooks = async () => {
    if (discoveringRunbooks) return;
    setDiscoveringRunbooks(true);
    try {
      const discovered = await api.discoverProjectRunbooks(project.id);
      setRunbooks(discovered);
    } catch (err) {
      appStoreActions.pushToast({ type: "error", text: String(err) });
    } finally {
      setDiscoveringRunbooks(false);
    }
  };

  const handleToggleAuthorize = async (rb: ProjectRunbook) => {
    if (busyRunbookId) return;
    setBusyRunbookId(rb.id);
    try {
      const nextAuthorized = !rb.authorizedByUser;
      const updated = await api.authorizeProjectRunbook(rb.id, nextAuthorized);
      setRunbooks((prev) =>
        prev.map((item) => (item.id === updated.id ? updated : item))
      );
      appStoreActions.pushToast({
        type: nextAuthorized ? "success" : "info",
        text: nextAuthorized
          ? t("autonomy.project.authorizedToast", { name: updated.name })
          : t("autonomy.project.revokedToast", { name: updated.name }),
      });
    } catch (err) {
      appStoreActions.pushToast({ type: "error", text: String(err) });
    } finally {
      setBusyRunbookId(null);
    }
  };

  const handleStartRunbook = async (rb: ProjectRunbook) => {
    if (busyRunbookId || !rb.authorizedByUser) return;
    setBusyRunbookId(rb.id);
    try {
      const run = await api.startProjectRunbook(project.id, rb.id, null);
      appStoreActions.upsertWorkflowRun(run);
      appStoreActions.pushToast({
        type: "success",
        text: t("autonomy.project.runStartedToast", { name: rb.name }),
      });
      onRunbookStarted?.(run);
    } catch (err) {
      appStoreActions.pushToast({ type: "error", text: String(err) });
    } finally {
      setBusyRunbookId(null);
    }
  };

  const globalLevelLabel = t(getAutonomyLevelLabelKey(globalAutonomyLevel));

  return (
    <div
      data-testid="project-autonomy-section"
      data-density={density}
      className={`${
        isCompact ? "p-2.5 space-y-2.5" : "p-3.5 space-y-3.5"
      } rounded-xl bg-field border border-line-subtle`}
    >
      {/* Verify Command + Auto-Detect */}
      <div className="space-y-1">
        <label className="flex items-center gap-1.5 text-[11.5px] font-medium text-slate-200">
          <Terminal className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
          <span>{t("autonomy.project.verifyCommandLabel")}</span>
        </label>
        <div className="flex items-center gap-1.5">
          <input
            type="text"
            value={verifyCommand}
            onChange={(e) => setVerifyCommand(e.target.value)}
            placeholder={t("autonomy.project.verifyCommandPlaceholder")}
            aria-label={t("autonomy.project.verifyCommandLabel")}
            className="flex-1 min-w-0 h-8 bg-canvas text-slate-100 text-[12px] font-mono px-2.5 rounded-lg border border-line focus:outline-none focus:border-emerald-500/60"
          />
          <button
            type="button"
            disabled={detecting}
            onClick={() => void handleAutoDetect()}
            className="inline-flex items-center gap-1 h-8 px-2.5 rounded-lg text-[11.5px] font-medium text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/30 disabled:opacity-45 cursor-pointer shrink-0 transition-colors"
          >
            {detecting ? (
              <Loader2 className="w-3 h-3 animate-spin" />
            ) : (
              <Sparkles className="w-3 h-3" />
            )}
            <span>
              {detecting
                ? t("autonomy.project.detectingBtn")
                : t("autonomy.project.autoDetectBtn")}
            </span>
          </button>
        </div>
      </div>

      {/* Delivery Policy + Autonomy Override */}
      <div
        className={`grid grid-cols-1 ${
          isCompact ? "sm:grid-cols-2 gap-2" : "sm:grid-cols-2 gap-3"
        }`}
      >
        <div className="space-y-1">
          <label className="text-[11.5px] font-medium text-slate-300 block">
            {t("autonomy.project.deliveryPolicyLabel")}
          </label>
          <select
            aria-label={t("autonomy.project.deliveryPolicyLabel")}
            value={deliveryPolicy}
            onChange={(e) =>
              setDeliveryPolicy(e.target.value as DeliveryPolicy)
            }
            className="w-full h-8 bg-canvas text-slate-100 text-[12px] px-2.5 rounded-lg border border-line focus:outline-none focus:border-indigo-500/60"
          >
            <option value="keep_worktree_for_review">
              {t("autonomy.project.policyKeepWorktree")}
            </option>
            <option value="create_draft_pr">
              {t("autonomy.project.policyCreateDraftPr")}
            </option>
            <option value="create_ready_pr">
              {t("autonomy.project.policyCreateReadyPr")}
            </option>
            <option value="local_merge_and_cleanup">
              {t("autonomy.project.policyLocalMergeCleanup")}
            </option>
          </select>
        </div>

        <div className="space-y-1">
          <label className="text-[11.5px] font-medium text-slate-300 block">
            {t("autonomy.project.autonomyOverrideLabel")}
          </label>
          <select
            aria-label={t("autonomy.project.autonomyOverrideLabel")}
            value={autonomyOverride}
            onChange={(e) => setAutonomyOverride(e.target.value)}
            className="w-full h-8 bg-canvas text-slate-100 text-[12px] px-2.5 rounded-lg border border-line focus:outline-none focus:border-indigo-500/60"
          >
            <option value="inherit">
              {t("autonomy.project.overrideInheritGlobal", {
                level: globalLevelLabel,
              })}
            </option>
            <option value="supervised">{t("autonomy.levelSupervised")}</option>
            <option value="milestone">{t("autonomy.levelMilestone")}</option>
            <option value="hands_free">{t("autonomy.levelHandsFree")}</option>
          </select>
        </div>
      </div>

      {/* Save Row */}
      <div className="flex items-center justify-end">
        <button
          type="button"
          disabled={saving}
          onClick={() => void handleSave()}
          className="inline-flex items-center gap-1.5 px-3 py-1 rounded-lg text-[11.5px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 disabled:opacity-45 cursor-pointer transition-colors"
        >
          {saving ? (
            <Loader2 className="w-3 h-3 animate-spin" />
          ) : (
            <Check className="w-3 h-3" />
          )}
          <span>
            {saving ? t("common.actions.saving") : t("common.actions.save")}
          </span>
        </button>
      </div>

      {/* Project Runbooks Subsection */}
      <div className="pt-2 border-t border-line-subtle space-y-2">
        <div className="flex items-center justify-between gap-2">
          <span className="inline-flex items-center gap-1.5 text-[11.5px] font-medium text-slate-200">
            <BookOpen className="w-3.5 h-3.5 text-violet-400 shrink-0" />
            <span>{t("autonomy.project.runbooksTitle")}</span>
          </span>
          <button
            type="button"
            disabled={discoveringRunbooks || loadingRunbooks}
            onClick={() => void handleDiscoverRunbooks()}
            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-slate-300 hover:text-slate-100 bg-tint hover:bg-tint-strong border border-line-subtle disabled:opacity-45 cursor-pointer transition-colors"
          >
            <RefreshCw
              className={`w-3 h-3 ${discoveringRunbooks ? "animate-spin" : ""}`}
            />
            <span>
              {discoveringRunbooks
                ? t("autonomy.project.discoveringRunbooksBtn")
                : t("autonomy.project.discoverRunbooksBtn")}
            </span>
          </button>
        </div>

        {runbooks.length === 0 ? (
          <p className="text-[11px] text-slate-500">
            {t("autonomy.project.noRunbooksHint")}
          </p>
        ) : (
          <div className="space-y-1.5">
            {runbooks.map((rb) => {
              const busy = busyRunbookId === rb.id;
              return (
                <div
                  key={rb.id}
                  data-testid={`runbook-row-${rb.id}`}
                  className="rounded-lg bg-canvas border border-line-subtle px-2.5 py-2 flex items-center justify-between gap-2 flex-wrap"
                >
                  <div className="min-w-0 flex-1 space-y-0.5">
                    <div className="flex items-center gap-1.5 flex-wrap">
                      <span className="text-[12px] font-medium text-slate-100 truncate">
                        {rb.name}
                      </span>
                      <span
                        className={`inline-flex items-center gap-1 px-1.5 py-0.2 rounded text-[10px] font-medium border ${
                          rb.authorizedByUser
                            ? "bg-emerald-500/15 text-emerald-300 border-emerald-400/30"
                            : "bg-amber-500/12 text-amber-200 border-amber-400/25"
                        }`}
                      >
                        {rb.authorizedByUser ? (
                          <ShieldCheck className="w-2.5 h-2.5" />
                        ) : (
                          <Shield className="w-2.5 h-2.5" />
                        )}
                        {rb.authorizedByUser
                          ? t("autonomy.project.runbookAuthorizedBadge")
                          : t("autonomy.project.runbookUnauthorizedBadge")}
                      </span>
                      <span className="text-[10.5px] text-slate-500">
                        {t("autonomy.project.runbookPrepareCount", {
                          count: rb.prepareSteps.length,
                        })}
                      </span>
                    </div>
                    {rb.description && (
                      <p className="text-[11px] text-slate-400 truncate">
                        {rb.description}
                      </p>
                    )}
                    <p className="text-[10.5px] font-mono text-slate-500 truncate">
                      {t("autonomy.project.runbookCommitPreview", {
                        command: rb.commitStep.command,
                      })}
                    </p>
                  </div>

                  <div className="flex items-center gap-1.5 shrink-0">
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => void handleToggleAuthorize(rb)}
                      className={`inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] font-medium border transition-colors cursor-pointer disabled:opacity-45 ${
                        rb.authorizedByUser
                          ? "text-amber-200 bg-amber-500/12 hover:bg-amber-500/22 border-amber-400/25"
                          : "text-emerald-200 bg-emerald-500/15 hover:bg-emerald-500/25 border-emerald-400/30"
                      }`}
                    >
                      {rb.authorizedByUser ? (
                        <ShieldOff className="w-3 h-3" />
                      ) : (
                        <ShieldCheck className="w-3 h-3" />
                      )}
                      <span>
                        {rb.authorizedByUser
                          ? t("autonomy.project.revokeBtn")
                          : t("autonomy.project.authorizeBtn")}
                      </span>
                    </button>

                    <button
                      type="button"
                      disabled={busy || !rb.authorizedByUser}
                      onClick={() => void handleStartRunbook(rb)}
                      className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] font-medium text-white bg-violet-600 hover:bg-violet-500 disabled:opacity-35 disabled:cursor-not-allowed cursor-pointer transition-colors"
                    >
                      {busy ? (
                        <Loader2 className="w-3 h-3 animate-spin" />
                      ) : (
                        <Play className="w-3 h-3 fill-current" />
                      )}
                      <span>
                        {busy
                          ? t("autonomy.project.runningBtn")
                          : t("autonomy.project.runBtn")}
                      </span>
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
};
