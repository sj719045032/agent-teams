import React, { useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  FilePen,
  FileText,
  Loader2,
  Search,
  Terminal,
  Wrench,
  XCircle,
} from "lucide-react";
import { StepActivityText } from "../StepActivityText";
import {
  ACTIVE_VISIBLE_TAIL_COUNT,
  ToolStatus,
  type ToolEntry,
  type ToolSeverity,
} from "./timelineParser";

function toolIcon(toolName: string, severity: ToolSeverity) {
  if (severity === "error") {
    return <XCircle className="w-3.5 h-3.5 text-rose-400 shrink-0" />;
  }
  if (severity === "warn") {
    return <AlertTriangle className="w-3.5 h-3.5 text-amber-400/75 shrink-0" />;
  }
  switch (toolName) {
    case "run_command":
    case "Bash":
    case "command_execution":
      return <Terminal className="w-3.5 h-3.5 text-amber-300 shrink-0" />;
    case "read_file":
    case "view_file":
    case "Read":
    case "list_dir":
    case "LS":
      return <FileText className="w-3.5 h-3.5 text-sky-300 shrink-0" />;
    case "write_file":
    case "write_to_file":
    case "Write":
    case "edit_file":
    case "replace_file_content":
    case "Edit":
    case "file_change":
    case "multi_replace_file_content":
    case "MultiEdit":
      return <FilePen className="w-3.5 h-3.5 text-emerald-300 shrink-0" />;
    case "grep_search":
    case "Grep":
    case "find_by_name":
    case "Glob":
      return <Search className="w-3.5 h-3.5 text-violet-300 shrink-0" />;
    default:
      return <Wrench className="w-3.5 h-3.5 text-slate-400 shrink-0" />;
  }
}

export const ToolGroupCard: React.FC<{
  tools: ToolEntry[];
  isActiveGroup: boolean;
  liveStepText?: string;
  liveStepKind?: string;
  showLiveFooter?: boolean;
  quietElapsedText?: string | null;
}> = React.memo(
  ({
    tools,
    isActiveGroup,
    liveStepText,
    liveStepKind,
    showLiveFooter = false,
    quietElapsedText = null,
  }) => {
    const collapsible = tools.length > ACTIVE_VISIBLE_TAIL_COUNT;
    const [userExpanded, setUserExpanded] = useState<boolean | null>(null);
    const hasError = tools.some((t) => t.severity === "error");

    const showAll = !collapsible || userExpanded === true;
    const showActiveTail =
      collapsible && isActiveGroup && userExpanded !== true;
    const visibleTools = showAll
      ? tools
      : showActiveTail
      ? tools.slice(-ACTIVE_VISIBLE_TAIL_COUNT)
      : [];
    const hiddenEarlierCount = tools.length - visibleTools.length;

    const isToolRowSpinning = (t: ToolEntry, idxInVisible: number): boolean => {
      if (!isActiveGroup || t.status !== ToolStatus.Running) return false;
      if (t.isImplicitActive) {
        return (
          idxInVisible === visibleTools.length - 1 &&
          liveStepKind !== "thinking"
        );
      }
      return true;
    };

    const hasSpinningTool = visibleTools.some((t, idx) =>
      isToolRowSpinning(t, idx)
    );
    const shouldRenderFooter =
      isActiveGroup &&
      showLiveFooter &&
      (liveStepKind === "thinking" || !hasSpinningTool);

    const handleToggle = () => {
      setUserExpanded((prev) => (prev === null ? true : !prev));
    };

    return (
      <div className="cv-auto pl-9">
        <div className="rounded-2xl bg-card border border-line-subtle px-3.5 py-2.5">
          {collapsible && (
            <button
              type="button"
              onClick={handleToggle}
              data-testid="tool-group-toggle"
              className="w-full flex items-center justify-between gap-2 text-left text-[12px] text-slate-300 hover:text-slate-100 cursor-pointer"
            >
              <div className="flex items-center gap-2 min-w-0">
                {showAll ? (
                  <ChevronDown className="w-3.5 h-3.5 text-slate-400 shrink-0" />
                ) : (
                  <ChevronRight className="w-3.5 h-3.5 text-slate-400 shrink-0" />
                )}
                {hasError ? (
                  <XCircle className="w-3.5 h-3.5 text-rose-400 shrink-0" />
                ) : isActiveGroup ? (
                  hasSpinningTool || shouldRenderFooter ? (
                    <span className="w-2 h-2 rounded-full bg-sky-400 status-pulse shrink-0 mx-0.5" />
                  ) : (
                    <Loader2 className="w-3.5 h-3.5 text-sky-400 animate-spin shrink-0" />
                  )
                ) : (
                  <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
                )}
                <span className="font-medium">
                  {showActiveTail
                    ? `执行中 · 已折叠前 ${hiddenEarlierCount} 步（共 ${tools.length} 步）`
                    : `执行了 ${tools.length} 步工具调用`}
                </span>
                {!showActiveTail && (
                  <span className="text-[11px] text-slate-500 truncate">
                    {tools[0]?.label} … {tools[tools.length - 1]?.label}
                  </span>
                )}
              </div>
              <span className="text-[10.5px] text-slate-500 shrink-0">
                {showAll ? "收起" : "展开全部"}
              </span>
            </button>
          )}

          {visibleTools.length > 0 && (
            <div
              className={`space-y-1.5 ${
                collapsible ? "mt-2.5 pt-2 border-t border-line-subtle" : ""
              }`}
            >
              {visibleTools.map((t, idx) => {
                const spinning = isToolRowSpinning(t, idx);
                return (
                  <div
                    key={t.id}
                    data-testid="tool-row"
                    data-tool-status={spinning ? "running" : t.status}
                    className="flex items-start gap-2 text-[12px] leading-relaxed"
                  >
                    <div className="mt-0.5">
                      {spinning ? (
                        <Loader2
                          className="w-3.5 h-3.5 text-sky-400 animate-spin shrink-0"
                          data-testid="tool-row-spinner"
                        />
                      ) : (
                        toolIcon(t.toolName, t.severity)
                      )}
                    </div>
                    <div className="min-w-0 flex-1">
                      {t.agentName && (
                        <span className="inline-flex items-center px-1.5 py-0.2 mr-1.5 rounded bg-violet-500/18 border border-violet-400/30 font-mono text-[10.5px] font-medium text-violet-200 align-middle">
                          @{t.agentName}
                        </span>
                      )}
                      <span
                        className={`font-medium mr-2 ${
                          t.severity === "warn"
                            ? "text-amber-200/80"
                            : t.severity === "error"
                            ? "text-rose-200"
                            : "text-slate-200"
                        }`}
                      >
                        {t.label}
                      </span>
                      <span
                        className="font-mono text-[11px] text-slate-400 break-all"
                        title={t.detail || t.toolName}
                      >
                        {(t.detail || t.toolName).slice(0, 180)}
                      </span>
                    </div>
                    {spinning && quietElapsedText && (
                      <span
                        data-testid="running-quiet-elapsed"
                        className="text-[11px] font-mono tabular-nums text-slate-500 shrink-0 mt-0.5"
                      >
                        {quietElapsedText}
                      </span>
                    )}
                  </div>
                );
              })}
            </div>
          )}

          {shouldRenderFooter && (
            <div
              data-testid="tool-group-live-footer"
              className="mt-2.5 pt-2 border-t border-line-subtle flex items-center gap-2 text-[12px] text-slate-300 min-w-0"
            >
              <Loader2 className="w-3.5 h-3.5 text-sky-400 animate-spin shrink-0" />
              <StepActivityText
                text={liveStepText}
                kind={liveStepKind}
                fallback="子 Agent 执行中"
                className="text-slate-300/90 min-w-0 flex-1"
              />
              {quietElapsedText && (
                <span
                  data-testid="running-quiet-elapsed"
                  className="ml-auto text-[11px] font-mono tabular-nums text-slate-500 shrink-0"
                >
                  {quietElapsedText}
                </span>
              )}
            </div>
          )}
        </div>
      </div>
    );
  }
);
