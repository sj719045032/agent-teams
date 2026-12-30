import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  Loader2,
  Maximize2,
  Minimize2,
  PanelRight,
  Paperclip,
  Play,
  Power,
  RotateCcw,
  Send,
  Users,
  X,
} from "lucide-react";
import type { TeamDetail } from "../types";
import { api } from "../lib/api";
import { trackUiAction } from "../lib/uiActionTracker";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import { SlideDrawer } from "./SlideDrawer";
import { PendingAttachmentBar } from "./AttachmentStrip";
import { useImeEnterGuard } from "./composer/imeEnterGuard";
import { useImageAttachments } from "../hooks/useImageAttachments";
import { useStickyAutoScroll } from "../hooks/useStickyAutoScroll";
import { isTeamRunning, useAppStore } from "../store/appStore";
import {
  TeamStatus,
  isTaskStoppedOrError,
  isTeamDisbanded,
  isTeamNotDisbanded,
  isTeamPaused,
} from "../utils/status";
import { assessTeamDisbandSafety } from "../utils/closureSafety";
import { useI18n } from "../i18n";
import { TeamClosureBadge } from "./ClosureSafetyBadge";
import { TeamDisbandAction } from "./SafeArchiveAction";
import {
  RowOverflowMenu,
  type RowOverflowMenuItem,
} from "./RowOverflowMenu";
import { TeamRosterStrip } from "./team-board/TeamRosterStrip";
import { TeamMessageList } from "./team-board/TeamMessageList";

interface TeamBoardDrawerProps {
  teams: TeamDetail[];
  activeTeamId: string | null;
  stacked?: boolean;
  isTopLayer?: boolean;
  pinned?: boolean;
  nativeDropEnabled?: boolean;
  onTogglePin?: () => void;
  onSelectTeam: (teamId: string) => void;
  onClose: () => void;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onPostMessage: (
    teamId: string,
    content: string,
    attachmentIds?: string[]
  ) => Promise<void>;
  onResumeTeam?: (teamId: string) => Promise<void> | void;
  onRestoreTeam?: (teamId: string) => Promise<void> | void;
  onDisbandTeam: (
    teamId: string,
    force?: boolean
  ) => Promise<boolean | void>;
}

export const TeamBoardDrawer: React.FC<TeamBoardDrawerProps> = ({
  teams,
  activeTeamId,
  stacked = false,
  isTopLayer = true,
  pinned = false,
  nativeDropEnabled = true,
  onTogglePin,
  onClose,
  onInspectTask,
  onPostMessage,
  onResumeTeam,
  onRestoreTeam,
  onDisbandTeam,
}) => {
  const { t } = useI18n();
  const workflowRuns = useAppStore((s) => s.workflowRuns);
  const pendingContinuations = useAppStore((s) => s.pendingContinuations);
  const pendingApprovals = useAppStore((s) => s.pendingApprovals);
  const [input, setInput] = useState("");
  const [sending, setSending] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [remoteDetail, setRemoteDetail] = useState<TeamDetail | null>(null);
  const [loadingRemote, setLoadingRemote] = useState(false);
  const [remoteFailedTeamId, setRemoteFailedTeamId] = useState<string | null>(
    null
  );
  const drawerContainerRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const imeGuard = useImeEnterGuard();

  const teamInStore = useMemo(() => {
    if (!activeTeamId) return null;
    return teams.find((x) => x.team.id === activeTeamId) ?? null;
  }, [teams, activeTeamId]);

  useEffect(() => {
    if (!activeTeamId || teamInStore) {
      setLoadingRemote(false);
      setRemoteFailedTeamId(null);
      return;
    }
    let cancelled = false;
    setLoadingRemote(true);
    setRemoteFailedTeamId(null);
    api
      .getTeamDetail(activeTeamId)
      .then((detail) => {
        if (!cancelled) {
          setRemoteDetail(detail);
          setRemoteFailedTeamId(null);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setRemoteDetail((prev) =>
            prev?.team.id === activeTeamId ? null : prev
          );
          setRemoteFailedTeamId(activeTeamId);
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoadingRemote(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [activeTeamId, teamInStore]);

  const current = useMemo(() => {
    if (activeTeamId) {
      if (teamInStore) return teamInStore;
      if (remoteDetail?.team.id === activeTeamId) return remoteDetail;
      return null;
    }
    return teams[0] ?? null;
  }, [teams, activeTeamId, teamInStore, remoteDetail]);

  const currentDisbandPreflight = useMemo(
    () =>
      current
        ? assessTeamDisbandSafety(current, {
            workflowRuns,
            pendingContinuations,
            pendingApprovals,
          })
        : null,
    [current, workflowRuns, pendingContinuations, pendingApprovals]
  );

  const canPost = Boolean(current && isTeamNotDisbanded(current));
  const imageAttachments = useImageAttachments({
    disabled: sending || !canPost,
    nativeDropEnabled: nativeDropEnabled && isTopLayer && canPost,
    dropTargetRef: pinned ? drawerContainerRef : undefined,
    resetKey: current?.team.id ?? null,
  });

  const {
    scrollContainerRef,
    contentContainerRef,
    handleScroll: handleBoardScroll,
    showScrollToBottom,
    scrollToBottom,
    engageSticky,
  } = useStickyAutoScroll({
    resetKey: current?.team.id ?? null,
    enabled: Boolean(current),
  });

  const handleSubmit = async (e?: React.FormEvent) => {
    e?.preventDefault();
    const text = input.trim();
    const attIds = imageAttachments.attachmentIds;
    if (
      !current ||
      sending ||
      imageAttachments.uploading ||
      (!text && attIds.length === 0)
    ) {
      return;
    }
    engageSticky();
    setSending(true);
    try {
      const effectiveText = text || t("team.imageOnlyFallback");
      await onPostMessage(current.team.id, effectiveText, attIds);
      setInput("");
      imageAttachments.clearAttachments();
    } catch {
      // Error toast is already surfaced by the caller; keep user draft intact.
    } finally {
      setSending(false);
    }
  };

  const insertMention = (memberName: string) => {
    const tag = `@${memberName} `;
    setInput((prev) =>
      prev.includes(tag) ? prev : prev ? `${prev.trimEnd()} ${tag}` : tag
    );
    inputRef.current?.focus();
  };

  const statusBadge = (status: TeamStatus) => {
    switch (status) {
      case TeamStatus.Paused:
        return {
          label: t("team.statusPaused"),
          cls: "bg-amber-500/18 text-amber-200 border-amber-400/35",
        };
      case TeamStatus.Completed:
        return {
          label: t("team.statusCompleted"),
          cls: "bg-sky-500/18 text-sky-200 border-sky-400/35",
        };
      case TeamStatus.Disbanded:
        return {
          label: t("team.statusDisbanded"),
          cls: "bg-slate-500/20 text-slate-400 border-line",
        };
      default:
        return {
          label: t("team.statusActive"),
          cls: "bg-emerald-500/18 text-emerald-200 border-emerald-400/35",
        };
    }
  };

  return (
    <SlideDrawer
      width={
        pinned
          ? stacked
            ? "44vw"
            : "46vw"
          : expanded
          ? "min(1180px, 92vw)"
          : stacked
          ? "min(680px, 52vw)"
          : "min(760px, 60vw)"
      }
      pinned={pinned}
      stacked={stacked}
      covered={!isTopLayer}
      isTopLayer={isTopLayer}
      onClose={onClose}
    >
      {({ requestClose }) => (
        <div
          ref={drawerContainerRef}
          {...imageAttachments.dropHandlers}
          className="relative flex flex-col flex-1 min-h-0"
        >
          {imageAttachments.draggingOver && (
            <div className="pointer-events-none absolute inset-2 z-30 rounded-2xl border-2 border-dashed border-indigo-400/75 bg-indigo-950/75 backdrop-blur-[2px] flex flex-col items-center justify-center gap-2 text-indigo-100">
              <Paperclip className="w-7 h-7 text-indigo-300" />
              <p className="text-[13px] font-medium">
                {t("team.dropImagesHint")}
              </p>
            </div>
          )}

          {/* Header */}
          <div className="px-4 py-3 border-b border-line-subtle bg-card flex items-center justify-between gap-3 shrink-0">
            <div className="flex items-center gap-2 min-w-0">
              <Users className="w-4 h-4 text-indigo-400 shrink-0" />
              <h3 className="text-[13.5px] font-semibold text-slate-100 truncate">
                {current ? current.team.title : t("team.drawerTitle")}
              </h3>
              {current && (
                <>
                  <span
                    className={`px-1.5 py-0.2 rounded-full text-[10.5px] font-medium border shrink-0 ${
                      statusBadge(current.team.status).cls
                    }`}
                  >
                    {statusBadge(current.team.status).label}
                  </span>
                  {currentDisbandPreflight && (
                    <TeamClosureBadge
                      preflight={currentDisbandPreflight}
                      compact
                    />
                  )}
                  <span className="px-1.5 py-0.2 rounded bg-tint text-[10.5px] font-mono text-slate-400 shrink-0">
                    {t("team.rounds", {
                      used: current.team.handoffRoundsUsed,
                      max: current.team.maxHandoffRounds,
                    })}
                  </span>
                </>
              )}
            </div>

            <div className="flex items-center gap-1.5 shrink-0">
              {current &&
                onResumeTeam &&
                isTeamNotDisbanded(current) &&
                !isTeamRunning(current) &&
                (isTeamPaused(current) ||
                  current.members.some(isTaskStoppedOrError)) && (
                  <button
                    type="button"
                    onClick={() => {
                      trackUiAction("team_drawer.resume", "team_drawer");
                      void onResumeTeam(current.team.id);
                    }}
                    className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium text-emerald-200 bg-emerald-500/18 hover:bg-emerald-500/30 border border-emerald-400/30 transition-colors cursor-pointer"
                  >
                    <Play className="w-3 h-3 fill-current" />
                    <span>{t("team.resume")}</span>
                  </button>
                )}
              {current &&
                currentDisbandPreflight &&
                isTeamNotDisbanded(current) && (
                  <RowOverflowMenu
                    size="sm"
                    testId="team-drawer-more-btn"
                    title={t("artifactDrawer.git.moreActions")}
                    telemetrySurface="team_drawer"
                    items={
                      [
                        {
                          id: "team_drawer.disband",
                          render: ({
                            closeMenu,
                            dangerItemClassName,
                            trackClick,
                          }) => (
                            <TeamDisbandAction
                              preflight={currentDisbandPreflight}
                              onConfirmDisband={(force) => {
                                trackClick("team_drawer.disband");
                                closeMenu();
                                return onDisbandTeam(current.team.id, force);
                              }}
                            >
                              <button
                                type="button"
                                role="menuitem"
                                data-testid="team-drawer-disband-btn"
                                className={dangerItemClassName}
                              >
                                <Power className="w-3.5 h-3.5 shrink-0" />
                                <span className="truncate">
                                  {t("team.disband")}
                                </span>
                              </button>
                            </TeamDisbandAction>
                          ),
                        },
                      ] satisfies RowOverflowMenuItem[]
                    }
                  />
                )}
              {onTogglePin && (
                <button
                  type="button"
                  onClick={onTogglePin}
                  title={
                    pinned
                      ? t("artifactDrawer.unpinSplit")
                      : t("artifactDrawer.pinSplit")
                  }
                  className={`inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium border transition-colors cursor-pointer ${
                    pinned
                      ? "bg-indigo-500/22 text-indigo-100 border-indigo-400/40"
                      : "bg-tint text-slate-300 hover:text-slate-100 hover:bg-tint-strong border-line"
                  }`}
                >
                  <PanelRight className="w-3.5 h-3.5" />
                  <span>
                    {pinned
                      ? t("artifactDrawer.pinnedShort")
                      : t("artifactDrawer.pinShort")}
                  </span>
                </button>
              )}
              {!pinned && (
                <button
                  type="button"
                  onClick={() => setExpanded((v) => !v)}
                  title={
                    expanded
                      ? t("artifactDrawer.restoreWidth")
                      : t("artifactDrawer.expandWidth")
                  }
                  className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
                >
                  {expanded ? (
                    <Minimize2 className="w-3.5 h-3.5" />
                  ) : (
                    <Maximize2 className="w-3.5 h-3.5" />
                  )}
                </button>
              )}
              <button
                type="button"
                onClick={requestClose}
                title={t("common.actions.closeEsc")}
                className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
              >
                <X className="w-4 h-4" />
              </button>
            </div>
          </div>

          {!current ? (
            <div className="flex-1 flex flex-col items-center justify-center text-slate-400 text-[13px] px-6 text-center gap-2">
              {loadingRemote ||
              (Boolean(activeTeamId) &&
                !teamInStore &&
                remoteFailedTeamId !== activeTeamId) ? (
                <>
                  <Loader2 className="w-6 h-6 text-indigo-400 animate-spin" />
                  <p>{t("team.loadingTeamDetail")}</p>
                </>
              ) : (
                <>
                  <Users className="w-8 h-8 text-slate-600" />
                  <p>{t("team.empty")}</p>
                </>
              )}
            </div>
          ) : (
            <>
              <TeamRosterStrip
                current={current}
                onInsertMention={insertMention}
                onInspectTask={onInspectTask}
              />

              <TeamMessageList
                messages={current.messages}
                scrollContainerRef={scrollContainerRef}
                contentContainerRef={contentContainerRef}
                onScroll={handleBoardScroll}
                showScrollToBottom={showScrollToBottom}
                onScrollToBottom={() => scrollToBottom({ smooth: true })}
              />

              {isTeamDisbanded(current) && onRestoreTeam && (
                <div className="px-4 py-2.5 border-t border-line-subtle bg-card shrink-0 flex items-center justify-between gap-3">
                  <p className="text-[12px] text-slate-400 leading-snug">
                    {t("team.disbandedFooterHint")}
                  </p>
                  <button
                    type="button"
                    data-testid="team-drawer-footer-restore-btn"
                    onClick={() => void onRestoreTeam(current.team.id)}
                    title={t("team.restoreTitle")}
                    className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-sky-100 bg-sky-500/22 hover:bg-sky-500/35 border border-sky-400/35 transition-colors cursor-pointer shrink-0"
                  >
                    <RotateCcw className="w-3.5 h-3.5" />
                    <span>{t("team.restore")}</span>
                  </button>
                </div>
              )}

              {isTeamNotDisbanded(current) && (
                <div className="px-4 py-2.5 border-t border-line-subtle bg-card shrink-0">
                  <form
                    onSubmit={(e) => void handleSubmit(e)}
                    className="space-y-1.5"
                  >
                    {imageAttachments.error && (
                      <p className="text-[11.5px] text-rose-300 px-1">
                        {imageAttachments.error}
                      </p>
                    )}
                    <div className="rounded-xl bg-canvas border border-line focus-within:border-indigo-400/55 overflow-hidden transition-colors">
                      {(imageAttachments.attachments.length > 0 ||
                        imageAttachments.uploading) && (
                        <PendingAttachmentBar
                          items={imageAttachments.attachments}
                          onRemove={imageAttachments.removeAttachment}
                          onAddClick={
                            imageAttachments.canAddMore
                              ? imageAttachments.pickImages
                              : undefined
                          }
                          uploading={imageAttachments.uploading}
                        />
                      )}
                      <div className="flex items-center gap-2 p-1.5">
                        <button
                          type="button"
                          onClick={() => void imageAttachments.pickImages()}
                          disabled={
                            sending ||
                            imageAttachments.uploading ||
                            !imageAttachments.canAddMore
                          }
                          title={t("composer.attachImageTitle")}
                          aria-label={t("composer.attachImageTitle")}
                          className="p-2 rounded-lg text-slate-400 hover:text-indigo-200 hover:bg-tint disabled:opacity-35 transition-colors cursor-pointer shrink-0"
                        >
                          <Paperclip className="w-4 h-4" />
                        </button>
                        <input
                          ref={inputRef}
                          type="text"
                          value={input}
                          onChange={(e) => setInput(e.target.value)}
                          onPaste={imageAttachments.handlePaste}
                          onCompositionStart={imeGuard.markCompositionStart}
                          onCompositionEnd={imeGuard.markCompositionEnd}
                          onKeyUp={imeGuard.handleKeyUp}
                          onKeyDown={(e) => {
                            const imeDecision = imeGuard.evaluateKeyDown(e);
                            if (imeDecision === "swallow_enter") {
                              e.preventDefault();
                            }
                          }}
                          disabled={sending}
                          placeholder={t("team.inputPlaceholder")}
                          className="flex-1 bg-transparent px-1.5 py-1.5 text-[12.5px] text-slate-100 placeholder:text-slate-500 focus:outline-none"
                        />
                        <button
                          type="submit"
                          disabled={
                            sending ||
                            imageAttachments.uploading ||
                            (!input.trim() &&
                              imageAttachments.attachments.length === 0)
                          }
                          className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium bg-indigo-500 hover:bg-indigo-400 text-white disabled:opacity-40 transition-colors cursor-pointer shrink-0"
                        >
                          {sending ? (
                            <Loader2 className="w-3.5 h-3.5 animate-spin" />
                          ) : (
                            <Send className="w-3.5 h-3.5" />
                          )}
                          <span>{t("team.send")}</span>
                        </button>
                      </div>
                    </div>
                  </form>
                </div>
              )}
            </>
          )}
        </div>
      )}
    </SlideDrawer>
  );
};
