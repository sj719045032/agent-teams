import React, { useMemo, useState } from "react";
import {
  ArrowLeft,
  CheckCircle2,
  FileText,
  Info,
  ListChecks,
  Loader2,
  MessageSquare,
  Network,
  RefreshCw,
  XCircle,
} from "lucide-react";
import type {
  NativeBoardMessage,
  NativeMultiAgentEngine,
  NativeMultiAgentSnapshot,
  NativeSubAgentRole,
  NativeSubAgentStatus,
  NativeSubAgentStep,
} from "../types";
import { useI18n } from "../i18n";
import { MarkdownBlock } from "./MarkdownBlock";

interface NativeSwarmPanelProps {
  snapshot: NativeMultiAgentSnapshot;
  loading?: boolean;
  onRefresh?: () => void;
  initialSelectedAgent?: string | null;
}

function localizeStepLabel(
  rawLabel: string,
  t: ReturnType<typeof useI18n>["t"]
): string {
  switch (rawLabel) {
    case "read_file":
    case "view_file":
    case "Read":
      return t("artifactDrawer.timeline.tools.readFile");
    case "write_file":
    case "write_to_file":
    case "Write":
      return t("artifactDrawer.timeline.tools.writeFile");
    case "edit_file":
    case "replace_file_content":
    case "Edit":
    case "file_change":
      return t("artifactDrawer.timeline.tools.editFile");
    case "multi_replace_file_content":
    case "MultiEdit":
      return t("artifactDrawer.timeline.tools.batchEdit");
    case "run_command":
    case "Bash":
    case "command_execution":
    case "exec_command":
    case "shell":
      return t("artifactDrawer.timeline.tools.runCommand");
    case "grep_search":
    case "Grep":
      return t("artifactDrawer.timeline.tools.grepSearch");
    case "find_by_name":
    case "Glob":
      return t("artifactDrawer.timeline.tools.findFiles");
    case "list_dir":
    case "LS":
      return t("artifactDrawer.timeline.tools.listDir");
    case "swarm":
      return t("artifactDrawer.swarm.toolSwarm");
    case "post_message":
      return t("artifactDrawer.swarm.toolPostMessage");
    case "read_board":
      return t("artifactDrawer.swarm.toolReadBoard");
    case "swarm_wait":
      return t("artifactDrawer.swarm.toolSwarmWait");
    case "invoke_subagent":
    case "Agent":
    case "Task":
      return t("artifactDrawer.swarm.toolDispatchSubagent");
    case "send_message":
    case "SendMessage":
      return t("artifactDrawer.swarm.toolSendMessage");
    case "update_focus":
    case "update_steps":
      return t("artifactDrawer.swarm.toolUpdateProgress");
    case "search_web":
      return t("artifactDrawer.swarm.toolSearchWeb");
    default:
      return rawLabel;
  }
}

function renderStepStatusIcon(status: NativeSubAgentStep["status"]) {
  const normalized = status.trim().toLowerCase();
  if (normalized === "error" || normalized === "failed") {
    return <XCircle className="w-3.5 h-3.5 text-rose-400 shrink-0" />;
  }
  if (normalized === "running" || normalized === "active") {
    return (
      <Loader2 className="w-3.5 h-3.5 text-sky-400 animate-spin shrink-0" />
    );
  }
  return <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />;
}

function getEngineMeta(
  engine: NativeMultiAgentEngine,
  t: ReturnType<typeof useI18n>["t"]
): { label: string; badgeClass: string } {
  switch (engine) {
    case "agy_swarm":
      return {
        label: t("artifactDrawer.swarm.engineAgySwarm"),
        badgeClass:
          "bg-indigo-500/18 text-indigo-200 border-indigo-400/35",
      };
    case "codex_multi_agent":
      return {
        label: t("artifactDrawer.swarm.engineCodexMultiAgent"),
        badgeClass:
          "bg-emerald-500/18 text-emerald-200 border-emerald-400/35",
      };
    case "claude_subagents":
      return {
        label: t("artifactDrawer.swarm.engineClaudeSubagents"),
        badgeClass:
          "bg-amber-500/18 text-amber-200 border-amber-400/35",
      };
    default:
      return {
        label: engine,
        badgeClass: "bg-slate-500/18 text-slate-200 border-white/[0.12]",
      };
  }
}

function getStatusMeta(
  status: NativeSubAgentStatus,
  t: ReturnType<typeof useI18n>["t"]
): { dotClass: string; textClass: string; label: string } {
  switch (status) {
    case "running":
      return {
        dotClass: "bg-sky-400 status-pulse",
        textClass: "text-sky-300",
        label: t("artifactDrawer.swarm.statusRunning"),
      };
    case "waiting":
      return {
        dotClass: "bg-amber-400",
        textClass: "text-amber-300",
        label: t("artifactDrawer.swarm.statusWaiting"),
      };
    case "completed":
      return {
        dotClass: "bg-emerald-400",
        textClass: "text-emerald-300",
        label: t("artifactDrawer.swarm.statusCompleted"),
      };
    default:
      return {
        dotClass: "bg-slate-500",
        textClass: "text-slate-400",
        label: t("artifactDrawer.swarm.statusStopped"),
      };
  }
}

function getRoleMeta(
  role: NativeSubAgentRole,
  t: ReturnType<typeof useI18n>["t"]
): { label: string; cls: string } {
  switch (role) {
    case "coordinator":
      return {
        label: t("artifactDrawer.swarm.roleCoordinator"),
        cls: "bg-violet-500/18 text-violet-200 border-violet-400/30",
      };
    case "worker":
      return {
        label: t("artifactDrawer.swarm.roleWorker"),
        cls: "bg-indigo-500/15 text-indigo-200 border-indigo-400/25",
      };
    case "subagent":
      return {
        label: t("artifactDrawer.swarm.roleSubagent"),
        cls: "bg-sky-500/15 text-sky-200 border-sky-400/25",
      };
    default:
      return {
        label: role,
        cls: "bg-white/[0.06] text-slate-300 border-white/[0.1]",
      };
  }
}

function getMessageKindMeta(
  kind: NativeBoardMessage["kind"],
  t: ReturnType<typeof useI18n>["t"]
): { label: string; badgeClass: string; cardClass: string } {
  const normalized = kind.trim().toLowerCase();
  if (normalized === "brief") {
    return {
      label: t("artifactDrawer.swarm.kindBrief"),
      badgeClass: "bg-indigo-500/20 text-indigo-200 border-indigo-400/30",
      cardClass: "bg-indigo-500/[0.07] border-indigo-400/25",
    };
  }
  if (normalized === "system") {
    return {
      label: t("artifactDrawer.swarm.kindSystem"),
      badgeClass: "bg-white/[0.06] text-slate-400 border-white/[0.08]",
      cardClass: "bg-white/[0.02] border-white/[0.06]",
    };
  }
  return {
    label:
      normalized === "message" || !normalized
        ? t("artifactDrawer.swarm.kindMessage")
        : kind,
    badgeClass: "bg-white/[0.05] text-slate-300 border-white/[0.09]",
    cardClass: "bg-[#131826] border-white/[0.08]",
  };
}

export const NativeSwarmPanel: React.FC<NativeSwarmPanelProps> = ({
  snapshot,
  loading = false,
  onRefresh,
  initialSelectedAgent = null,
}) => {
  const { t } = useI18n();
  const engineMeta = getEngineMeta(snapshot.engine, t);
  const hasBoard =
    snapshot.boardMessages.length > 0 || snapshot.engine === "agy_swarm";

  // `null` represents the global Shared Board view; a string selects that specific agent.
  const [selectedName, setSelectedName] = useState<string | null>(
    initialSelectedAgent
  );

  const defaultAgentName = useMemo(() => {
    if (snapshot.agents.length === 0) return null;
    const withContent = snapshot.agents.find(
      (a) => (a.steps?.length ?? 0) > 0 || Boolean(a.output?.trim())
    );
    return (withContent ?? snapshot.agents[0]).name;
  }, [snapshot.agents]);

  const effectiveSelectedName = useMemo(() => {
    if (selectedName !== null) {
      if (snapshot.agents.some((a) => a.name === selectedName)) {
        return selectedName;
      }
    }
    return hasBoard ? null : defaultAgentName;
  }, [selectedName, snapshot.agents, hasBoard, defaultAgentName]);

  const selectedAgent =
    effectiveSelectedName !== null
      ? snapshot.agents.find((a) => a.name === effectiveSelectedName) ?? null
      : null;

  return (
    <div className="flex-1 flex flex-col min-h-0 overflow-hidden">
      {/* Sticky Header + Compact Perspective Switcher Strip */}
      <div className="shrink-0 border-b border-white/[0.07] bg-[#0e121e]/95 px-5 py-3 space-y-2.5">
        <div className="max-w-[860px] mx-auto flex items-center justify-between gap-3">
          <div className="flex items-center gap-2.5 min-w-0">
            <span
              className={`inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full text-[11px] font-medium border shrink-0 ${engineMeta.badgeClass}`}
            >
              <Network className="w-3 h-3" />
              <span>{engineMeta.label}</span>
            </span>
            <h4
              className="text-[13px] font-semibold text-white truncate min-w-0"
              title={snapshot.title}
            >
              {snapshot.title}
            </h4>
          </div>

          {onRefresh && (
            <button
              type="button"
              onClick={onRefresh}
              disabled={loading}
              className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-slate-300 hover:text-white bg-white/[0.04] hover:bg-white/[0.08] border border-white/[0.08] transition-colors cursor-pointer disabled:opacity-50 shrink-0"
            >
              <RefreshCw
                className={`w-3 h-3 ${loading ? "animate-spin" : ""}`}
              />
              <span>{t("artifactDrawer.swarm.refresh")}</span>
            </button>
          )}
        </div>

        {/* Single-Row / Wrapping Compact Switcher: Global Board | @member pills */}
        <div className="max-w-[860px] mx-auto flex items-center gap-1.5 flex-wrap">
          {hasBoard && (
            <>
              <button
                type="button"
                aria-pressed={selectedAgent === null}
                onClick={() => setSelectedName(null)}
                className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11.5px] font-medium border transition-colors cursor-pointer shrink-0 ${
                  selectedAgent === null
                    ? "bg-indigo-500/20 text-indigo-100 border-indigo-400/50 ring-1 ring-indigo-400/35"
                    : "bg-white/[0.03] text-slate-300 border-white/[0.08] hover:bg-white/[0.07] hover:text-white"
                }`}
              >
                <MessageSquare className="w-3 h-3 text-indigo-300" />
                <span>{t("artifactDrawer.swarm.boardTab")}</span>
                <span className="font-mono text-[10.5px] text-indigo-200/80">
                  {snapshot.boardMessages.length}
                </span>
              </button>
              <span
                aria-hidden="true"
                className="h-4 w-px bg-white/[0.09] mx-0.5 shrink-0"
              />
            </>
          )}

          {snapshot.agents.map((agent) => {
            const statusMeta = getStatusMeta(agent.status, t);
            const roleMeta = getRoleMeta(agent.role, t);
            const isSelected = selectedAgent?.name === agent.name;
            const stepCount = agent.steps?.length ?? 0;
            const tooltipParts = [
              `@${agent.name}`,
              roleMeta.label,
              statusMeta.label,
              agent.model,
              agent.detail,
            ].filter(Boolean);

            return (
              <button
                key={`${agent.role}-${agent.name}`}
                type="button"
                aria-pressed={isSelected}
                title={tooltipParts.join(" · ")}
                onClick={() => setSelectedName(agent.name)}
                className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11.5px] border transition-colors cursor-pointer max-w-full ${
                  isSelected
                    ? "bg-violet-500/18 text-violet-100 border-violet-400/55 ring-1 ring-violet-400/40"
                    : "bg-white/[0.03] text-slate-300 border-white/[0.07] hover:bg-white/[0.07] hover:border-white/[0.14]"
                }`}
              >
                <span
                  className={`w-1.5 h-1.5 rounded-full shrink-0 ${statusMeta.dotClass}`}
                />
                <span className="font-mono font-medium truncate">
                  @{agent.name}
                </span>
                {stepCount > 0 && (
                  <span className="px-1 py-0.2 rounded bg-violet-500/15 border border-violet-400/25 font-mono text-[10px] text-violet-200 shrink-0">
                    {t("artifactDrawer.swarm.stepsCount", { count: stepCount })}
                  </span>
                )}
              </button>
            );
          })}
        </div>
      </div>

      {/* Dedicated Full-Height Viewport: EITHER Global Board OR Selected Member */}
      <div className="flex-1 overflow-y-auto px-5 py-4 min-h-0">
        <div className="max-w-[860px] mx-auto pb-4">
          {selectedAgent ? (
            (() => {
              const detailStatusMeta = getStatusMeta(selectedAgent.status, t);
              const detailRoleMeta = getRoleMeta(selectedAgent.role, t);
              const hasOutput = Boolean(selectedAgent.output?.trim());
              const steps = selectedAgent.steps ?? [];
              const hasSteps = steps.length > 0;

              return (
                <div className="space-y-4">
                  {/* Member Metadata Header */}
                  <div className="rounded-xl border border-violet-400/25 bg-[#101424] px-4 py-2.5 flex items-center justify-between gap-3 flex-wrap">
                    <div className="flex items-center gap-2 min-w-0 flex-wrap">
                      <span
                        className={`w-2 h-2 rounded-full shrink-0 ${detailStatusMeta.dotClass}`}
                      />
                      <span className="font-mono text-[13px] font-semibold text-violet-200 truncate">
                        @{selectedAgent.name}
                      </span>
                      <span
                        className={`px-1.5 py-0.2 rounded text-[10px] font-medium border shrink-0 ${detailRoleMeta.cls}`}
                      >
                        {detailRoleMeta.label}
                      </span>
                      <span
                        className={`text-[11px] font-medium shrink-0 ${detailStatusMeta.textClass}`}
                      >
                        {detailStatusMeta.label}
                      </span>
                      {selectedAgent.model && (
                        <span className="px-1.5 py-0.5 rounded bg-[#090c14] border border-white/[0.06] font-mono text-[10.5px] text-slate-400 truncate max-w-[220px]">
                          {selectedAgent.model}
                        </span>
                      )}
                      {selectedAgent.detail && (
                        <span
                          className="text-[11px] text-slate-400 truncate max-w-[280px]"
                          title={selectedAgent.detail}
                        >
                          {selectedAgent.detail}
                        </span>
                      )}
                    </div>

                    {hasBoard && (
                      <button
                        type="button"
                        onClick={() => setSelectedName(null)}
                        className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium text-indigo-200 hover:text-white bg-indigo-500/12 hover:bg-indigo-500/22 border border-indigo-400/25 transition-colors cursor-pointer shrink-0"
                      >
                        <ArrowLeft className="w-3 h-3" />
                        <span>{t("artifactDrawer.swarm.backToBoard")}</span>
                      </button>
                    )}
                  </div>

                  {/* Output / Report */}
                  {hasOutput && (
                    <div className="space-y-1.5">
                      <div className="flex items-center gap-1.5 text-[11.5px] font-medium text-slate-300 px-0.5">
                        <FileText className="w-3.5 h-3.5 text-emerald-400" />
                        <span>
                          {t("artifactDrawer.swarm.memberOutputTitle")}
                        </span>
                      </div>
                      <div className="rounded-xl bg-[#0c101b] border border-white/[0.07] px-4 py-3 text-[12.5px] text-slate-200 overflow-x-auto">
                        <MarkdownBlock content={selectedAgent.output} />
                      </div>
                    </div>
                  )}

                  {/* Full-Height Execution Steps (no cramped inner scroll box) */}
                  {hasSteps && (
                    <div className="space-y-1.5">
                      <div className="flex items-center gap-1.5 text-[11.5px] font-medium text-slate-300 px-0.5">
                        <ListChecks className="w-3.5 h-3.5 text-violet-400" />
                        <span>
                          {t("artifactDrawer.swarm.memberStepsTitle")}
                        </span>
                        <span className="font-mono text-[11px] text-slate-500">
                          ({steps.length})
                        </span>
                      </div>
                      <div className="rounded-xl bg-[#0c101b] border border-white/[0.07] divide-y divide-white/[0.04]">
                        {steps.map((step, idx) => (
                          <div
                            key={`${idx}-${step.label}-${step.detail}`}
                            className="flex items-center gap-2.5 px-3.5 py-2 text-[12px] leading-snug min-w-0"
                          >
                            {renderStepStatusIcon(step.status)}
                            <span className="font-medium text-slate-200 shrink-0">
                              {localizeStepLabel(step.label, t)}
                            </span>
                            {step.detail && (
                              <span
                                className="font-mono text-[11px] text-slate-400 truncate min-w-0 flex-1"
                                title={step.detail}
                              >
                                {step.detail}
                              </span>
                            )}
                          </div>
                        ))}
                      </div>
                    </div>
                  )}

                  {/* Empty hint for historical or pre-tool subagents */}
                  {!hasOutput && !hasSteps && (
                    <div className="rounded-xl px-4 py-3 bg-white/[0.025] border border-white/[0.06] flex items-start gap-2 text-[12px] text-slate-400">
                      <Info className="w-3.5 h-3.5 text-slate-500 shrink-0 mt-0.5" />
                      <span>{t("artifactDrawer.swarm.memberEmptyHint")}</span>
                    </div>
                  )}

                  {!hasBoard && (
                    <div className="rounded-xl px-3.5 py-2 bg-white/[0.02] border border-white/[0.05] flex items-start gap-2 text-[11.5px] text-slate-500">
                      <Info className="w-3.5 h-3.5 text-slate-500 shrink-0 mt-0.5" />
                      <span>{t("artifactDrawer.swarm.noBoardNote")}</span>
                    </div>
                  )}
                </div>
              );
            })()
          ) : snapshot.boardMessages.length > 0 ? (
            <div className="space-y-2.5">
              {snapshot.boardMessages.map((msg) => {
                const kindMeta = getMessageKindMeta(msg.kind, t);
                const isCoordinator =
                  msg.agent.trim().toLowerCase() === "coordinator";
                const agentExists = snapshot.agents.some(
                  (a) => a.name === msg.agent
                );

                return (
                  <div
                    key={`${msg.seq}-${msg.agent}-${msg.time}`}
                    className={`rounded-xl px-4 py-3 border ${kindMeta.cardClass}`}
                  >
                    <div className="flex items-center justify-between gap-2 mb-1.5 text-[11px]">
                      <div className="flex items-center gap-1.5 flex-wrap min-w-0">
                        <span className="font-mono text-[10.5px] text-slate-500">
                          #{msg.seq}
                        </span>
                        {agentExists ? (
                          <button
                            type="button"
                            onClick={() => setSelectedName(msg.agent)}
                            className={`font-mono font-semibold hover:underline cursor-pointer ${
                              isCoordinator
                                ? "text-violet-300"
                                : "text-emerald-300"
                            }`}
                          >
                            @{msg.agent}
                          </button>
                        ) : (
                          <span
                            className={`font-mono font-semibold ${
                              isCoordinator
                                ? "text-violet-300"
                                : "text-emerald-300"
                            }`}
                          >
                            @{msg.agent}
                          </span>
                        )}
                        <span
                          className={`px-1.5 py-0.2 rounded text-[10px] font-medium border ${kindMeta.badgeClass}`}
                        >
                          {kindMeta.label}
                        </span>
                      </div>
                      {msg.time && (
                        <span className="font-mono text-[10.5px] text-slate-500 tabular-nums shrink-0">
                          {msg.time}
                        </span>
                      )}
                    </div>

                    <div className="text-[12.5px] text-slate-200 overflow-x-auto">
                      <MarkdownBlock content={msg.text} />
                    </div>
                  </div>
                );
              })}
            </div>
          ) : (
            <div className="rounded-xl px-4 py-3 bg-white/[0.025] border border-white/[0.06] flex items-start gap-2 text-[12px] text-slate-400">
              <Info className="w-3.5 h-3.5 text-slate-500 shrink-0 mt-0.5" />
              <span>
                {hasBoard
                  ? t("artifactDrawer.swarm.boardEmptyHint")
                  : t("artifactDrawer.swarm.noBoardNote")}
              </span>
            </div>
          )}
        </div>
      </div>
    </div>
  );
};
