import React from "react";
import { ArrowDownRight } from "lucide-react";
import { useI18n } from "../../i18n";
import { TasksWidget } from "./TasksWidget";
import { ProjectsWidget } from "./ProjectsWidget";
import { SettingsWidget } from "./SettingsWidget";
import { DiffSummaryWidget } from "./DiffSummaryWidget";
import { ReposWidget } from "./ReposWidget";
import { GitLogWidget } from "./GitLogWidget";
import {
  getWidgetLifecycle,
  type NextActionChip,
  type ParsedMessageDirectives,
  type UiCardSpec,
  type WidgetLifecycle,
} from "./widgetDirectives";
import type { WidgetContext, WidgetRenderer } from "./widgetTypes";

export type {
  NextActionChip,
  ParsedMessageDirectives,
  UiCardSpec,
  WidgetContext,
  WidgetLifecycle,
  WidgetRenderer,
};

interface WidgetRegistration {
  component: WidgetRenderer;
  lifecycle: WidgetLifecycle;
  titleKey:
    | "widgets.tasks.title"
    | "widgets.projects.title"
    | "widgets.settings.title"
    | "widgets.diff.title"
    | "widgets.repos.title"
    | "widgets.gitLog.title";
}

/**
 * Declarative plugin registry for inline interactive chat widgets.
 * - `live-singleton` widgets (`tasks`, `projects`, `settings`) mount live ONLY on
 *   their newest message; older occurrences automatically render as a zero-subscription
 *   1-line static stub linking down to the latest live view.
 * - `snapshot` widgets (`diff`, `git_log`, `repos`) remain immutable point-in-time cards.
 */
const WIDGET_REGISTRY: Record<string, WidgetRegistration> = {
  tasks: {
    component: TasksWidget,
    lifecycle: getWidgetLifecycle("tasks"),
    titleKey: "widgets.tasks.title",
  },
  projects: {
    component: ProjectsWidget,
    lifecycle: getWidgetLifecycle("projects"),
    titleKey: "widgets.projects.title",
  },
  settings: {
    component: SettingsWidget,
    lifecycle: getWidgetLifecycle("settings"),
    titleKey: "widgets.settings.title",
  },
  diff: {
    component: DiffSummaryWidget,
    lifecycle: getWidgetLifecycle("diff"),
    titleKey: "widgets.diff.title",
  },
  repos: {
    component: ReposWidget,
    lifecycle: getWidgetLifecycle("repos"),
    titleKey: "widgets.repos.title",
  },
  git_log: {
    component: GitLogWidget,
    lifecycle: getWidgetLifecycle("git_log"),
    titleKey: "widgets.gitLog.title",
  },
};

const SupersededWidgetStub: React.FC<{
  title: string;
  targetMessageId: string;
  onJumpToMessage?: (msgId: string) => void;
}> = React.memo(({ title, targetMessageId, onJumpToMessage }) => {
  const { t } = useI18n();
  return (
    <div className="flex items-center justify-between gap-2 px-3 py-1.5 rounded-lg bg-white/[0.025] border border-white/[0.06] text-[11.5px] text-slate-400">
      <div className="flex items-center gap-2 min-w-0">
        <span className="w-1.5 h-1.5 rounded-full bg-slate-600 shrink-0" />
        <span className="font-medium text-slate-300 shrink-0">{title}</span>
        <span className="text-slate-500 truncate">
          · {t("widgets.common.supersededHint")}
        </span>
      </div>
      {onJumpToMessage && (
        <button
          type="button"
          onClick={() => onJumpToMessage(targetMessageId)}
          className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-indigo-300 hover:text-indigo-100 hover:bg-indigo-500/15 transition-colors cursor-pointer shrink-0"
        >
          <span>{t("widgets.common.jumpToLatest")}</span>
          <ArrowDownRight className="w-3 h-3" />
        </button>
      )}
    </div>
  );
});

export const WidgetList: React.FC<{
  cards: UiCardSpec[];
  ctx: WidgetContext;
  messageId?: string;
  latestSingletonOwners?: Record<string, string>;
  onJumpToMessage?: (msgId: string) => void;
}> = React.memo(
  ({ cards, ctx, messageId, latestSingletonOwners, onJumpToMessage }) => {
    const { t } = useI18n();
    if (cards.length === 0) return null;

    return (
      <div className="mt-2.5 space-y-2">
        {cards.map((card, idx) => {
          const reg = WIDGET_REGISTRY[card.type];
          if (!reg) return null;

          const latestOwnerId = latestSingletonOwners?.[card.type];
          if (
            reg.lifecycle === "live-singleton" &&
            messageId &&
            latestOwnerId &&
            latestOwnerId !== messageId
          ) {
            return (
              <SupersededWidgetStub
                key={`${card.type}-stub-${idx}`}
                title={t(reg.titleKey)}
                targetMessageId={latestOwnerId}
                onJumpToMessage={onJumpToMessage}
              />
            );
          }

          const Renderer = reg.component;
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
  }
);
