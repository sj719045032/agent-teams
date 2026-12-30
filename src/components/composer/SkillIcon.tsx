import React from "react";
import {
  Compass,
  FileDiff,
  FolderPlus,
  GitCommitHorizontal,
  GitMerge,
  HelpCircle,
  ListChecks,
  Rocket,
  SearchCode,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Trash2,
  Users,
  Wrench,
  Zap,
} from "lucide-react";

interface SkillIconProps {
  icon: string;
  className?: string;
}

const ICON_MAP: Record<
  string,
  { component: React.ComponentType<{ className?: string }>; color: string }
> = {
  users: { component: Users, color: "text-emerald-400" },
  zap: { component: Zap, color: "text-violet-400" },
  "shield-check": { component: ShieldCheck, color: "text-cyan-400" },
  wrench: { component: Wrench, color: "text-amber-400" },
  compass: { component: Compass, color: "text-sky-400" },
  "file-diff": { component: FileDiff, color: "text-indigo-300" },
  "git-commit": { component: GitCommitHorizontal, color: "text-indigo-400" },
  "search-code": { component: SearchCode, color: "text-violet-300" },
  "git-merge": { component: GitMerge, color: "text-emerald-300" },
  trash: { component: Trash2, color: "text-slate-400" },
  "list-checks": { component: ListChecks, color: "text-emerald-400" },
  rocket: { component: Rocket, color: "text-amber-300" },
  "folder-plus": { component: FolderPlus, color: "text-indigo-400" },
  sliders: { component: SlidersHorizontal, color: "text-sky-300" },
  "help-circle": { component: HelpCircle, color: "text-cyan-400" },
};

export const SkillIcon: React.FC<SkillIconProps> = ({
  icon,
  className = "w-3.5 h-3.5",
}) => {
  const entry = ICON_MAP[icon];
  const Comp = entry?.component ?? Sparkles;
  const color = entry?.color ?? "text-indigo-300";
  return <Comp className={`${className} ${color} shrink-0`} />;
};
