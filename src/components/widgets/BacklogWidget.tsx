import React, { useMemo, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Circle,
  GitBranch,
  ListChecks,
  Play,
  Plus,
  RotateCcw,
  Sparkles,
  XCircle,
} from "lucide-react";
import type { BacklogItem, BacklogPriority } from "../../types";
import { api } from "../../lib/api";
import {
  appStoreActions,
  BUILTIN_WORKSPACE_PROJECT_ID,
  isBacklogItemOpen,
  selectBacklogItems,
  useAppStore,
} from "../../store/appStore";
import { BacklogStatus, isBacklogStatusCancelled } from "../../utils/status";
import { useI18n } from "../../i18n";
import { CollapsibleWidgetShell } from "./CollapsibleWidgetShell";
import type { WidgetRenderer } from "./widgetTypes";

function getStatusStyle(status: BacklogStatus): string {
  switch (status) {
    case BacklogStatus.InProgress:
      return "bg-sky-500/15 text-sky-200 border-sky-400/30";
    case BacklogStatus.Blocked:
      return "bg-amber-500/16 text-amber-200 border-amber-400/35";
    case BacklogStatus.Done:
      return "bg-emerald-500/15 text-emerald-300 border-emerald-400/30";
    case BacklogStatus.Cancelled:
      return "bg-tint text-slate-500 border-line-subtle";
    default:
      return "bg-indigo-500/12 text-indigo-200 border-indigo-400/25";
  }
}

function getStatusKey(status: BacklogStatus) {
  switch (status) {
    case BacklogStatus.InProgress:
      return "widgets.backlog.statusInProgress" as const;
    case BacklogStatus.Blocked:
      return "widgets.backlog.statusBlocked" as const;
    case BacklogStatus.Done:
      return "widgets.backlog.statusDone" as const;
    case BacklogStatus.Cancelled:
      return "widgets.backlog.statusCancelled" as const;
    default:
      return "widgets.backlog.statusPending" as const;
  }
}

function getPriorityStyle(priority: BacklogPriority): string {
  switch (priority) {
    case "p0":
      return "bg-rose-500/18 text-rose-200 border-rose-400/35";
    case "p1":
      return "bg-amber-500/14 text-amber-200 border-amber-400/30";
    case "p2":
      return "bg-tint text-slate-400 border-line-subtle";
  }
}

function getPriorityKey(priority: BacklogPriority) {
  switch (priority) {
    case "p0":
      return "widgets.backlog.priorityP0" as const;
    case "p1":
      return "widgets.backlog.priorityP1" as const;
    case "p2":
      return "widgets.backlog.priorityP2" as const;
  }
}

const StatusIcon: React.FC<{ status: BacklogStatus }> = ({ status }) => {
  switch (status) {
    case BacklogStatus.Done:
      return <CheckCircle2 className="w-3 h-3 text-emerald-400 shrink-0" />;
    case BacklogStatus.InProgress:
      return <Play className="w-3 h-3 text-sky-400 fill-current shrink-0" />;
    case BacklogStatus.Blocked:
      return <AlertTriangle className="w-3 h-3 text-amber-400 shrink-0" />;
    case BacklogStatus.Cancelled:
      return <XCircle className="w-3 h-3 text-slate-500 shrink-0" />;
    default:
      return <Circle className="w-3 h-3 text-indigo-300 shrink-0" />;
  }
};

/**
 * Lightweight inline Project Backlog ledger card (NOT a heavy Kanban/Ticket board).
 * Shows user-committed items only, supports quick status transitions, adding committed
 * items, and handing an item to Master to advance.
 */
export const BacklogWidget: WidgetRenderer = ({ card, ctx }) => {
  const { t } = useI18n();
  const allItems = useAppStore((s) => s.backlogItems);
  const projects = useAppStore((s) => s.projects);

  const [showClosed, setShowClosed] = useState(false);
  const [adding, setAdding] = useState(false);
  const [newTitle, setNewTitle] = useState("");
  const [newPriority, setNewPriority] = useState<BacklogPriority>("p1");
  const [selectedProjectId, setSelectedProjectId] = useState<string>("");
  const [busyId, setBusyId] = useState<string | null>(null);

  const projectIdFilter =
    typeof card.projectId === "string" && card.projectId.trim()
      ? card.projectId.trim()
      : null;

  const userProjects = useMemo(
    () =>
      projects.filter(
        (p) => p.kind !== "workspace" && p.id !== BUILTIN_WORKSPACE_PROJECT_ID
      ),
    [projects]
  );

  const effectiveProjectIdForAdd =
    projectIdFilter || selectedProjectId || userProjects[0]?.id || "";

  const visibleItems = useMemo(
    () => selectBacklogItems(allItems, projectIdFilter, showClosed),
    [allItems, projectIdFilter, showClosed]
  );

  const openCount = useMemo(
    () =>
      selectBacklogItems(allItems, projectIdFilter, false).filter(
        isBacklogItemOpen
      ).length,
    [allItems, projectIdFilter]
  );

  const handleTransition = async (item: BacklogItem, nextStatus: BacklogStatus) => {
    if (busyId) return;
    setBusyId(item.id);
    try {
      const updated = await api.updateBacklogItem({
        itemId: item.id,
        status: nextStatus,
      });
      appStoreActions.upsertBacklogItem(updated);
      appStoreActions.pushToast({
        type: "success",
        text: t("widgets.backlog.updatedToast"),
      });
    } catch (err) {
      appStoreActions.pushToast({ type: "error", text: String(err) });
    } finally {
      setBusyId(null);
    }
  };

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = newTitle.trim();
    const targetProject =
      effectiveProjectIdForAdd || userProjects[0]?.id || projects[0]?.id || "";
    if (!trimmed || !targetProject || busyId) return;
    setBusyId("__create__");
    try {
      const created = await api.createBacklogItem({
        projectId: targetProject,
        title: trimmed,
        priority: newPriority,
      });
      appStoreActions.upsertBacklogItem(created);
      setNewTitle("");
      setAdding(false);
      appStoreActions.pushToast({
        type: "success",
        text: t("widgets.backlog.createdToast"),
      });
    } catch (err) {
      appStoreActions.pushToast({ type: "error", text: String(err) });
    } finally {
      setBusyId(null);
    }
  };

  return (
    <CollapsibleWidgetShell
      icon={<ListChecks className="w-3.5 h-3.5 text-indigo-400" />}
      title={t("widgets.backlog.title")}
      badge={openCount}
      actions={
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={() => setShowClosed((v) => !v)}
            className="px-2 py-0.5 rounded-md text-[11px] text-slate-400 hover:text-slate-200 hover:bg-tint transition-colors cursor-pointer"
          >
            {showClosed
              ? t("widgets.backlog.hideClosed")
              : t("widgets.backlog.showClosed")}
          </button>
          {(userProjects.length > 0 || projectIdFilter) && (
            <button
              type="button"
              onClick={() => setAdding((v) => !v)}
              className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/25 transition-colors cursor-pointer"
            >
              <Plus className="w-3 h-3" />
              <span>{t("widgets.backlog.addBtn")}</span>
            </button>
          )}
        </div>
      }
    >
      <div className="p-2.5 space-y-2" data-testid="backlog-widget">
        {adding && (
          <form
            onSubmit={(e) => void handleCreate(e)}
            className="rounded-xl bg-tint-subtle border border-indigo-400/25 p-2.5 space-y-2"
          >
            <div className="flex items-center gap-2 flex-wrap">
              {!projectIdFilter && userProjects.length > 1 && (
                <select
                  value={effectiveProjectIdForAdd}
                  onChange={(e) => setSelectedProjectId(e.target.value)}
                  className="px-2 py-1 rounded-lg bg-field border border-line-subtle text-[11.5px] text-slate-200"
                >
                  {userProjects.map((p) => (
                    <option key={p.id} value={p.id}>
                      {p.name}
                    </option>
                  ))}
                </select>
              )}
              <select
                value={newPriority}
                onChange={(e) => setNewPriority(e.target.value as BacklogPriority)}
                className="px-2 py-1 rounded-lg bg-field border border-line-subtle text-[11.5px] text-slate-200"
              >
                <option value="p0">{t("widgets.backlog.priorityP0")}</option>
                <option value="p1">{t("widgets.backlog.priorityP1")}</option>
                <option value="p2">{t("widgets.backlog.priorityP2")}</option>
              </select>
              <input
                type="text"
                value={newTitle}
                onChange={(e) => setNewTitle(e.target.value)}
                placeholder={t("widgets.backlog.addPlaceholder")}
                className="flex-1 min-w-[180px] px-2.5 py-1 rounded-lg bg-field border border-line-subtle text-[12px] text-slate-100 placeholder:text-slate-500 focus:outline-none focus:border-indigo-400/50"
              />
            </div>
            <div className="flex items-center justify-end gap-1.5">
              <button
                type="button"
                onClick={() => {
                  setAdding(false);
                  setNewTitle("");
                }}
                className="px-2.5 py-1 rounded-lg text-[11.5px] text-slate-400 hover:text-slate-200 hover:bg-tint cursor-pointer"
              >
                {t("widgets.backlog.cancelBtn")}
              </button>
              <button
                type="submit"
                disabled={!newTitle.trim() || busyId === "__create__"}
                className="px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-indigo-100 bg-indigo-600/85 hover:bg-indigo-500 disabled:opacity-45 cursor-pointer"
              >
                {t("widgets.backlog.saveBtn")}
              </button>
            </div>
          </form>
        )}

        {visibleItems.length === 0 ? (
          <div className="py-4 text-center text-[12px] text-slate-500">
            {t("widgets.backlog.empty")}
          </div>
        ) : (
          visibleItems.map((item) => {
            const busy = busyId === item.id;
            const open = isBacklogItemOpen(item);

            return (
              <div
                key={item.id}
                data-testid={`backlog-item-${item.id}`}
                className="rounded-xl bg-tint-subtle border border-line-subtle px-3 py-2 space-y-1.5"
              >
                <div className="flex items-start justify-between gap-2 flex-wrap">
                  <div className="flex items-center gap-1.5 min-w-0 flex-1 flex-wrap">
                    <StatusIcon status={item.status} />
                    <span
                      className={`px-1.5 py-0.2 rounded text-[10px] font-mono font-semibold border shrink-0 ${getPriorityStyle(
                        item.priority
                      )}`}
                    >
                      {t(getPriorityKey(item.priority))}
                    </span>
                    <span
                      className={`px-1.5 py-0.2 rounded text-[10.5px] font-medium border shrink-0 ${getStatusStyle(
                        item.status
                      )}`}
                    >
                      {t(getStatusKey(item.status))}
                    </span>
                    <span className="text-[11px] text-slate-400 shrink-0">
                      [{item.projectName}]
                    </span>
                    <span
                      className={`text-[12.5px] font-medium truncate ${
                        isBacklogStatusCancelled(item)
                          ? "text-slate-500 line-through"
                          : "text-slate-100"
                      }`}
                    >
                      {item.title}
                    </span>
                  </div>

                  <div className="flex items-center gap-1 shrink-0 flex-wrap">
                    {item.linkedTeamId && (
                      <button
                        type="button"
                        onClick={() => ctx.onOpenTeamBoard(item.linkedTeamId!)}
                        title={t("widgets.backlog.openLinkedTeam")}
                        className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10.5px] text-indigo-300 bg-indigo-500/12 hover:bg-indigo-500/22 border border-indigo-400/25 cursor-pointer"
                      >
                        <GitBranch className="w-2.5 h-2.5" />
                        <span>{t("widgets.backlog.openLinkedTeam")}</span>
                      </button>
                    )}
                    {!item.linkedTeamId && item.linkedTaskId && (
                      <button
                        type="button"
                        onClick={() => ctx.onInspectTask(item.linkedTaskId!)}
                        title={t("widgets.backlog.openLinkedTask")}
                        className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10.5px] text-sky-300 bg-sky-500/12 hover:bg-sky-500/22 border border-sky-400/25 cursor-pointer"
                      >
                        <span>{t("widgets.backlog.openLinkedTask")}</span>
                      </button>
                    )}
                    {open && (
                      <>
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() =>
                            ctx.onPromptMaster(
                              t("widgets.backlog.masterAdvancePrompt", {
                                project: item.projectName,
                                title: item.title,
                              }),
                              true
                            )
                          }
                          className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/25 disabled:opacity-45 cursor-pointer"
                        >
                          <Sparkles className="w-3 h-3" />
                          <span>{t("widgets.backlog.advanceWithMaster")}</span>
                        </button>
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() =>
                            void handleTransition(item, BacklogStatus.Done)
                          }
                          className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-emerald-200 bg-emerald-500/12 hover:bg-emerald-500/22 border border-emerald-400/25 disabled:opacity-45 cursor-pointer"
                        >
                          <CheckCircle2 className="w-3 h-3" />
                          <span>{t("widgets.backlog.markDone")}</span>
                        </button>
                      </>
                    )}
                    {!open && (
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() =>
                          void handleTransition(item, BacklogStatus.Pending)
                        }
                        className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-slate-300 bg-tint hover:bg-tint-strong border border-line-subtle disabled:opacity-45 cursor-pointer"
                      >
                        <RotateCcw className="w-3 h-3" />
                        <span>{t("widgets.backlog.reopen")}</span>
                      </button>
                    )}
                  </div>
                </div>

                {item.description.trim() && (
                  <p className="text-[11.5px] text-slate-400 leading-relaxed pl-4">
                    {item.description}
                  </p>
                )}
                {item.userCommitment.trim() && (
                  <p className="text-[10.5px] text-slate-500 pl-4 truncate">
                    {t("widgets.backlog.commitmentPrefix")}
                    {item.userCommitment}
                  </p>
                )}
              </div>
            );
          })
        )}
      </div>
    </CollapsibleWidgetShell>
  );
};
