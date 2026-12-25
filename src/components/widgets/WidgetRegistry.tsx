import React, { useEffect, useMemo, useState } from "react";
import {
  Archive,
  AtSign,
  Bell,
  Check,
  Clock,
  Code2,
  Cpu,
  FileDiff,
  FolderGit2,
  FolderPlus,
  GitBranch,
  GitCommitHorizontal,
  Globe,
  History,
  ListChecks,
  Loader2,
  Search,
  SlidersHorizontal,
  Terminal,
  Trash2,
  X,
  Zap,
} from "lucide-react";
import type {
  AppSettings,
  DiffFile,
  GitCommitInfo,
  ModelInfo,
  Project,
  ProviderBinaryStatus,
  Task,
} from "../../types";
import { api } from "../../lib/api";
import { selectStandaloneTasks } from "../../store/appStore";
import { useI18n } from "../../i18n";
import { ConfirmPopover } from "../ConfirmPopover";
import { InlineTaskCard } from "../InlineTaskCard";
import { ModelEffortPicker } from "../ModelEffortPicker";
import type { ArtifactTab } from "../TaskArtifactDrawer";
import {
  KNOWN_PROVIDERS,
  getProviderDescriptor,
  normalizeProviderId,
  useProviderModels,
} from "../../providers";

export interface NextActionChip {
  label: string;
  prompt: string;
  send: boolean;
}

export interface UiCardSpec {
  type: string;
  [key: string]: unknown;
}

export interface ParsedMessageDirectives {
  cleanText: string;
  cards: UiCardSpec[];
  actions: NextActionChip[];
}

const SINGLETON_CARD_TYPES = new Set(["tasks", "projects", "settings", "repos"]);
const DIRECTIVE_PREFIXES = ["<ui_cards", "<next_actions"];

/**
 * Unified message directive parser:
 * - Extracts and strips both `<ui_cards>[...]</ui_cards>` and `<next_actions>[...]</next_actions>`
 * - Protects streaming output from flashing incomplete/partial tag prefixes (e.g. `<`, `<ui_`, `<next_`)
 */
export function parseMessageDirectives(raw: string): ParsedMessageDirectives {
  const cards: UiCardSpec[] = [];
  const seenSingleton = new Set<string>();

  const cardRe = /<ui_cards>\s*([\s\S]*?)\s*<\/ui_cards>/gi;
  let match: RegExpExecArray | null;
  while ((match = cardRe.exec(raw)) !== null) {
    try {
      const parsed = JSON.parse(match[1].trim());
      const items = Array.isArray(parsed) ? parsed : [parsed];
      for (const item of items) {
        if (
          item &&
          typeof item === "object" &&
          typeof (item as Record<string, unknown>).type === "string"
        ) {
          const cardType = ((item as Record<string, unknown>).type as string).trim();
          if (!cardType) continue;
          if (SINGLETON_CARD_TYPES.has(cardType)) {
            if (seenSingleton.has(cardType)) continue;
            seenSingleton.add(cardType);
          }
          cards.push({ ...(item as Record<string, unknown>), type: cardType });
        }
      }
    } catch {
      // Ignore malformed JSON blocks safely
    }
  }

  let actions: NextActionChip[] = [];
  const actionRe = /<next_actions>\s*([\s\S]*?)\s*<\/next_actions>/gi;
  while ((match = actionRe.exec(raw)) !== null) {
    try {
      const parsed = JSON.parse(match[1].trim());
      if (Array.isArray(parsed)) {
        actions = parsed
          .filter(
            (x) =>
              x &&
              typeof x.label === "string" &&
              typeof x.prompt === "string" &&
              x.label.trim() &&
              x.prompt.trim()
          )
          .slice(0, 3)
          .map((x) => ({
            label: x.label.trim().slice(0, 20),
            prompt: x.prompt.trim(),
            send: x.send !== false,
          }));
      }
    } catch {
      // Ignore malformed JSON blocks safely
    }
  }

  let cleanText = raw.replace(cardRe, "").replace(actionRe, "");

  // Hide incomplete unclosed `<ui_cards...` or `<next_actions...` during streaming
  const lower = cleanText.toLowerCase();
  let cutIdx = -1;
  for (const prefix of DIRECTIVE_PREFIXES) {
    const idx = lower.lastIndexOf(prefix);
    if (idx !== -1 && (cutIdx === -1 || idx < cutIdx)) {
      cutIdx = idx;
    }
  }
  if (cutIdx !== -1) {
    cleanText = cleanText.slice(0, cutIdx);
  } else {
    // Also guard partial tag prefix at very end (e.g. `<`, `<u`, `<ui_`, `<n`, `<next_`)
    const lastLt = cleanText.lastIndexOf("<");
    if (lastLt !== -1) {
      const tail = cleanText.slice(lastLt).toLowerCase();
      if (
        DIRECTIVE_PREFIXES.some(
          (p) => tail.length < p.length && p.startsWith(tail)
        )
      ) {
        cleanText = cleanText.slice(0, lastLt);
      }
    }
  }

  return {
    cleanText: cleanText.trimEnd(),
    cards,
    actions,
  };
}

export interface WidgetContext {
  tasks: Task[];
  projects: Project[];
  settings: AppSettings;
  models: ModelInfo[];
  providers?: ProviderBinaryStatus[];
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge: (taskId: string) => void;
  onArchiveTask: (taskId: string) => void;
  onArchiveAllDone: (doneTasks: Task[]) => void;
  onQuoteTaskToMaster: (task: Task) => void;
  onOpenProjectDiff: (
    projectId: string,
    scope?: string,
    commitRef?: string | null
  ) => void;
  onDeleteProject: (projectId: string) => void;
  onPromptMaster: (text: string, autoSend?: boolean) => void;
  onSaveSettings: (next: AppSettings) => Promise<void> | void;
  onRegisterRepo: (repo: { name: string; path: string }) => Promise<void>;
}

export type WidgetRenderer = React.FC<{
  card: UiCardSpec;
  ctx: WidgetContext;
}>;

/* ============================================================================
 * 1. Live Tasks Card (`tasks`)
 * ============================================================================ */
const TasksWidget: WidgetRenderer = ({ card, ctx }) => {
  const { t, locale } = useI18n();
  const initialFilter =
    typeof card.filter === "string" && card.filter.trim()
      ? card.filter.trim().toLowerCase()
      : "active";
  const [filter, setFilter] = useState<string>(initialFilter);

  const projectFilter =
    typeof card.project === "string" && card.project.trim()
      ? card.project.trim().toLowerCase()
      : null;

  const taskIds = Array.isArray(card.taskIds)
    ? card.taskIds.filter((x): x is string => typeof x === "string")
    : null;

  const filteredTasks = useMemo(() => {
    const rank = (s: string) =>
      s === "waiting_input"
        ? 0
        : s === "error"
        ? 1
        : s === "running" || s === "queued"
        ? 2
        : s === "stopped"
        ? 3
        : s === "done"
        ? 4
        : 5;

    const baseTasks =
      taskIds && taskIds.length > 0
        ? ctx.tasks
        : selectStandaloneTasks(ctx.tasks);

    return baseTasks
      .filter((t) => {
        if (taskIds && taskIds.length > 0 && !taskIds.includes(t.id)) {
          return false;
        }
        if (
          projectFilter &&
          t.projectId.toLowerCase() !== projectFilter &&
          t.projectName.toLowerCase() !== projectFilter
        ) {
          return false;
        }
        if (filter === "all") return true;
        if (filter === "active") return t.status !== "archived";
        if (filter === "running") {
          return t.status === "running" || t.status === "queued";
        }
        return t.status === filter;
      })
      .sort((a, b) => {
        const d = rank(a.status) - rank(b.status);
        return d !== 0 ? d : b.lastActivityAt - a.lastActivityAt;
      });
  }, [ctx.tasks, filter, projectFilter, taskIds]);

  const doneInView = useMemo(
    () => filteredTasks.filter((t) => t.status === "done"),
    [filteredTasks]
  );

  const filterPills = [
    { key: "active", label: t("common.status.active") },
    { key: "running", label: t("common.status.running") },
    { key: "done", label: t("common.status.done") },
    { key: "all", label: locale === "en-US" ? "All" : "全部" },
  ];

  return (
    <div className="rounded-xl border border-white/[0.08] bg-[#0e121d] overflow-hidden">
      <div className="px-3 py-2 border-b border-white/[0.06] bg-[#111625] flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-2 min-w-0">
          <ListChecks className="w-3.5 h-3.5 text-indigo-400 shrink-0" />
          <span className="text-[12px] font-medium text-slate-200">
            {t("widgets.tasks.title")}
            {projectFilter ? ` · ${String(card.project)}` : ""}
          </span>
          <span className="text-[10.5px] font-mono px-1.5 py-0.2 rounded bg-white/[0.06] text-slate-400">
            {filteredTasks.length}
          </span>
        </div>

        <div className="flex items-center gap-1.5">
          {!taskIds?.length && (
            <div className="inline-flex items-center p-0.5 rounded-lg bg-white/[0.03] border border-white/[0.06]">
              {filterPills.map((p) => (
                <button
                  key={p.key}
                  type="button"
                  onClick={() => setFilter(p.key)}
                  className={`px-2 py-0.5 rounded-md text-[10.5px] transition-colors cursor-pointer ${
                    filter === p.key
                      ? "bg-indigo-500/25 text-indigo-200 font-medium"
                      : "text-slate-400 hover:text-slate-200"
                  }`}
                >
                  {p.label}
                </button>
              ))}
            </div>
          )}

          {doneInView.length > 0 && (
            <button
              type="button"
              onClick={() => ctx.onArchiveAllDone(doneInView)}
              className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-slate-300 hover:text-white bg-white/[0.05] hover:bg-white/[0.1] border border-white/[0.08] cursor-pointer"
            >
              <Archive className="w-3 h-3" />
              {t("widgets.tasks.archiveAllDone")} ({doneInView.length})
            </button>
          )}
        </div>
      </div>

      <div className="p-2 space-y-1.5">
        {filteredTasks.length === 0 ? (
          <div className="py-5 text-center text-[12px] text-slate-500">
            {t("widgets.tasks.empty")}
          </div>
        ) : (
          filteredTasks.map((t) => (
            <InlineTaskCard
              key={t.id}
              task={t}
              onInspectTask={ctx.onInspectTask}
              onStopTask={ctx.onStopTask}
              onResumeTask={ctx.onResumeTask}
              onQuickApprove={ctx.onQuickApprove}
              onQuickMerge={ctx.onQuickMerge}
              onArchiveTask={ctx.onArchiveTask}
              onQuoteTaskToMaster={ctx.onQuoteTaskToMaster}
            />
          ))
        )}
      </div>
    </div>
  );
};

/* ============================================================================
 * 2. Live Projects Card (`projects`)
 * ============================================================================ */
const ProjectsWidget: WidgetRenderer = ({ ctx }) => {
  const { t } = useI18n();
  const activeCountMap = useMemo(() => {
    const m = new Map<string, number>();
    for (const t of ctx.tasks) {
      if (t.status === "running" || t.status === "waiting_input") {
        m.set(t.projectId, (m.get(t.projectId) ?? 0) + 1);
      }
    }
    return m;
  }, [ctx.tasks]);

  return (
    <div className="rounded-xl border border-white/[0.08] bg-[#0e121d] overflow-hidden">
      <div className="px-3 py-2 border-b border-white/[0.06] bg-[#111625] flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <FolderGit2 className="w-3.5 h-3.5 text-indigo-400" />
          <span className="text-[12px] font-medium text-slate-200">
            {t("widgets.projects.title")}
          </span>
          <span className="text-[10.5px] font-mono px-1.5 py-0.2 rounded bg-white/[0.06] text-slate-400">
            {ctx.projects.length}
          </span>
        </div>
        <button
          type="button"
          onClick={() =>
            ctx.onPromptMaster(t("composer.slash.add.template"), false)
          }
          className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-indigo-300 hover:text-indigo-100 bg-indigo-500/12 hover:bg-indigo-500/22 border border-indigo-400/25 cursor-pointer"
        >
          <FolderPlus className="w-3 h-3" />
          {t("topBar.projects.scanRepos")}
        </button>
      </div>

      <div className="p-2 space-y-1.5">
        {ctx.projects.length === 0 ? (
          <div className="py-5 text-center text-[12px] text-slate-500">
            {t("widgets.projects.empty")}
          </div>
        ) : (
          ctx.projects.map((p) => {
            const active = activeCountMap.get(p.id) ?? 0;
            return (
              <div
                key={p.id}
                className="rounded-lg px-3 py-2 bg-white/[0.025] hover:bg-white/[0.045] border border-white/[0.06] transition-colors flex items-center justify-between gap-2.5 flex-wrap"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2">
                    <span className="text-[12.5px] font-medium text-slate-100 truncate">
                      {p.name}
                    </span>
                    {active > 0 && (
                      <span className="text-[10px] px-1.5 py-0.2 rounded bg-sky-500/18 text-sky-300 shrink-0">
                        {t("topBar.projects.activeCount", { count: active })}
                      </span>
                    )}
                    {p.description && (
                      <span className="text-[11px] text-slate-400 truncate hidden sm:inline">
                        {p.description}
                      </span>
                    )}
                  </div>
                  <p
                    className="text-[11px] font-mono text-slate-500 truncate mt-0.5"
                    title={p.path}
                  >
                    {p.path}
                  </p>
                </div>

                <div className="flex items-center gap-1 shrink-0">
                  <button
                    type="button"
                    onClick={() => ctx.onOpenProjectDiff(p.id, "auto")}
                    className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] font-medium text-indigo-200 bg-indigo-500/18 hover:bg-indigo-500/30 border border-indigo-400/25 cursor-pointer"
                  >
                    <FileDiff className="w-3 h-3" />
                    {t("widgets.projects.viewDiff")}
                  </button>
                  <button
                    type="button"
                    onClick={() => void api.openInIde(p.path)}
                    title={t("topBar.projects.openIde")}
                    className="inline-flex items-center gap-1 px-1.5 py-1 rounded-md text-[11px] text-slate-300 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                  >
                    <Code2 className="w-3 h-3" />
                    <span className="hidden sm:inline">
                      {t("widgets.projects.openIde")}
                    </span>
                  </button>
                  <button
                    type="button"
                    onClick={() => void api.openInTerminal(p.path)}
                    title={t("topBar.projects.openTerminal")}
                    className="inline-flex items-center gap-1 px-1.5 py-1 rounded-md text-[11px] text-slate-300 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                  >
                    <Terminal className="w-3 h-3" />
                    <span className="hidden sm:inline">
                      {t("widgets.projects.openTerminal")}
                    </span>
                  </button>
                  <button
                    type="button"
                    onClick={() => ctx.onPromptMaster(`@${p.name} `, false)}
                    title={t("widgets.projects.dispatch")}
                    className="inline-flex items-center gap-0.5 px-1.5 py-1 rounded-md text-[11px] text-emerald-300 hover:text-emerald-100 bg-emerald-500/10 hover:bg-emerald-500/20 border border-emerald-400/20 cursor-pointer"
                  >
                    <AtSign className="w-3 h-3" />
                    {t("widgets.projects.dispatch")}
                  </button>
                  <ConfirmPopover
                    title={t("common.confirm.removeProjectTitle", {
                      name: p.name,
                    })}
                    description={t("common.confirm.removeProjectDesc")}
                    okText={t("common.actions.remove")}
                    cancelText={t("common.actions.cancel")}
                    danger
                    onConfirm={() => ctx.onDeleteProject(p.id)}
                  >
                    <button
                      type="button"
                      title={t("topBar.projects.removeProject")}
                      className="p-1 rounded-md text-slate-500 hover:text-rose-300 hover:bg-rose-500/15 cursor-pointer"
                    >
                      <Trash2 className="w-3.5 h-3.5" />
                    </button>
                  </ConfirmPopover>
                </div>
              </div>
            );
          })
        )}
      </div>
    </div>
  );
};

/* ============================================================================
 * 3. Live Interactive Settings Card (`settings`)
 * ============================================================================ */
const MODE_OPTIONS = [
  { value: "turbo", label: "Turbo" },
  { value: "auto", label: "Auto" },
  { value: "accept-edits", label: "Accept-Edits" },
  { value: "plan", label: "Plan" },
];

const SettingsWidget: WidgetRenderer = ({ ctx }) => {
  const { t, locale, setLocale, locales } = useI18n();
  const [ideDraft, setIdeDraft] = useState(ctx.settings.ideCommand);
  const [timeoutDraft, setTimeoutDraft] = useState(
    String(ctx.settings.stallTimeoutMinutes)
  );
  const [savingField, setSavingField] = useState<string | null>(null);

  const activeWorkerProvider = normalizeProviderId(
    ctx.settings.defaultWorkerProvider
  );
  const { models: workerModels } = useProviderModels(
    activeWorkerProvider,
    ctx.models
  );

  useEffect(() => {
    setIdeDraft(ctx.settings.ideCommand);
  }, [ctx.settings.ideCommand]);

  useEffect(() => {
    setTimeoutDraft(String(ctx.settings.stallTimeoutMinutes));
  }, [ctx.settings.stallTimeoutMinutes]);

  const patchSettings = async (
    field: string,
    patch: Partial<AppSettings>
  ) => {
    setSavingField(field);
    try {
      await ctx.onSaveSettings({ ...ctx.settings, ...patch });
    } finally {
      setSavingField(null);
    }
  };

  const providers = ctx.providers ?? [];
  const providerIds =
    providers.length > 0
      ? providers.map((p) => p.providerId)
      : [...KNOWN_PROVIDERS];

  return (
    <div className="rounded-xl border border-white/[0.08] bg-[#0e121d] overflow-hidden">
      <div className="px-3 py-2 border-b border-white/[0.06] bg-[#111625] flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <SlidersHorizontal className="w-3.5 h-3.5 text-sky-400" />
          <span className="text-[12px] font-medium text-slate-200">
            {t("widgets.settings.title")} ({t("widgets.common.liveSync")})
          </span>
        </div>
        {savingField && (
          <span className="inline-flex items-center gap-1 text-[11px] text-indigo-300">
            <Loader2 className="w-3 h-3 animate-spin" />
            {t("common.actions.saving")}
          </span>
        )}
      </div>

      <div className="p-3 space-y-3 text-[12px]">
        {/* Language instant switcher */}
        <div className="flex items-center justify-between gap-3 flex-wrap">
          <div className="flex items-center gap-1.5 text-slate-300">
            <Globe className="w-3.5 h-3.5 text-sky-400" />
            <span>{t("widgets.settings.language")}</span>
          </div>
          <div className="inline-flex items-center p-0.5 rounded-lg bg-[#090c14] border border-white/[0.08]">
            {locales.map((opt) => {
              const active = locale === opt.value;
              return (
                <button
                  key={opt.value}
                  type="button"
                  onClick={() => setLocale(opt.value)}
                  className={`px-2.5 py-1 rounded-md text-[11px] font-medium transition-colors cursor-pointer ${
                    active
                      ? "bg-indigo-500/25 text-indigo-100 border border-indigo-400/35"
                      : "text-slate-400 hover:text-slate-200 border border-transparent"
                  }`}
                >
                  {opt.nativeLabel}
                </button>
              );
            })}
          </div>
        </div>

        {/* Master CLI Provider + Default Worker CLI Provider */}
        <div className="space-y-2">
          <div className="flex items-center justify-between gap-3 flex-wrap">
            <div className="flex items-center gap-1.5 text-slate-300">
              <Terminal className="w-3.5 h-3.5 text-indigo-400" />
              <span>{t("settings.provider.masterProvider")}</span>
            </div>
            <div className="inline-flex items-center p-0.5 rounded-lg bg-[#090c14] border border-white/[0.08]">
              {providerIds.map((pid) => {
                const active =
                  normalizeProviderId(ctx.settings.masterProvider) === pid;
                const status = providers.find((p) => p.providerId === pid);
                return (
                  <button
                    key={pid}
                    type="button"
                    disabled={savingField !== null}
                    onClick={() =>
                      void patchSettings("masterProvider", {
                        masterProvider: pid,
                        masterModel: active ? ctx.settings.masterModel : "",
                      })
                    }
                    className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[11px] font-medium transition-colors cursor-pointer ${
                      active
                        ? "bg-indigo-500/22 text-indigo-100 border border-indigo-400/35"
                        : "text-slate-400 hover:text-slate-200 border border-transparent"
                    }`}
                  >
                    {status && (
                      <span
                        className={`w-1.5 h-1.5 rounded-full ${
                          status.installed ? "bg-emerald-400" : "bg-slate-600"
                        }`}
                      />
                    )}
                    <span>{pid}</span>
                  </button>
                );
              })}
            </div>
          </div>

          <div className="flex items-center justify-between gap-3 flex-wrap">
            <div className="flex items-center gap-1.5 text-slate-300">
              <Terminal className="w-3.5 h-3.5 text-emerald-400" />
              <span>{t("settings.provider.workerProvider")}</span>
            </div>
            <div className="inline-flex items-center p-0.5 rounded-lg bg-[#090c14] border border-white/[0.08]">
              {providerIds.map((pid) => {
                const active =
                  (ctx.settings.defaultWorkerProvider || "agy") === pid;
                const status = providers.find((p) => p.providerId === pid);
                return (
                  <button
                    key={pid}
                    type="button"
                    disabled={savingField !== null}
                    onClick={() =>
                      void patchSettings("provider", {
                        defaultWorkerProvider: pid,
                        workerModel: active ? ctx.settings.workerModel : "",
                      })
                    }
                    className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[11px] font-medium transition-colors cursor-pointer ${
                      active
                        ? "bg-emerald-500/20 text-emerald-100 border border-emerald-400/35"
                        : "text-slate-400 hover:text-slate-200 border border-transparent"
                    }`}
                  >
                    {status && (
                      <span
                        className={`w-1.5 h-1.5 rounded-full ${
                          status.installed ? "bg-emerald-400" : "bg-slate-600"
                        }`}
                      />
                    )}
                    <span>{pid}</span>
                  </button>
                );
              })}
            </div>
          </div>

          {providers.length > 0 && (
            <div className="flex items-center gap-1.5 flex-wrap">
              {providers.map((p) => (
                <span
                  key={p.providerId}
                  title={p.resolvedPath || p.warning || p.displayName}
                  className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[10.5px] border ${
                    p.installed
                      ? "bg-emerald-500/[0.08] text-emerald-200 border-emerald-400/25"
                      : "bg-white/[0.02] text-slate-500 border-white/[0.06]"
                  }`}
                >
                  <span
                    className={`w-1.5 h-1.5 rounded-full ${
                      p.installed ? "bg-emerald-400" : "bg-slate-600"
                    }`}
                  />
                  <span className="font-mono">{p.providerId}</span>
                  {p.version && (
                    <span className="text-[9.5px] text-slate-400 max-w-[110px] truncate">
                      {getProviderDescriptor(p.providerId).formatVersion(
                        p.version
                      )}
                    </span>
                  )}
                  {p.capabilities.supportsAcp && (
                    <span className="text-[9px] px-1 rounded bg-indigo-500/20 text-indigo-300 font-mono">
                      ACP
                    </span>
                  )}
                  {p.capabilities.supportsMcp && (
                    <span className="text-[9px] px-1 rounded bg-sky-500/20 text-sky-300 font-mono">
                      MCP
                    </span>
                  )}
                </span>
              ))}
            </div>
          )}
        </div>

        {/* Permission mode segmented buttons */}
        <div className="flex items-center justify-between gap-3 flex-wrap">
          <div className="flex items-center gap-1.5 text-slate-300">
            <Zap className="w-3.5 h-3.5 text-amber-400" />
            <span>{t("widgets.settings.workerMode")}</span>
          </div>
          <div className="inline-flex items-center p-0.5 rounded-lg bg-[#090c14] border border-white/[0.08]">
            {MODE_OPTIONS.map((opt) => {
              const active = ctx.settings.defaultWorkerMode === opt.value;
              return (
                <button
                  key={opt.value}
                  type="button"
                  disabled={savingField !== null}
                  onClick={() =>
                    void patchSettings("mode", { defaultWorkerMode: opt.value })
                  }
                  className={`px-2.5 py-1 rounded-md text-[11px] font-medium transition-colors cursor-pointer ${
                    active
                      ? "bg-amber-500/25 text-amber-100 border border-amber-400/35"
                      : "text-slate-400 hover:text-slate-200 border border-transparent"
                  }`}
                >
                  {opt.label}
                </button>
              );
            })}
          </div>
        </div>

        {/* Worker Model + IDE Command */}
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
          <div className="space-y-1">
            <label className="flex items-center gap-1.5 text-[11.5px] text-slate-400">
              <Cpu className="w-3.5 h-3.5 text-emerald-400" />
              {t("widgets.settings.workerModel")} ({activeWorkerProvider})
            </label>
            <ModelEffortPicker
              providerId={activeWorkerProvider}
              models={workerModels}
              value={ctx.settings.workerModel}
              disabled={savingField !== null}
              onChange={(val) =>
                void patchSettings("workerModel", {
                  workerModel: val,
                })
              }
              defaultModelLabel={t("settings.models.workerDefault")}
            />
          </div>

          <div className="space-y-1">
            <label className="flex items-center gap-1.5 text-[11.5px] text-slate-400">
              <Code2 className="w-3.5 h-3.5 text-sky-400" />
              {t("widgets.settings.ideCommand")}
            </label>
            <div className="flex items-center gap-1.5">
              <input
                type="text"
                value={ideDraft}
                onChange={(e) => setIdeDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && ideDraft.trim()) {
                    void patchSettings("ide", { ideCommand: ideDraft.trim() });
                  }
                }}
                onBlur={() => {
                  if (
                    ideDraft.trim() &&
                    ideDraft.trim() !== ctx.settings.ideCommand
                  ) {
                    void patchSettings("ide", { ideCommand: ideDraft.trim() });
                  }
                }}
                placeholder={t("settings.ide.placeholder")}
                className="flex-1 min-w-0 bg-[#090c14] text-slate-100 text-[12px] font-mono px-2.5 py-1.5 rounded-lg border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
              />
            </div>
          </div>
        </div>

        {/* Notifications + Stall Timeout */}
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5 pt-0.5">
          <button
            type="button"
            disabled={savingField !== null}
            onClick={() =>
              void patchSettings("notif", {
                notificationsEnabled: !ctx.settings.notificationsEnabled,
              })
            }
            className="flex items-center justify-between px-2.5 py-1.5 rounded-lg bg-white/[0.03] hover:bg-white/[0.06] border border-white/[0.07] transition-colors cursor-pointer"
          >
            <span className="flex items-center gap-1.5 text-[11.5px] text-slate-300">
              <Bell className="w-3.5 h-3.5 text-indigo-400" />
              {t("widgets.settings.notifications")}
            </span>
            <span
              className={`px-2 py-0.5 rounded-full text-[10.5px] font-medium ${
                ctx.settings.notificationsEnabled
                  ? "bg-emerald-500/20 text-emerald-300"
                  : "bg-white/[0.06] text-slate-400"
              }`}
            >
              {ctx.settings.notificationsEnabled
                ? t("widgets.settings.enabled")
                : t("widgets.settings.disabled")}
            </span>
          </button>

          <div className="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg bg-white/[0.03] border border-white/[0.07]">
            <span className="flex items-center gap-1.5 text-[11.5px] text-slate-300 shrink-0">
              <Clock className="w-3.5 h-3.5 text-amber-400" />
              {t("widgets.settings.stallTimeout")}
            </span>
            <div className="flex items-center gap-1">
              <input
                type="number"
                min={1}
                max={120}
                value={timeoutDraft}
                onChange={(e) => setTimeoutDraft(e.target.value)}
                onBlur={() => {
                  const parsed = Math.max(
                    1,
                    Math.min(120, Number(timeoutDraft) || 8)
                  );
                  setTimeoutDraft(String(parsed));
                  if (parsed !== ctx.settings.stallTimeoutMinutes) {
                    void patchSettings("timeout", {
                      stallTimeoutMinutes: parsed,
                    });
                  }
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    (e.target as HTMLInputElement).blur();
                  }
                }}
                className="w-14 bg-[#090c14] text-slate-100 text-[12px] font-mono text-center px-1.5 py-0.5 rounded border border-white/[0.1] focus:outline-none focus:border-indigo-500/60"
              />
              <span className="text-[11px] text-slate-500">
                {locale === "en-US" ? "min" : "分钟"}
              </span>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};

/* ============================================================================
 * 4. Diff Summary Card (`diff`)
 * ============================================================================ */
const DiffSummaryWidget: WidgetRenderer = ({ card, ctx }) => {
  const { t } = useI18n();
  const projectId =
    typeof card.projectId === "string" ? card.projectId : undefined;
  const projectName =
    typeof card.projectName === "string"
      ? card.projectName
      : t("widgets.diff.title");
  const taskId = typeof card.taskId === "string" ? card.taskId : undefined;
  const taskTitle =
    typeof card.taskTitle === "string" ? card.taskTitle : undefined;
  const scope = typeof card.scope === "string" ? card.scope : "auto";
  const commitRef =
    typeof card.commitRef === "string" ? card.commitRef : null;
  const commitSubject =
    typeof card.commitSubject === "string" ? card.commitSubject : null;
  const branch = typeof card.branch === "string" ? card.branch : "";
  const filesCount =
    typeof card.filesCount === "number" ? card.filesCount : 0;
  const additions =
    typeof card.additions === "number" ? card.additions : 0;
  const deletions =
    typeof card.deletions === "number" ? card.deletions : 0;
  const files = Array.isArray(card.files) ? (card.files as DiffFile[]) : [];

  const resolvedProjectId =
    projectId ||
    ctx.projects.find(
      (p) => p.name.toLowerCase() === projectName.toLowerCase()
    )?.id;

  const scopeLabel =
    scope === "working"
      ? t("diffDrawer.workspaceChanges")
      : scope === "last_commit"
      ? `${t("diffDrawer.latestCommitHead")}${commitRef ? ` ${commitRef}` : ""}`
      : commitRef
      ? t("diffDrawer.commitLabel", { hash: commitRef })
      : t("diffDrawer.title");

  const handleOpenDualDiff = () => {
    if (taskId && scope === "working" && !commitRef) {
      ctx.onInspectTask(taskId, "diff");
      return;
    }
    if (resolvedProjectId) {
      ctx.onOpenProjectDiff(resolvedProjectId, scope, commitRef);
      return;
    }
    if (taskId) {
      ctx.onInspectTask(taskId, "diff");
    }
  };

  return (
    <div className="rounded-xl border border-indigo-400/25 bg-[#0f1320] overflow-hidden">
      <div className="px-3 py-2 border-b border-white/[0.06] bg-indigo-500/[0.07] flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-2 min-w-0 flex-wrap">
          <FileDiff className="w-3.5 h-3.5 text-indigo-400 shrink-0" />
          <span className="text-[12px] font-semibold text-white truncate">
            {projectName}
            {taskTitle ? ` · ${taskTitle}` : ""}
          </span>
          {branch && (
            <span className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded bg-violet-500/18 text-violet-300 text-[10.5px] font-mono">
              <GitBranch className="w-2.5 h-2.5" />
              {branch}
            </span>
          )}
          <span className="px-1.5 py-0.2 rounded bg-white/[0.07] text-slate-300 text-[10.5px]">
            {scopeLabel}
          </span>
        </div>

        <div className="flex items-center gap-2 shrink-0">
          <span className="text-[11px] font-mono tabular-nums text-slate-400">
            {t("widgets.diff.subtitle", {
              files: filesCount,
              additions,
              deletions,
            })}
          </span>
          {(resolvedProjectId || taskId) && (
            <button
              type="button"
              onClick={handleOpenDualDiff}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 transition-colors cursor-pointer"
            >
              <FileDiff className="w-3 h-3" />
              {t("widgets.diff.openFullDiff")}
            </button>
          )}
        </div>
      </div>

      <div className="p-2.5 space-y-1.5">
        {commitSubject && (
          <p className="text-[11.5px] text-slate-300 px-1 truncate" title={commitSubject}>
            {commitSubject}
          </p>
        )}

        {files.length === 0 ? (
          <p className="text-[11.5px] text-slate-500 px-1 py-1">
            {t("widgets.diff.noChanges")}
          </p>
        ) : (
          <div className="space-y-1">
            {files.slice(0, 6).map((f) => (
              <div
                key={f.path}
                onClick={handleOpenDualDiff}
                className="flex items-center justify-between gap-2 px-2 py-1 rounded-md bg-white/[0.02] hover:bg-white/[0.06] text-[11.5px] font-mono cursor-pointer transition-colors"
              >
                <div className="flex items-center gap-1.5 min-w-0">
                  <span
                    className={`text-[9.5px] font-bold px-1 rounded shrink-0 ${
                      f.status === "A"
                        ? "bg-emerald-500/20 text-emerald-300"
                        : f.status === "D"
                        ? "bg-rose-500/20 text-rose-300"
                        : "bg-amber-500/20 text-amber-300"
                    }`}
                  >
                    {f.status}
                  </span>
                  <span className="text-slate-300 truncate">{f.path}</span>
                </div>
                <span className="text-[10.5px] tabular-nums shrink-0">
                  <span className="text-emerald-400">+{f.additions}</span>{" "}
                  <span className="text-rose-400">-{f.deletions}</span>
                </span>
              </div>
            ))}
            {filesCount > 6 && (
              <p className="text-[11px] text-slate-500 px-2 pt-0.5">
                {t("widgets.diff.moreFiles", { count: filesCount - 6 })}
              </p>
            )}
          </div>
        )}
      </div>
    </div>
  );
};

/* ============================================================================
 * 5. Local Scanned Repos Card (`repos`)
 * ============================================================================ */
interface ScannedRepoItem {
  name: string;
  path: string;
  branch?: string;
  already_registered?: boolean;
  alreadyRegistered?: boolean;
}

const ReposWidget: WidgetRenderer = ({ card, ctx }) => {
  const { t } = useI18n();
  const [addingPath, setAddingPath] = useState<string | null>(null);
  const [filterQuery, setFilterQuery] = useState("");
  const root = typeof card.root === "string" ? card.root : "~";
  const repos = useMemo(
    () =>
      Array.isArray(card.repos)
        ? (card.repos as ScannedRepoItem[]).filter(
            (r) => r && typeof r.path === "string"
          )
        : [],
    [card.repos]
  );

  const trimmedQuery = filterQuery.trim().toLowerCase();
  const filteredRepos = useMemo(() => {
    if (!trimmedQuery) return repos;
    return repos.filter(
      (r) =>
        (r.name || "").toLowerCase().includes(trimmedQuery) ||
        r.path.toLowerCase().includes(trimmedQuery) ||
        (r.branch || "").toLowerCase().includes(trimmedQuery)
    );
  }, [repos, trimmedQuery]);

  const registeredByPath = useMemo(() => {
    const map = new Map<string, Project>();
    for (const p of ctx.projects) {
      map.set(p.path.replace(/\/+$/, ""), p);
    }
    return map;
  }, [ctx.projects]);

  const handleRegister = async (repo: ScannedRepoItem) => {
    setAddingPath(repo.path);
    try {
      await ctx.onRegisterRepo({
        name: repo.name || repo.path.split("/").pop() || "project",
        path: repo.path,
      });
    } finally {
      setAddingPath(null);
    }
  };

  return (
    <div className="rounded-xl border border-white/[0.08] bg-[#0e121d] overflow-hidden">
      <div className="px-3 py-2 border-b border-white/[0.06] bg-[#111625] flex items-center justify-between gap-2">
        <div className="flex items-center gap-2 min-w-0">
          <FolderPlus className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
          <span className="text-[12px] font-medium text-slate-200 shrink-0">
            {t("widgets.repos.title")}
          </span>
          <span
            className="text-[10.5px] font-mono text-slate-500 truncate"
            title={root}
          >
            {root}
          </span>
        </div>
        <span className="text-[10.5px] font-mono px-1.5 py-0.2 rounded bg-white/[0.06] text-slate-400 shrink-0">
          {trimmedQuery
            ? `${filteredRepos.length} / ${repos.length}`
            : t("widgets.common.itemsCount", { count: repos.length })}
        </span>
      </div>

      {repos.length > 6 && (
        <div className="px-2.5 py-1.5 border-b border-white/[0.05] bg-[#0c101b]">
          <div className="relative flex items-center">
            <Search className="w-3.5 h-3.5 text-slate-500 absolute left-2.5 pointer-events-none" />
            <input
              type="text"
              value={filterQuery}
              onChange={(e) => setFilterQuery(e.target.value)}
              placeholder={t("widgets.repos.filterPlaceholder")}
              className="w-full pl-7 pr-7 py-1 text-[11.5px] rounded-md bg-white/[0.04] border border-white/[0.07] text-slate-200 placeholder:text-slate-500 focus:outline-none focus:border-indigo-400/50 transition-colors"
            />
            {filterQuery && (
              <button
                type="button"
                onClick={() => setFilterQuery("")}
                className="absolute right-2 p-0.5 rounded text-slate-500 hover:text-slate-300 cursor-pointer"
                aria-label="Clear filter"
              >
                <X className="w-3 h-3" />
              </button>
            )}
          </div>
        </div>
      )}

      <div className="p-2 space-y-1 max-h-[300px] overflow-y-auto">
        {repos.length === 0 ? (
          <div className="py-5 text-center text-[12px] text-slate-500">
            {t("widgets.repos.empty")}
          </div>
        ) : filteredRepos.length === 0 ? (
          <div className="py-5 text-center text-[12px] text-slate-500">
            {t("widgets.repos.filterEmpty")}
          </div>
        ) : (
          filteredRepos.map((r) => {
            const normPath = r.path.replace(/\/+$/, "");
            const existingProj = registeredByPath.get(normPath);
            const isRegistered = Boolean(existingProj);
            const isAdding = addingPath === r.path;
            return (
              <div
                key={r.path}
                className="flex items-center justify-between gap-2.5 px-2.5 py-1.5 rounded-lg bg-white/[0.02] hover:bg-white/[0.045] border border-white/[0.05] transition-colors"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2">
                    <span className="text-[12.5px] font-medium text-slate-100 truncate">
                      {r.name}
                    </span>
                    {r.branch && (
                      <span className="inline-flex items-center gap-0.5 text-[10px] font-mono text-violet-300/90 px-1.5 py-0.2 rounded bg-violet-500/12 shrink-0">
                        <GitBranch className="w-2.5 h-2.5" />
                        {r.branch}
                      </span>
                    )}
                  </div>
                  <p
                    className="text-[10.5px] font-mono text-slate-500 truncate mt-0.5"
                    title={r.path}
                  >
                    {r.path}
                  </p>
                </div>

                <div className="flex items-center gap-1.5 shrink-0">
                  {isRegistered ? (
                    <>
                      <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-emerald-300 bg-emerald-500/12 border border-emerald-400/25">
                        <Check className="w-3 h-3" />
                        {t("widgets.repos.connected")}
                      </span>
                      {existingProj && (
                        <button
                          type="button"
                          onClick={() =>
                            ctx.onOpenProjectDiff(existingProj.id, "auto")
                          }
                          className="p-1 rounded-md text-slate-400 hover:text-indigo-200 hover:bg-white/[0.08] cursor-pointer"
                          title={t("topBar.projects.viewDiff")}
                        >
                          <FileDiff className="w-3.5 h-3.5" />
                        </button>
                      )}
                    </>
                  ) : (
                    <button
                      type="button"
                      disabled={isAdding}
                      onClick={() => void handleRegister(r)}
                      className="inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-[11px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 disabled:opacity-50 cursor-pointer transition-colors"
                    >
                      {isAdding ? (
                        <Loader2 className="w-3 h-3 animate-spin" />
                      ) : (
                        <FolderPlus className="w-3 h-3" />
                      )}
                      {t("widgets.repos.connectBtn")}
                    </button>
                  )}
                </div>
              </div>
            );
          })
        )}
      </div>
    </div>
  );
};

/* ============================================================================
 * 6. Git Log Card (`git_log`)
 * ============================================================================ */
const GitLogWidget: WidgetRenderer = ({ card, ctx }) => {
  const { t, locale } = useI18n();
  const projectId =
    typeof card.projectId === "string" ? card.projectId : "";
  const projectName =
    typeof card.projectName === "string"
      ? card.projectName
      : t("widgets.gitLog.title");
  const branch = typeof card.branch === "string" ? card.branch : "";
  const dirtyFilesCount =
    typeof card.dirtyFilesCount === "number" ? card.dirtyFilesCount : 0;
  const commits = Array.isArray(card.commits)
    ? (card.commits as GitCommitInfo[])
    : [];

  const resolvedProjectId =
    projectId ||
    ctx.projects.find(
      (p) => p.name.toLowerCase() === projectName.toLowerCase()
    )?.id ||
    "";

  return (
    <div className="rounded-xl border border-white/[0.08] bg-[#0e121d] overflow-hidden">
      <div className="px-3 py-2 border-b border-white/[0.06] bg-[#111625] flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-2 min-w-0">
          <History className="w-3.5 h-3.5 text-violet-400 shrink-0" />
          <span className="text-[12px] font-medium text-slate-200 truncate">
            {t("widgets.gitLog.subtitle", {
              project: projectName,
              count: commits.length,
            })}
          </span>
          {branch && (
            <span className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded bg-violet-500/18 text-violet-300 text-[10.5px] font-mono">
              <GitBranch className="w-2.5 h-2.5" />
              {branch}
            </span>
          )}
        </div>

        <div className="flex items-center gap-1.5 shrink-0">
          {dirtyFilesCount > 0 ? (
            <button
              type="button"
              onClick={() => {
                if (resolvedProjectId) {
                  ctx.onOpenProjectDiff(resolvedProjectId, "working");
                }
              }}
              className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-amber-200 bg-amber-500/18 hover:bg-amber-500/28 border border-amber-400/30 cursor-pointer"
            >
              <FileDiff className="w-3 h-3" />
              {locale === "en-US"
                ? `${dirtyFilesCount} uncommitted`
                : `${dirtyFilesCount} 处未提交改动`}
            </button>
          ) : (
            <span className="text-[11px] text-emerald-400/80">
              {locale === "en-US" ? "Clean workspace" : "工作区干净"}
            </span>
          )}
        </div>
      </div>

      <div className="p-2 space-y-1">
        {commits.length === 0 ? (
          <p className="py-4 text-center text-[12px] text-slate-500">
            {t("widgets.gitLog.empty")}
          </p>
        ) : (
          commits.map((c) => (
            <button
              key={c.hash}
              type="button"
              onClick={() => {
                if (resolvedProjectId) {
                  ctx.onOpenProjectDiff(resolvedProjectId, "commit", c.hash);
                }
              }}
              className="w-full text-left flex items-center justify-between gap-2.5 px-2.5 py-1.5 rounded-lg bg-white/[0.02] hover:bg-indigo-500/15 border border-transparent hover:border-indigo-400/30 transition-colors cursor-pointer group"
            >
              <div className="flex items-center gap-2 min-w-0 flex-1">
                <GitCommitHorizontal className="w-3.5 h-3.5 text-slate-500 group-hover:text-indigo-300 shrink-0" />
                <span className="font-mono text-[11px] text-indigo-300 shrink-0">
                  {c.shortHash}
                </span>
                <span className="text-[12px] text-slate-200 truncate">
                  {c.subject}
                </span>
              </div>
              <div className="flex items-center gap-2 text-[10.5px] text-slate-500 shrink-0">
                <span className="hidden sm:inline max-w-[90px] truncate">
                  {c.author}
                </span>
                <span className="tabular-nums">{c.relativeTime}</span>
                <span className="text-indigo-300 opacity-0 group-hover:opacity-100 transition-opacity font-medium">
                  {t("widgets.gitLog.viewCommitDiff")} →
                </span>
              </div>
            </button>
          ))
        )}
      </div>
    </div>
  );
};

/* ============================================================================
 * Extensible WidgetRegistry + <WidgetList />
 * ============================================================================ */
export const widgetRegistry: Record<string, WidgetRenderer> = {
  tasks: TasksWidget,
  projects: ProjectsWidget,
  settings: SettingsWidget,
  diff: DiffSummaryWidget,
  repos: ReposWidget,
  git_log: GitLogWidget,
};

export function registerWidget(type: string, renderer: WidgetRenderer) {
  widgetRegistry[type] = renderer;
}

export const WidgetList: React.FC<{
  cards: UiCardSpec[];
  ctx: WidgetContext;
}> = React.memo(({ cards, ctx }) => {
  if (cards.length === 0) return null;

  return (
    <div className="mt-2.5 space-y-2">
      {cards.map((card, idx) => {
        const Renderer = widgetRegistry[card.type];
        if (!Renderer) return null;
        return (
          <Renderer
            key={`${card.type}-${String(card.projectId ?? card.taskId ?? idx)}-${idx}`}
            card={card}
            ctx={ctx}
          />
        );
      })}
    </div>
  );
});
