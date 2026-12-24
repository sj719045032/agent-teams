import React from "react";
import { Check, CheckCircle2, RefreshCw, Terminal, XCircle } from "lucide-react";
import type { ProviderBinaryStatus } from "../../types";
import { useI18n } from "../../i18n";
import {
  formatProviderShortName,
  getProviderCapabilityBadges,
  getProviderDescriptor,
  normalizeProviderId,
  resolveProviderStatuses,
} from "../../providers";

interface ProviderCardGridProps {
  providers: ProviderBinaryStatus[];
  selectedProvider: string;
  refreshing: boolean;
  onSelectProvider: (providerId: string) => void;
  onRefresh?: () => Promise<void>;
}

export const ProviderCardGrid: React.FC<ProviderCardGridProps> = React.memo(
  ({
    providers,
    selectedProvider,
    refreshing,
    onSelectProvider,
    onRefresh,
  }) => {
    const { t } = useI18n();
    const statuses = resolveProviderStatuses(providers);
    const activeId = normalizeProviderId(selectedProvider);

    return (
      <section className="space-y-2.5">
        <div className="flex items-center justify-between gap-2">
          <div>
            <div className="flex items-center gap-1.5 text-[13px] font-medium text-slate-100">
              <Terminal className="w-3.5 h-3.5 text-emerald-400" />
              <span>{t("settings.provider.sectionTitle")}</span>
            </div>
            <p className="text-[11px] text-slate-500 mt-0.5">
              {t("settings.provider.clickToSelect")}
            </p>
          </div>
          {onRefresh && (
            <button
              type="button"
              disabled={refreshing}
              onClick={onRefresh}
              className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11.5px] text-indigo-300 hover:bg-indigo-500/15 border border-white/[0.07] cursor-pointer disabled:opacity-40 transition-colors shrink-0"
            >
              <RefreshCw
                className={`w-3 h-3 ${refreshing ? "animate-spin" : ""}`}
              />
              {t("common.actions.refresh")}
            </button>
          )}
        </div>

        <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5">
          {statuses.map((p) => {
            const descriptor = getProviderDescriptor(p.providerId);
            const selected = activeId === descriptor.id;
            const compactVer = descriptor.formatVersion(p.version);
            const shortName = formatProviderShortName(
              p.displayName,
              p.providerId
            );
            const capabilityBadges = getProviderCapabilityBadges(
              p.capabilities
            );

            return (
              <button
                key={p.providerId}
                type="button"
                onClick={() => onSelectProvider(p.providerId)}
                className={`text-left p-3 rounded-xl border transition-all flex flex-col justify-between min-h-[118px] cursor-pointer ${
                  selected
                    ? descriptor.selectedCardClassName
                    : "bg-[#0a0d14] border-white/[0.07] hover:border-white/[0.16] hover:bg-white/[0.03]"
                }`}
              >
                <div className="space-y-1.5">
                  <div className="flex items-center justify-between gap-1.5">
                    <div className="flex items-center gap-1.5 min-w-0">
                      {p.installed ? (
                        <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
                      ) : (
                        <XCircle className="w-3.5 h-3.5 text-slate-500 shrink-0" />
                      )}
                      <span className="text-[12.5px] font-semibold text-slate-100 truncate">
                        {shortName}
                      </span>
                    </div>
                    {selected && (
                      <span
                        className={`inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded-md text-[10px] font-medium shrink-0 ${descriptor.selectedBadgeClassName}`}
                      >
                        <Check className="w-2.5 h-2.5" />
                        {t("settings.provider.defaultBadge")}
                      </span>
                    )}
                  </div>

                  <div className="flex items-center gap-1.5 min-w-0">
                    <span className="text-[10.5px] font-mono text-slate-400 shrink-0">
                      {p.providerId}
                    </span>
                    <span
                      title={p.version || undefined}
                      className={`text-[10px] px-1.5 py-0.2 rounded font-mono truncate ${
                        p.installed
                          ? "bg-emerald-500/12 text-emerald-300"
                          : "bg-white/[0.05] text-slate-500"
                      }`}
                    >
                      {p.installed
                        ? compactVer || t("settings.provider.statusReady")
                        : t("settings.provider.statusMissing")}
                    </span>
                  </div>

                  <p
                    className="text-[10px] font-mono text-slate-500 truncate"
                    title={p.resolvedPath || p.warning || undefined}
                  >
                    {p.resolvedPath || t("settings.provider.statusMissing")}
                  </p>
                </div>

                <div className="flex items-center gap-1 flex-nowrap overflow-hidden pt-2 mt-2 border-t border-white/[0.06]">
                  {capabilityBadges.map((cap) => (
                    <span
                      key={cap.key}
                      className={`text-[9px] px-1.5 py-0.5 rounded font-mono whitespace-nowrap ${cap.className}`}
                    >
                      {cap.label}
                    </span>
                  ))}
                </div>
              </button>
            );
          })}
        </div>
      </section>
    );
  }
);
