import React, { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown, Search } from "lucide-react";

export interface DarkSelectOption {
  value: string;
  label: string;
}

interface DarkSelectProps {
  value: string;
  options: DarkSelectOption[];
  onChange: (value: string) => void;
  disabled?: boolean;
  searchable?: boolean;
  allowCustom?: boolean;
  customOptionLabel?: (query: string) => string;
  searchPlaceholder?: string;
  prefix?: React.ReactNode;
  variant?: "filled" | "borderless";
  className?: string;
  dropdownWidth?: number;
  placement?: "bottom" | "top";
}

export const DarkSelect: React.FC<DarkSelectProps> = React.memo(
  ({
    value,
    options,
    onChange,
    disabled = false,
    searchable = false,
    allowCustom = false,
    customOptionLabel,
    searchPlaceholder = "搜索...",
    prefix,
    variant = "filled",
    className = "",
    dropdownWidth = 220,
    placement = "bottom",
  }) => {
    const [open, setOpen] = useState(false);
    const [query, setQuery] = useState("");
    const [pos, setPos] = useState<{
      top?: number;
      bottom?: number;
      left: number;
      minWidth: number;
    } | null>(null);

    const triggerRef = useRef<HTMLButtonElement>(null);
    const menuRef = useRef<HTMLDivElement>(null);
    const searchRef = useRef<HTMLInputElement>(null);

    const selectedLabel = useMemo(() => {
      return options.find((o) => o.value === value)?.label ?? value;
    }, [options, value]);

    const filtered = useMemo(() => {
      const q = query.trim().toLowerCase();
      if (!q) return options;
      return options.filter(
        (o) =>
          o.label.toLowerCase().includes(q) || o.value.toLowerCase().includes(q)
      );
    }, [options, query]);

    const computePos = () => {
      const btn = triggerRef.current;
      if (!btn) return;
      const rect = btn.getBoundingClientRect();
      const width = Math.max(rect.width, dropdownWidth);
      const left = Math.max(8, Math.min(rect.left, window.innerWidth - width - 8));
      const spaceBelow = window.innerHeight - rect.bottom;
      const openUp =
        placement === "top" || (placement === "bottom" && spaceBelow < 220 && rect.top > spaceBelow);

      if (openUp) {
        setPos({
          bottom: window.innerHeight - rect.top + 6,
          left,
          minWidth: width,
        });
      } else {
        setPos({
          top: rect.bottom + 6,
          left,
          minWidth: width,
        });
      }
    };

    const toggleOpen = () => {
      if (disabled) return;
      if (!open) {
        computePos();
        setQuery("");
        setOpen(true);
      } else {
        setOpen(false);
      }
    };

    useEffect(() => {
      if (!open) return;
      if (searchable) {
        requestAnimationFrame(() => searchRef.current?.focus());
      }
      const onDown = (e: MouseEvent) => {
        const target = e.target as Node;
        if (
          triggerRef.current?.contains(target) ||
          menuRef.current?.contains(target)
        ) {
          return;
        }
        setOpen(false);
      };
      const onKey = (e: KeyboardEvent) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          setOpen(false);
        }
      };
      const onResize = () => setOpen(false);
      window.addEventListener("mousedown", onDown, true);
      window.addEventListener("keydown", onKey, true);
      window.addEventListener("resize", onResize);
      return () => {
        window.removeEventListener("mousedown", onDown, true);
        window.removeEventListener("keydown", onKey, true);
        window.removeEventListener("resize", onResize);
      };
    }, [open, searchable]);

    return (
      <>
        <button
          ref={triggerRef}
          type="button"
          disabled={disabled}
          onClick={toggleOpen}
          className={`inline-flex items-center justify-between gap-1.5 h-7 px-2 rounded-lg text-[12px] text-slate-200 transition-colors cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed ${
            variant === "filled"
              ? "bg-white/[0.05] hover:bg-white/[0.09] border border-white/[0.08]"
              : "bg-transparent hover:bg-white/[0.06] border border-transparent"
          } ${open ? "border-indigo-400/50 text-white" : ""} ${className}`}
        >
          <span className="flex items-center gap-1.5 min-w-0 truncate">
            {prefix && <span className="shrink-0 flex items-center">{prefix}</span>}
            <span className="truncate">{selectedLabel}</span>
          </span>
          <ChevronDown
            className={`w-3.5 h-3.5 text-slate-400 shrink-0 transition-transform ${
              open ? "rotate-180 text-indigo-300" : ""
            }`}
          />
        </button>

        {open &&
          pos &&
          createPortal(
            <div
              ref={menuRef}
              data-dark-select-menu="true"
              style={{
                position: "fixed",
                top: pos.top,
                bottom: pos.bottom,
                left: pos.left,
                minWidth: pos.minWidth,
                maxWidth: Math.min(320, window.innerWidth - 16),
              }}
              className="z-[9999] rounded-xl bg-[#151a28] border border-white/[0.12] shadow-[0_14px_38px_rgba(0,0,0,0.72)] overflow-hidden text-slate-200"
            >
              {searchable && (
                <div className="p-1.5 border-b border-white/[0.07]">
                  <div className="relative flex items-center">
                    <Search className="w-3 h-3 text-slate-500 absolute left-2 pointer-events-none" />
                    <input
                      ref={searchRef}
                      type="text"
                      value={query}
                      onChange={(e) => setQuery(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" && allowCustom) {
                          const trimmed = query.trim();
                          if (trimmed) {
                            e.preventDefault();
                            onChange(trimmed);
                            setOpen(false);
                          }
                        }
                      }}
                      placeholder={searchPlaceholder}
                      className="w-full bg-[#0d111b] text-[12px] text-slate-100 placeholder:text-slate-500 pl-6 pr-2 py-1 rounded-lg border border-white/[0.08] focus:outline-none focus:border-indigo-400/55"
                    />
                  </div>
                </div>
              )}

              <div className="max-h-60 overflow-y-auto p-1 space-y-0.5">
                {filtered.length === 0 && !(allowCustom && query.trim()) ? (
                  <div className="px-2.5 py-3 text-center text-[11.5px] text-slate-500">
                    无匹配项
                  </div>
                ) : (
                  <>
                    {filtered.map((opt) => {
                      const isSelected = opt.value === value;
                      return (
                        <button
                          key={opt.value}
                          type="button"
                          onClick={() => {
                            onChange(opt.value);
                            setOpen(false);
                          }}
                          className={`w-full flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg text-left text-[12px] transition-colors cursor-pointer ${
                            isSelected
                              ? "bg-indigo-500/22 text-indigo-100 font-medium"
                              : "text-slate-200 hover:bg-white/[0.07] hover:text-white"
                          }`}
                        >
                          <span className="truncate">{opt.label}</span>
                          {isSelected && (
                            <Check className="w-3.5 h-3.5 text-indigo-400 shrink-0" />
                          )}
                        </button>
                      );
                    })}
                    {allowCustom &&
                      query.trim() &&
                      !options.some((o) => o.value === query.trim()) && (
                        <button
                          type="button"
                          onClick={() => {
                            onChange(query.trim());
                            setOpen(false);
                          }}
                          className="w-full flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg text-left text-[12px] text-emerald-200 bg-emerald-500/10 hover:bg-emerald-500/20 border border-emerald-400/25 transition-colors cursor-pointer"
                        >
                          <span className="truncate font-mono">
                            {customOptionLabel
                              ? customOptionLabel(query.trim())
                              : `使用自定义：${query.trim()}`}
                          </span>
                        </button>
                      )}
                  </>
                )}
              </div>
            </div>,
            document.body
          )}
      </>
    );
  }
);
