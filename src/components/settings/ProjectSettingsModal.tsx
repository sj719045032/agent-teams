import React, { useEffect } from "react";
import { FolderGit2, X } from "lucide-react";
import type { AutonomyLevel, Project, ProjectRunbook } from "../../types";
import { useI18n } from "../../i18n";
import { ProjectAutonomySection } from "./ProjectAutonomySection";

export interface ProjectSettingsModalProps {
  project: Project;
  globalAutonomyLevel?: AutonomyLevel;
  initialRunbooks?: ProjectRunbook[];
  onClose: () => void;
}

/**
 * Dedicated per-project configuration modal opened from the Connected Projects
 * popover. Reuses `ProjectAutonomySection` as the single source of truth so
 * verification gates, delivery policy, autonomy override, and runbooks have
 * a single Save button scoped cleanly to this project.
 */
export const ProjectSettingsModal: React.FC<ProjectSettingsModalProps> = ({
  project,
  globalAutonomyLevel = "milestone",
  initialRunbooks,
  onClose,
}) => {
  const { t } = useI18n();

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <div
      data-testid="project-settings-modal"
      role="dialog"
      aria-modal="true"
      aria-label={`${project.name} · ${t("autonomy.project.sectionTitle")}`}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 backdrop-blur-sm p-4"
      onClick={onClose}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="w-[94vw] max-w-[600px] max-h-[84vh] rounded-2xl bg-card border border-line shadow-[0_24px_70px_rgba(0,0,0,0.7)] overflow-hidden flex flex-col"
      >
        {/* Header */}
        <div className="px-5 py-4 border-b border-line-subtle flex items-start justify-between gap-4 shrink-0 bg-card-header">
          <div className="min-w-0">
            <div className="flex items-center gap-2 flex-wrap">
              <FolderGit2 className="w-4 h-4 text-emerald-400 shrink-0" />
              <h3 className="text-[14.5px] font-semibold text-slate-100 truncate">
                {project.name}
              </h3>
              <span className="px-2 py-0.5 rounded-md bg-tint border border-line text-[11px] font-medium text-slate-300 shrink-0">
                {t("autonomy.project.sectionTitle")}
              </span>
            </div>
            <p
              className="text-[11.5px] font-mono text-slate-400 mt-1 truncate"
              title={project.path}
            >
              {project.path}
            </p>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label={t("common.actions.close")}
            title={t("common.actions.close")}
            className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer shrink-0 transition-colors"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        {/* Body */}
        <div className="flex-1 overflow-y-auto p-5">
          <ProjectAutonomySection
            project={project}
            globalAutonomyLevel={globalAutonomyLevel}
            density="full"
            initialRunbooks={initialRunbooks}
            onSaved={() => onClose()}
          />
        </div>
      </div>
    </div>
  );
};
