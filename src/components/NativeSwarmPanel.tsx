import React from "react";
import {
  Info,
  MessageSquare,
  Network,
  RefreshCw,
  Users,
} from "lucide-react";
import type {
  NativeBoardMessage,
  NativeMultiAgentEngine,
  NativeMultiAgentSnapshot,
  NativeSubAgentRole,
  NativeSubAgentStatus,
} from "../types";
import { useI18n } from "../i18n";
import { MarkdownBlock } from "./MarkdownBlock";

interface NativeSwarmPanelProps {
  snapshot: NativeMultiAgentSnapshot;
  loading?: boolean;
  onRefresh?: () => void;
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
}) => {
  const { t } = useI18n();
  const engineMeta = getEngineMeta(snapshot.engine, t);

  return (
    <div className="flex-1 overflow-y-auto px-5 py-4 min-h-0">
      <div className="max-w-[820px] mx-auto space-y-4 pb-4">
        {/* Top Summary Header */}
        <div className="rounded-2xl border border-white/[0.07] bg-[#101421] px-4 py-3 flex items-center justify-between gap-3">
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

        {/* Member Roster */}
        <div className="rounded-2xl border border-white/[0.07] bg-[#0e121e] p-4 space-y-3">
          <div className="flex items-center justify-between gap-2 text-[11.5px] text-slate-400">
            <span className="inline-flex items-center gap-1.5 font-medium text-slate-300">
              <Users className="w-3.5 h-3.5 text-indigo-400" />
              <span>{t("artifactDrawer.swarm.rosterTitle")}</span>
              <span className="font-mono text-[11px] text-slate-500">
                ({snapshot.agents.length})
              </span>
            </span>
          </div>

          <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
            {snapshot.agents.map((agent) => {
              const statusMeta = getStatusMeta(agent.status, t);
              const roleMeta = getRoleMeta(agent.role, t);

              return (
                <div
                  key={`${agent.role}-${agent.name}`}
                  className="rounded-xl px-3 py-2.5 bg-white/[0.03] border border-white/[0.07] flex flex-col gap-1.5 min-w-0"
                >
                  <div className="flex items-center justify-between gap-2 min-w-0">
                    <div className="flex items-center gap-1.5 min-w-0">
                      <span
                        className={`w-2 h-2 rounded-full shrink-0 ${statusMeta.dotClass}`}
                      />
                      <span
                        className="font-mono text-[12px] font-medium text-indigo-200 truncate"
                        title={agent.name}
                      >
                        @{agent.name}
                      </span>
                      <span
                        className={`px-1.5 py-0.2 rounded text-[10px] font-medium border shrink-0 ${roleMeta.cls}`}
                      >
                        {roleMeta.label}
                      </span>
                    </div>
                    <span
                      className={`text-[10.5px] font-medium shrink-0 ${statusMeta.textClass}`}
                    >
                      {statusMeta.label}
                    </span>
                  </div>

                  {(agent.model || agent.detail) && (
                    <div className="flex items-center gap-2 flex-wrap text-[11px] min-w-0">
                      {agent.model && (
                        <span
                          className="px-1.5 py-0.5 rounded bg-[#090c14] border border-white/[0.06] font-mono text-[10.5px] text-slate-300 truncate max-w-full"
                          title={agent.model}
                        >
                          {agent.model}
                        </span>
                      )}
                      {agent.detail && (
                        <span
                          className="text-slate-400 truncate min-w-0"
                          title={agent.detail}
                        >
                          {agent.detail}
                        </span>
                      )}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </div>

        {/* Shared Board Messages OR Delegation Note */}
        {snapshot.boardMessages.length > 0 ? (
          <div className="space-y-2.5">
            <div className="flex items-center gap-1.5 text-[11.5px] text-slate-400 px-1">
              <MessageSquare className="w-3.5 h-3.5 text-indigo-400" />
              <span className="font-medium text-slate-300">
                {t("artifactDrawer.swarm.boardTitle")}
              </span>
              <span className="font-mono text-[11px] text-slate-500">
                ({snapshot.boardMessages.length})
              </span>
            </div>

            {snapshot.boardMessages.map((msg) => {
              const kindMeta = getMessageKindMeta(msg.kind, t);
              const isCoordinator =
                msg.agent.trim().toLowerCase() === "coordinator";

              return (
                <div
                  key={`${msg.seq}-${msg.agent}-${msg.time}`}
                  className={`rounded-xl px-3.5 py-2.5 border ${kindMeta.cardClass}`}
                >
                  <div className="flex items-center justify-between gap-2 mb-1.5 text-[11px]">
                    <div className="flex items-center gap-1.5 flex-wrap min-w-0">
                      <span className="font-mono text-[10.5px] text-slate-500">
                        #{msg.seq}
                      </span>
                      <span
                        className={`font-mono font-semibold ${
                          isCoordinator
                            ? "text-violet-300"
                            : "text-emerald-300"
                        }`}
                      >
                        @{msg.agent}
                      </span>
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
          <div className="rounded-xl px-3.5 py-2.5 bg-white/[0.025] border border-white/[0.06] flex items-start gap-2 text-[12px] text-slate-400">
            <Info className="w-3.5 h-3.5 text-slate-500 shrink-0 mt-0.5" />
            <span>{t("artifactDrawer.swarm.noBoardNote")}</span>
          </div>
        )}
      </div>
    </div>
  );
};
