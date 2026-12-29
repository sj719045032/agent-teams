import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowDown,
  AtSign,
  ChevronDown,
  ChevronRight,
  Eye,
  FileDiff,
  Loader2,
  Maximize2,
  MessageSquare,
  Minimize2,
  PanelRight,
  Paperclip,
  Play,
  Power,
  Send,
  Users,
  X,
} from "lucide-react";
import type { TeamDetail } from "../types";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import { ProviderBadge } from "./ProviderBadge";
import { RunLocationBadge, formatCompactWorkdir } from "./RunLocationBadge";
import { MarkdownBlock } from "./MarkdownBlock";
import { ConfirmPopover } from "./ConfirmPopover";
import { ContinuationBanner } from "./ContinuationBanner";
import { SlideDrawer } from "./SlideDrawer";
import { AttachmentGallery, PendingAttachmentBar } from "./AttachmentStrip";
import { useImageAttachments } from "../hooks/useImageAttachments";
import { useStickyAutoScroll } from "../hooks/useStickyAutoScroll";
import {
  formatTaskProjectLabel,
  isTeamRunning,
  isWorkspaceTask,
} from "../store/appStore";
import { useI18n } from "../i18n";

interface TeamBoardDrawerProps {
  teams: TeamDetail[];
  activeTeamId: string | null;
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
  onDisbandTeam: (teamId: string) => Promise<void>;
}

export const TeamBoardDrawer: React.FC<TeamBoardDrawerProps> = ({
  teams,
  activeTeamId,
  isTopLayer = true,
  pinned = false,
  nativeDropEnabled = true,
  onTogglePin,
  onClose,
  onInspectTask,
  onPostMessage,
  onResumeTeam,
  onDisbandTeam,
}) => {
  const { t, formatRelativeTime } = useI18n();
  const [input, setInput] = useState("");
  const [sending, setSending] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [expandedArtifacts, setExpandedArtifacts] = useState<
    Record<number, boolean>
  >({});
  const drawerContainerRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  const current = useMemo(() => {
    if (teams.length === 0) return null;
    if (activeTeamId) {
      const found = teams.find((x) => x.team.id === activeTeamId);
      if (found) return found;
    }
    return teams[0];
  }, [teams, activeTeamId]);

  const canPost = Boolean(current && current.team.status !== "disbanded");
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

  const statusBadge = (status: string) => {
    switch (status) {
      case "paused":
        return {
          label: t("team.statusPaused"),
          cls: "bg-amber-500/18 text-amber-200 border-amber-400/35",
        };
      case "completed":
        return {
          label: t("team.statusCompleted"),
          cls: "bg-sky-500/18 text-sky-200 border-sky-400/35",
        };
      case "disbanded":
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
          ? "46vw"
          : expanded
          ? "min(1180px, 92vw)"
          : "min(760px, 60vw)"
      }
      pinned={pinned}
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
              current.team.status !== "disbanded" &&
              !isTeamRunning(current) &&
              (current.team.status === "paused" ||
                current.members.some(
                  (m) => m.status === "stopped" || m.status === "error"
                )) && (
                <button
                  type="button"
                  onClick={() => void onResumeTeam(current.team.id)}
                  className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium text-emerald-200 bg-emerald-500/18 hover:bg-emerald-500/30 border border-emerald-400/30 transition-colors cursor-pointer"
                >
                  <Play className="w-3 h-3 fill-current" />
                  <span>{t("team.resume")}</span>
                </button>
              )}
            {current && current.team.status !== "disbanded" && (
              <ConfirmPopover
                title={t("team.disbandConfirmTitle")}
                description={t("team.disbandConfirmDesc")}
                okText={t("team.disband")}
                cancelText={t("common.actions.cancel")}
                onConfirm={() => onDisbandTeam(current.team.id)}
              >
                <button
                  type="button"
                  className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium text-rose-300 bg-rose-500/12 hover:bg-rose-500/22 border border-rose-500/25 transition-colors cursor-pointer"
                >
                  <Power className="w-3 h-3" />
                  <span>{t("team.disband")}</span>
                </button>
              </ConfirmPopover>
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
            <Users className="w-8 h-8 text-slate-600" />
            <p>{t("team.empty")}</p>
          </div>
        ) : (
          <>
            {/* Roster Strip */}
            <div className="px-4 py-2.5 border-b border-line-subtle bg-panel shrink-0 space-y-2">
              {current.team.goal && (
                <MarkdownBlock
                  content={current.team.goal}
                  density="quote"
                  tone="inherit"
                  className="text-[11.5px] text-slate-400 line-clamp-2"
                />
              )}
              <div className="flex items-center justify-between text-[11px] text-slate-500">
                <span>
                  {t("team.membersTitle")} ({current.members.length})
                </span>
                <span>{t("team.mentionHint")}</span>
              </div>
              <div className="space-y-1.5 max-h-52 overflow-y-auto pr-0.5">
                {current.members.map((m) => {
                  const isRunning =
                    m.status === "running" || m.status === "queued";
                  const isWaiting = m.status === "waiting_input";
                  const isError = m.status === "error";
                  const hasDiff =
                    m.diffFilesCount > 0 ||
                    m.diffAdditions > 0 ||
                    m.diffDeletions > 0;
                  const roleName = m.memberName || m.id.slice(0, 8);
                  return (
                    <div
                      key={m.id}
                      data-testid="team-member-row"
                      className="rounded-lg bg-tint-subtle border border-line px-2.5 py-1.5 text-[11.5px]"
                    >
                      <div className="flex items-center justify-between gap-2">
                        <div className="flex items-center gap-1.5 min-w-0 flex-wrap">
                          <span
                            className={`w-1.5 h-1.5 rounded-full shrink-0 ${
                              isRunning
                                ? "bg-sky-400 status-pulse"
                                : isWaiting
                                ? "bg-amber-400"
                                : isError
                                ? "bg-rose-400"
                                : m.status === "standby"
                                ? "bg-violet-400"
                                : m.status === "done"
                                ? "bg-emerald-400"
                                : "bg-slate-500"
                            }`}
                          />
                          <span className="font-mono text-indigo-200 font-medium shrink-0">
                            @{roleName}
                          </span>
                          <ProviderBadge provider={m.provider} />
                          <span
                            className={`text-[10.5px] shrink-0 ${
                              isWorkspaceTask(m)
                                ? "text-teal-300/90"
                                : "text-slate-400"
                            }`}
                          >
                            {formatTaskProjectLabel(
                              m,
                              t("common.generalWorkspace")
                            )}
                          </span>
                          <RunLocationBadge
                            task={m}
                            peerTasks={current.members}
                            compact
                            branchMaxWidthClass="max-w-[160px]"
                          />
                        </div>

                        <div className="flex items-center gap-1 shrink-0">
                          {hasDiff && (
                            <button
                              type="button"
                              onClick={() => onInspectTask(m.id, "diff")}
                              className="inline-flex items-center gap-0.5 px-1 py-0.2 rounded bg-indigo-500/18 hover:bg-indigo-500/30 text-[10px] font-mono text-indigo-200 cursor-pointer"
                            >
                              <FileDiff className="w-2.5 h-2.5" />+
                              {m.diffAdditions}
                            </button>
                          )}
                          <button
                            type="button"
                            onClick={() => insertMention(roleName)}
                            title={`@${roleName}`}
                            className="p-0.5 rounded text-slate-400 hover:text-indigo-200 hover:bg-tint-strong cursor-pointer"
                          >
                            <AtSign className="w-3 h-3" />
                          </button>
                          <button
                            type="button"
                            onClick={() =>
                              onInspectTask(
                                m.id,
                                isRunning ? "timeline" : "summary"
                              )
                            }
                            title={m.title}
                            className="p-0.5 rounded text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
                          >
                            <Eye className="w-3 h-3" />
                          </button>
                        </div>
                      </div>
                      {m.workdir && (
                        <div className="mt-0.5 pl-3 flex items-center min-w-0 text-[10.5px] text-slate-500">
                          <span
                            className="font-mono truncate"
                            title={m.workdir}
                          >
                            {formatCompactWorkdir(m.workdir)}
                          </span>
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            </div>

            {/* Message Board Stream */}
            <div className="relative flex-1 min-h-0 flex flex-col">
              <div
                ref={scrollContainerRef}
                onScroll={handleBoardScroll}
                className="flex-1 overflow-y-auto px-4 py-3 scroll-stable no-scroll-anchor"
              >
                <div ref={contentContainerRef} className="space-y-2.5">
                  <div className="flex items-center gap-1.5 text-[11px] text-slate-500">
                    <MessageSquare className="w-3 h-3" />
                    <span>
                      {t("team.boardTitle")} ({current.messages.length})
                    </span>
                  </div>

                  {current.messages.length === 0 ? (
                    <p className="text-[12px] text-slate-500 py-8 text-center">
                      {t("team.noMessages")}
                    </p>
                  ) : (
                    current.messages.map((msg) => {
                      const isSystem = msg.senderName === "system";
                      const isUser = msg.senderName === "user";
                      const isMaster = msg.senderName === "master";
                      const artOpen = Boolean(expandedArtifacts[msg.seq]);

                      return (
                        <div
                          key={msg.seq}
                          className={`rounded-xl px-3 py-2 border ${
                            isSystem
                              ? "bg-tint-subtle border-line-subtle text-slate-400"
                              : isUser
                              ? "bg-indigo-500/12 border-indigo-400/30"
                              : "bg-card-header border-line"
                          }`}
                        >
                          <div className="flex items-center justify-between gap-2 mb-1 text-[11px]">
                            <div className="flex items-center gap-1.5 flex-wrap">
                              <span className="font-mono text-[10px] text-slate-500">
                                #{msg.seq}
                              </span>
                              <span
                                className={`font-semibold ${
                                  isSystem
                                    ? "text-slate-400"
                                    : isUser
                                    ? "text-indigo-200"
                                    : isMaster
                                    ? "text-violet-300"
                                    : "text-emerald-300 font-mono"
                                }`}
                              >
                                {isSystem || isUser || isMaster
                                  ? msg.senderName
                                  : `@${msg.senderName}`}
                              </span>
                              {msg.mentions.length > 0 && (
                                <span className="text-[10.5px] text-slate-500">
                                  →{" "}
                                  {msg.mentions.map((m) => `@${m}`).join(" ")}
                                </span>
                              )}
                            </div>
                            <span className="text-[10.5px] text-slate-500 shrink-0">
                              {formatRelativeTime(msg.createdAt)}
                            </span>
                          </div>

                          <div className="text-[12.5px] text-slate-200 overflow-x-auto">
                            <MarkdownBlock content={msg.content} />
                          </div>
                          <AttachmentGallery attachments={msg.attachments} />

                          {msg.artifactSummary && (
                            <div className="mt-2">
                              <button
                                type="button"
                                onClick={() =>
                                  setExpandedArtifacts((prev) => ({
                                    ...prev,
                                    [msg.seq]: !prev[msg.seq],
                                  }))
                                }
                                className="inline-flex items-center gap-1 text-[11px] text-indigo-300 hover:text-indigo-200 cursor-pointer"
                              >
                                {artOpen ? (
                                  <ChevronDown className="w-3 h-3" />
                                ) : (
                                  <ChevronRight className="w-3 h-3" />
                                )}
                                <span>{t("team.artifactToggle")}</span>
                              </button>
                              {artOpen && (
                                <pre className="mt-1.5 rounded-lg bg-field border border-line-subtle p-2.5 text-[11px] font-mono text-slate-300 max-h-56 overflow-y-auto whitespace-pre-wrap break-all">
                                  {msg.artifactSummary}
                                </pre>
                              )}
                            </div>
                          )}
                        </div>
                      );
                    })
                  )}
                </div>
              </div>
              {showScrollToBottom && (
                <button
                  type="button"
                  onClick={() => scrollToBottom({ smooth: true })}
                  className="absolute bottom-3 right-5 z-10 inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] font-medium bg-elevated text-indigo-200 border border-indigo-400/35 shadow-lg hover:bg-indigo-600/80 hover:text-slate-100 transition-colors cursor-pointer"
                >
                  <ArrowDown className="w-3 h-3" />
                  {t("masterChat.latestMessages")}
                </button>
              )}
            </div>

            {/* Dynamic Continuation Strip & User Steering Input */}
            {current.team.status !== "disbanded" && (
              <div className="px-4 py-2.5 border-t border-line-subtle bg-card shrink-0 space-y-2">
                <ContinuationBanner
                  triggerId={`team:${current.team.id}`}
                  targetActive={current.team.status === "active"}
                />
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
