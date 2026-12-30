import React, { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Loader2, MoreHorizontal } from "lucide-react";
import { trackUiAction, type UiActionSurface } from "../lib/uiActionTracker";

export interface RowOverflowMenuRenderHelpers {
  closeMenu: () => void;
  itemClassName: string;
  dangerItemClassName: string;
  trackClick: (actionId: string) => void;
}

export interface RowOverflowMenuStandardItem {
  id: string;
  label: string;
  icon?: React.ReactNode;
  danger?: boolean;
  disabled?: boolean;
  loading?: boolean;
  title?: string;
  dividerBefore?: boolean;
  testId?: string;
  /** Optional explicit telemetry action id (defaults to `id`). */
  telemetryActionId?: string;
  onSelect: () => void | Promise<void>;
}

export interface RowOverflowMenuCustomItem {
  id: string;
  dividerBefore?: boolean;
  render: (helpers: RowOverflowMenuRenderHelpers) => React.ReactNode;
}

export type RowOverflowMenuItem =
  | RowOverflowMenuStandardItem
  | RowOverflowMenuCustomItem;

export interface RowOverflowMenuProps {
  items: RowOverflowMenuItem[];
  title?: string;
  ariaLabel?: string;
  testId?: string;
  size?: "xs" | "sm";
  minWidth?: number;
  disabled?: boolean;
  /** Optional telemetry surface for automatic click tracking on trigger & items. */
  telemetrySurface?: UiActionSurface;
  /** Optional action id recorded when the `...` trigger is opened. */
  triggerActionId?: string;
}

function isCustomItem(
  item: RowOverflowMenuItem
): item is RowOverflowMenuCustomItem {
  return "render" in item && typeof item.render === "function";
}

const BASE_ITEM_CLASS =
  "w-full flex items-center gap-2 px-2.5 py-1.5 rounded-lg text-[11.5px] text-slate-200 hover:text-slate-100 hover:bg-tint-strong disabled:opacity-40 disabled:cursor-not-allowed transition-colors cursor-pointer text-left";

const DANGER_ITEM_CLASS =
  "w-full flex items-center gap-2 px-2.5 py-1.5 rounded-lg text-[11.5px] text-rose-300 hover:text-rose-200 hover:bg-rose-500/15 disabled:opacity-40 disabled:cursor-not-allowed transition-colors cursor-pointer text-left";

export function handleRowOverflowEscapeKey(
  e: Pick<
    KeyboardEvent,
    "key" | "preventDefault" | "stopPropagation" | "stopImmediatePropagation"
  >,
  hasNestedConfirmPopover: boolean,
  onClose: () => void
): boolean {
  if (e.key !== "Escape") return false;
  // Let nested ConfirmPopover handle Escape first when one is mounted
  if (hasNestedConfirmPopover) return false;
  e.preventDefault();
  e.stopPropagation();
  e.stopImmediatePropagation();
  onClose();
  return true;
}

export function shouldRowOverflowCloseOnScroll(
  target: EventTarget | null,
  menuEl: Element | null
): boolean {
  if (menuEl && target instanceof Node && menuEl.contains(target)) {
    return false;
  }
  if (target instanceof Element) {
    const confirmPop = target.closest("[data-confirm-popover='true']");
    if (confirmPop && !confirmPop.hasAttribute("data-overflow-menu")) {
      return false;
    }
  }
  return true;
}

/**
 * Shared portal-based `...` overflow menu (`AGENTS.md §1.9`).
 *
 * Renders into `document.body` with `data-confirm-popover="true"` so outer
 * popovers (e.g. `TopBar` dropdowns) stay open while interacting with the menu,
 * and allows nested `ConfirmPopover` / `TaskArchiveAction` / `TeamDisbandAction`
 * confirmations without prematurely unmounting.
 */
export const RowOverflowMenu: React.FC<RowOverflowMenuProps> = ({
  items,
  title = "更多操作",
  ariaLabel,
  testId,
  size = "xs",
  minWidth = 172,
  disabled = false,
  telemetrySurface,
  triggerActionId,
}) => {
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ top: number; left: number } | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  const visibleItems = items.filter(Boolean);
  const closeMenu = useCallback(() => setOpen(false), []);

  const computePos = useCallback(
    (rect: DOMRect) => {
      const estimatedHeight = Math.min(340, visibleItems.length * 34 + 16);
      const left = Math.max(
        8,
        Math.min(rect.right - minWidth, window.innerWidth - minWidth - 8)
      );
      const spaceBelow = window.innerHeight - rect.bottom;
      const top =
        spaceBelow < estimatedHeight + 12 && rect.top > estimatedHeight + 12
          ? rect.top - estimatedHeight - 6
          : rect.bottom + 6;
      return { top: Math.max(8, top), left };
    },
    [minWidth, visibleItems.length]
  );

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      const target = e.target as Element | null;
      if (
        triggerRef.current?.contains(target as Node) ||
        menuRef.current?.contains(target as Node)
      ) {
        return;
      }
      // Keep menu open while user interacts with a nested ConfirmPopover portal
      const confirmPop = target?.closest?.("[data-confirm-popover='true']");
      if (confirmPop && !confirmPop.hasAttribute("data-overflow-menu")) {
        return;
      }
      setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      const nestedConfirm = Boolean(
        document.querySelector(
          "[data-confirm-popover='true']:not([data-overflow-menu='true'])"
        )
      );
      handleRowOverflowEscapeKey(e, nestedConfirm, () => setOpen(false));
    };
    const onScroll = (e: Event) => {
      if (shouldRowOverflowCloseOnScroll(e.target, menuRef.current)) {
        setOpen(false);
      }
    };
    const onResize = () => {
      const btn = triggerRef.current;
      if (!btn) {
        setOpen(false);
        return;
      }
      setPos(computePos(btn.getBoundingClientRect()));
    };
    window.addEventListener("mousedown", onDown, true);
    document.addEventListener("keydown", onKey, true);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("resize", onResize);
    return () => {
      window.removeEventListener("mousedown", onDown, true);
      document.removeEventListener("keydown", onKey, true);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("resize", onResize);
    };
  }, [open, computePos]);

  if (visibleItems.length === 0) return null;

  const trackClick = (actionId: string) => {
    if (telemetrySurface) {
      trackUiAction(actionId, telemetrySurface);
    }
  };

  const handleToggle = (e: React.MouseEvent) => {
    e.stopPropagation();
    if (disabled) return;
    if (open) {
      setOpen(false);
      return;
    }
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    setPos(computePos(rect));
    setOpen(true);
    if (telemetrySurface) {
      trackUiAction(triggerActionId ?? "overflow.open", telemetrySurface);
    }
  };

  const buttonClass =
    size === "sm"
      ? `p-1.5 rounded-lg transition-colors cursor-pointer disabled:opacity-40 ${
          open
            ? "text-slate-100 bg-tint-strong"
            : "text-slate-400 hover:text-slate-100 hover:bg-tint-strong"
        }`
      : `p-1 rounded-md transition-colors cursor-pointer disabled:opacity-40 ${
          open
            ? "text-slate-100 bg-tint-strong"
            : "text-slate-400 hover:text-slate-100 hover:bg-tint-strong"
        }`;

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        disabled={disabled}
        data-testid={testId}
        onClick={handleToggle}
        title={title}
        aria-label={ariaLabel ?? title}
        aria-haspopup="menu"
        aria-expanded={open}
        className={buttonClass}
      >
        <MoreHorizontal className="w-3.5 h-3.5" />
      </button>

      {open &&
        pos &&
        typeof document !== "undefined" &&
        createPortal(
          <div
            ref={menuRef}
            role="menu"
            data-confirm-popover="true"
            data-overflow-menu="true"
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => e.stopPropagation()}
            style={{
              position: "fixed",
              top: pos.top,
              left: pos.left,
              minWidth,
            }}
            className="z-[9990] rounded-xl bg-elevated border border-line-strong shadow-[0_14px_38px_rgba(0,0,0,0.75)] p-1 text-slate-200"
          >
            {visibleItems.map((item, idx) => (
              <React.Fragment key={item.id}>
                {item.dividerBefore && idx > 0 && (
                  <div className="my-1 h-px bg-line-subtle" />
                )}
                {isCustomItem(item) ? (
                  item.render({
                    closeMenu,
                    itemClassName: BASE_ITEM_CLASS,
                    dangerItemClassName: DANGER_ITEM_CLASS,
                    trackClick,
                  })
                ) : (
                  <button
                    type="button"
                    role="menuitem"
                    data-testid={item.testId}
                    disabled={item.disabled || item.loading}
                    title={item.title}
                    onClick={() => {
                      trackClick(item.telemetryActionId ?? item.id);
                      closeMenu();
                      void item.onSelect();
                    }}
                    className={
                      item.danger ? DANGER_ITEM_CLASS : BASE_ITEM_CLASS
                    }
                  >
                    {item.loading ? (
                      <Loader2 className="w-3.5 h-3.5 animate-spin shrink-0" />
                    ) : (
                      item.icon && (
                        <span className="shrink-0 flex items-center">
                          {item.icon}
                        </span>
                      )
                    )}
                    <span className="truncate">{item.label}</span>
                  </button>
                )}
              </React.Fragment>
            ))}
          </div>,
          document.body
        )}
    </>
  );
};
