import React from "react";
import { FolderGit2, ListTodo, Users, X } from "lucide-react";
import { useI18n } from "../../i18n";
import {
  mentionKey,
  type ComposerMention,
  type MentionEntityKind,
} from "./mentionHelpers";

export const MENTION_VISUAL_CONFIG: Record<
  MentionEntityKind,
  {
    icon: React.ComponentType<{ className?: string }>;
    composerPill: string;
    composerIcon: string;
    composerSub: string;
    composerRemove: string;
    bubblePill: string;
    bubbleIcon: string;
    bubbleSub: string;
    paletteIcon: string;
    paletteBadge: string;
  }
> = {
  project: {
    icon: FolderGit2,
    composerPill: "bg-sky-500/[0.12] border-sky-400/30 text-sky-100",
    composerIcon: "text-sky-300",
    composerSub: "text-sky-200/70",
    composerRemove: "text-sky-200/75 hover:text-slate-100 hover:bg-sky-400/20",
    bubblePill: "bg-sky-950/38 border-sky-300/40 text-sky-50",
    bubbleIcon: "text-sky-300",
    bubbleSub: "text-sky-200/75",
    paletteIcon: "text-sky-400",
    paletteBadge: "bg-sky-500/[0.12] text-sky-300 border-sky-400/25",
  },
  team: {
    icon: Users,
    composerPill: "bg-violet-500/[0.14] border-violet-400/35 text-violet-100",
    composerIcon: "text-violet-300",
    composerSub: "text-violet-200/70",
    composerRemove:
      "text-violet-200/75 hover:text-slate-100 hover:bg-violet-400/20",
    bubblePill: "bg-violet-950/42 border-violet-300/45 text-violet-50",
    bubbleIcon: "text-violet-200",
    bubbleSub: "text-violet-200/75",
    paletteIcon: "text-violet-400",
    paletteBadge: "bg-violet-500/[0.14] text-violet-300 border-violet-400/25",
  },
  task: {
    icon: ListTodo,
    composerPill: "bg-teal-500/[0.12] border-teal-400/30 text-teal-100",
    composerIcon: "text-teal-300",
    composerSub: "text-teal-200/70",
    composerRemove: "text-teal-200/75 hover:text-slate-100 hover:bg-teal-400/20",
    bubblePill: "bg-teal-950/38 border-teal-300/40 text-teal-50",
    bubbleIcon: "text-teal-300",
    bubbleSub: "text-teal-200/75",
    paletteIcon: "text-teal-400",
    paletteBadge: "bg-teal-500/[0.12] text-teal-300 border-teal-400/25",
  },
};

export interface MentionChipProps {
  mention: ComposerMention;
  surface: "composer" | "bubble";
  onRemove?: (key: string) => void;
  onClick?: (mention: ComposerMention) => void;
}

/**
 * Single source of truth for structured `@` reference chips across
 * `MasterComposer` (input bar) and `MasterMessageRow` (user chat bubble).
 */
export const MentionChip: React.FC<MentionChipProps> = React.memo(
  ({ mention, surface, onRemove, onClick }) => {
    const { t } = useI18n();
    const visual = MENTION_VISUAL_CONFIG[mention.kind];
    const Icon = visual.icon;
    const key = mentionKey(mention);

    const kindLabel =
      mention.kind === "project"
        ? t("composer.badgeProject")
        : mention.kind === "team"
        ? t("composer.badgeTeam")
        : t("composer.badgeTask");

    const tooltip = mention.subtitle
      ? `${kindLabel} · ${mention.label} (${mention.subtitle})`
      : `${kindLabel} · ${mention.label}`;

    const pillTone =
      surface === "composer" ? visual.composerPill : visual.bubblePill;
    const iconTone =
      surface === "composer" ? visual.composerIcon : visual.bubbleIcon;
    const subTone =
      surface === "composer" ? visual.composerSub : visual.bubbleSub;

    const padding =
      surface === "composer" && onRemove ? "pl-2 pr-1 py-0.5" : "px-2 py-0.5";

    const inner = (
      <>
        <Icon className={`w-3 h-3 shrink-0 ${iconTone}`} />
        <span className="font-medium truncate max-w-[180px]">
          {mention.label}
        </span>
        {mention.subtitle && (
          <span className={`text-[10.5px] truncate max-w-[96px] ${subTone}`}>
            · {mention.subtitle}
          </span>
        )}
      </>
    );

    if (surface === "bubble" && onClick) {
      return (
        <button
          type="button"
          onClick={() => onClick(mention)}
          title={tooltip}
          className={`inline-flex items-center gap-1.5 ${padding} rounded-lg border text-[11.5px] leading-tight max-w-full hover:brightness-115 transition-all cursor-pointer ${pillTone}`}
        >
          {inner}
        </button>
      );
    }

    return (
      <span
        title={tooltip}
        className={`inline-flex items-center gap-1.5 ${padding} rounded-lg border text-[11.5px] leading-tight max-w-full ${pillTone}`}
      >
        {inner}
        {surface === "composer" && onRemove && (
          <button
            type="button"
            onClick={() => onRemove(key)}
            title={t("composer.removeMentionTitle")}
            aria-label={t("composer.removeMentionTitle")}
            className={`ml-0.5 p-0.5 rounded transition-colors cursor-pointer ${visual.composerRemove}`}
          >
            <X className="w-3 h-3" />
          </button>
        )}
      </span>
    );
  }
);

interface MentionChipBarProps {
  mentions: ComposerMention[];
  surface: "composer" | "bubble";
  onRemove?: (key: string) => void;
  onClick?: (mention: ComposerMention) => void;
  className?: string;
}

export const MentionChipBar: React.FC<MentionChipBarProps> = React.memo(
  ({ mentions, surface, onRemove, onClick, className = "" }) => {
    if (mentions.length === 0) return null;
    return (
      <div className={`flex items-center gap-1.5 flex-wrap ${className}`}>
        {mentions.map((mention) => (
          <MentionChip
            key={mentionKey(mention)}
            mention={mention}
            surface={surface}
            onRemove={onRemove}
            onClick={onClick}
          />
        ))}
      </div>
    );
  }
);
