import React from "react";
import { TasksWidget } from "./TasksWidget";
import { ProjectsWidget } from "./ProjectsWidget";
import { SettingsWidget } from "./SettingsWidget";
import { DiffSummaryWidget } from "./DiffSummaryWidget";
import { ReposWidget } from "./ReposWidget";
import { GitLogWidget } from "./GitLogWidget";
import type {
  NextActionChip,
  ParsedMessageDirectives,
  UiCardSpec,
} from "./widgetDirectives";
import type { WidgetContext, WidgetRenderer } from "./widgetTypes";

export type {
  NextActionChip,
  ParsedMessageDirectives,
  UiCardSpec,
  WidgetContext,
  WidgetRenderer,
};

/**
 * Declarative plugin registry for inline interactive chat widgets.
 * To add a new card type: create `src/components/widgets/<Name>Widget.tsx`
 * and register a single line below — zero modifications to existing widgets.
 */
const WIDGET_REGISTRY: Record<string, WidgetRenderer> = {
  tasks: TasksWidget,
  projects: ProjectsWidget,
  settings: SettingsWidget,
  diff: DiffSummaryWidget,
  repos: ReposWidget,
  git_log: GitLogWidget,
};

export const WidgetList: React.FC<{
  cards: UiCardSpec[];
  ctx: WidgetContext;
}> = React.memo(({ cards, ctx }) => {
  if (cards.length === 0) return null;

  return (
    <div className="mt-2.5 space-y-2">
      {cards.map((card, idx) => {
        const Renderer = WIDGET_REGISTRY[card.type];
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
