import type { SystemReportTone } from "../masterMessageTemplates";

export type SystemToneIconKind =
  | "error"
  | "attention"
  | "team"
  | "done"
  | "info";

export interface SystemReportToneStyle {
  avatar: string;
  label: string;
  border: string;
  icon: SystemToneIconKind;
}

export const SYSTEM_REPORT_TONE_STYLES: Record<
  SystemReportTone,
  SystemReportToneStyle
> = {
  error: {
    avatar: "bg-rose-500/18 border-rose-400/35 text-rose-300",
    label: "text-rose-300",
    border: "border-line-subtle border-l-2 border-l-rose-400/75 bg-elevated",
    icon: "error",
  },
  attention: {
    avatar: "bg-amber-500/18 border-amber-400/35 text-amber-300",
    label: "text-amber-300",
    border: "border-line-subtle border-l-2 border-l-amber-400/75 bg-elevated",
    icon: "attention",
  },
  team: {
    avatar: "bg-violet-500/18 border-violet-400/35 text-violet-300",
    label: "text-violet-300",
    border: "border-line-subtle border-l-2 border-l-violet-400/70 bg-card-header",
    icon: "team",
  },
  done: {
    avatar: "bg-emerald-500/18 border-emerald-400/35 text-emerald-300",
    label: "text-emerald-300",
    border: "border-line-subtle border-l-2 border-l-emerald-400/70 bg-card",
    icon: "done",
  },
  info: {
    avatar: "bg-emerald-500/18 border-emerald-400/30 text-emerald-300",
    label: "text-emerald-300",
    border: "border-line-subtle border-l-2 border-l-emerald-400/65 bg-card",
    icon: "info",
  },
};
