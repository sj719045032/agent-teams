import React from "react";
import { ArrowDownRight } from "lucide-react";
import { useI18n } from "../../i18n";
import { TasksWidget } from "./TasksWidget";
import { ProjectsWidget } from "./ProjectsWidget";
import { ReposWidget } from "./ReposWidget";
import { SessionsWidget } from "./SessionsWidget";
import { WorkflowWidget } from "./WorkflowWidget";
import { BacklogWidget } from "./BacklogWidget";
import { WidgetPersistKeyProvider } from "./CollapsibleWidgetShell";
import {
  canonicalWidgetType,
  getWidgetCardLifecycle,
  getWidgetLifecycle,
  type NextActionChip,
  type UiCardSpec,
  type WidgetLifecycle,
} from "./widgetDirectives";
import type { WidgetContext, WidgetRenderer } from "./widgetTypes";

export type {
  NextActionChip,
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
    | "widgets.repos.title"
    | "widgets.sessions.title"
    | "widgets.workflow.title"
    | "widgets.backlog.title";
}

/**
 * Declarative plugin registry for inline interactive chat widgets.
 * - `live-singleton` widgets (`tasks`, `projects`) mount live ONLY on
 *   their newest message; older occurrences automatically render as a zero-subscription
 *   1-line static stub linking down to the latest live view.
 * - `snapshot` widgets (`repos`) remain immutable point-in-time cards.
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
  repos: {
    component: ReposWidget,
    lifecycle: getWidgetLifecycle("repos"),
    titleKey: "widgets.repos.title",
  },
  sessions: {
    component: SessionsWidget,
    lifecycle: getWidgetLifecycle("sessions"),
    titleKey: "widgets.sessions.title",
  },
  workflows: {
    component: WorkflowWidget,
    lifecycle: getWidgetLifecycle("workflows"),
    titleKey: "widgets.workflow.title",
  },
  workflow: {
    component: WorkflowWidget,
    lifecycle: getWidgetLifecycle("workflow"),
    titleKey: "widgets.workflow.title",
  },
  backlog: {
    component: BacklogWidget,
    lifecycle: getWidgetLifecycle("backlog"),
    titleKey: "widgets.backlog.title",
  },
};

const SupersededWidgetStub: React.FC<{
  title: string;
  targetMessageId: string;
  onJumpToMessage?: (msgId: string) => void;
}> = React.memo(({ title, targetMessageId, onJumpToMessage }) => {
  const { t } = useI18n();
  return (
    <div className="flex items-center justify-between gap-2 px-3 py-1.5 rounded-lg bg-tint-subtle border border-line-subtle text-[11.5px] text-slate-400">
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
          const canonicalType = canonicalWidgetType(card.type);
          const reg = WIDGET_REGISTRY[canonicalType];
          if (!reg) return null;

          const cardLifecycle = getWidgetCardLifecycle(card);
          const latestOwnerId =
            latestSingletonOwners?.[canonicalType] ??
            latestSingletonOwners?.[card.type];
          if (
            cardLifecycle === "live-singleton" &&
            messageId &&
            latestOwnerId &&
            latestOwnerId !== messageId
          ) {
            return (
              <SupersededWidgetStub
                key={`${canonicalType}-stub-${idx}`}
                title={t(reg.titleKey)}
                targetMessageId={latestOwnerId}
                onJumpToMessage={onJumpToMessage}
              />
            );
          }

          const Renderer = reg.component;
          const persistKey = messageId
            ? `${messageId}:${canonicalType}:${idx}`
            : undefined;
          return (
            <WidgetPersistKeyProvider
              key={`${canonicalType}-${String(card.projectId ?? card.taskId ?? idx)}-${idx}`}
              persistKey={persistKey}
            >
              <Renderer card={card} ctx={ctx} />
            </WidgetPersistKeyProvider>
          );
        })}
      </div>
    );
  }
);
