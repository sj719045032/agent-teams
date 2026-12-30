import React, { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Zap } from "lucide-react";
import type { Project } from "../types";
import { useI18n } from "../i18n";
import { buildProjectQuickDispatches } from "../utils/cardQuickActions";
import type { ComposerPrefill } from "./composer/mentionHelpers";
import { SkillIcon } from "./composer/SkillIcon";

interface ProjectQuickDispatchMenuProps {
  project: Project;
  onDispatch: (prefill: ComposerPrefill) => void;
  /** Optional hook called right before applying a preset (e.g. close parent popover). */
  onAfterSelect?: () => void;
  compact?: boolean;
}

/**
 * Shared 1-click project template launcher used by both `ProjectsWidget`
 * and `TopBarProjectsPopover` (Single Source of Truth — AGENTS.md §1.9).
 */
export const ProjectQuickDispatchMenu: React.FC<
  ProjectQuickDispatchMenuProps
> = ({ project, onDispatch, onAfterSelect, compact = false }) => {
  const { t, locale } = useI18n();
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ top: number; left: number } | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  const presets = useMemo(
    () => buildProjectQuickDispatches(project, locale),
    [project, locale]
  );

  useEffect(() => {
    if (!open) return;
    const onMouseDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (
        menuRef.current?.contains(target) ||
        triggerRef.current?.contains(target)
      ) {
        return;
      }
      setOpen(false);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
      }
    };
    window.addEventListener("mousedown", onMouseDown, true);
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("mousedown", onMouseDown, true);
      document.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open]);

  const handleToggle = (e: React.MouseEvent<HTMLButtonElement>) => {
    e.stopPropagation();
    if (open) {
      setOpen(false);
      return;
    }
    const rect = e.currentTarget.getBoundingClientRect();
    const width = 236;
    const left = Math.max(
      10,
      Math.min(rect.right - width, window.innerWidth - width - 10)
    );
    const spaceBelow = window.innerHeight - rect.bottom;
    const top =
      spaceBelow < 170 && rect.top > 170 ? rect.top - 166 : rect.bottom + 6;
    setPos({ top: Math.max(10, top), left });
    setOpen(true);
  };

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        data-testid={`project-quick-dispatch-${project.id}`}
        onClick={handleToggle}
        aria-expanded={open}
        title={t("topBar.projects.quickDispatchTitle")}
        className={`inline-flex items-center gap-0.5 rounded-md text-[11px] font-medium transition-colors cursor-pointer ${
          compact ? "px-1.5 py-0.5" : "px-2 py-1"
        } ${
          open
            ? "text-indigo-100 bg-indigo-500/25 border border-indigo-400/40"
            : "text-indigo-300 hover:text-indigo-100 bg-indigo-500/10 hover:bg-indigo-500/20 border border-indigo-400/20"
        }`}
      >
        <Zap className="w-3 h-3 shrink-0" />
        {!compact && <span>{t("topBar.projects.quickDispatch")}</span>}
      </button>

      {open &&
        pos &&
        createPortal(
          <div
            ref={menuRef}
            data-confirm-popover="true"
            data-testid={`project-quick-dispatch-menu-${project.id}`}
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => e.stopPropagation()}
            style={{ position: "fixed", top: pos.top, left: pos.left, width: 236 }}
            className="z-[9999] rounded-xl bg-elevated border border-line-strong shadow-[0_14px_38px_rgba(0,0,0,0.75)] p-1.5 space-y-0.5"
          >
            <div className="px-2 py-1 text-[10.5px] font-medium text-slate-400 truncate border-b border-line-subtle mb-1">
              @{project.name} · {t("topBar.projects.quickDispatch")}
            </div>
            {presets.map((preset) => (
              <button
                key={preset.id}
                type="button"
                onClick={() => {
                  setOpen(false);
                  onAfterSelect?.();
                  onDispatch(preset.prefill);
                }}
                className="w-full flex items-start gap-2 px-2 py-1.5 rounded-lg text-left hover:bg-indigo-500/18 transition-colors cursor-pointer"
              >
                <SkillIcon icon={preset.icon} className="w-3.5 h-3.5 mt-0.5" />
                <div className="min-w-0">
                  <div className="text-[12px] font-medium text-slate-100 leading-tight">
                    {preset.label}
                  </div>
                  <div className="text-[10.5px] text-slate-400 leading-snug mt-0.5">
                    {preset.description}
                  </div>
                </div>
              </button>
            ))}
          </div>,
          document.body
        )}
    </>
  );
};
