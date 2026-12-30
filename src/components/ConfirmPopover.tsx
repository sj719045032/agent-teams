import React, { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { AlertTriangle } from "lucide-react";

export interface ConfirmPopoverAnchorRect {
  top: number;
  bottom: number;
  right: number;
}

interface ConfirmPopoverProps {
  title: string;
  description?: string;
  okText?: string;
  cancelText?: string;
  danger?: boolean;
  disabled?: boolean;
  /** Optional controlled open state (when managed externally, e.g. after async preflight). */
  open?: boolean;
  /** Anchor rect used to position the popover in controlled mode. */
  anchorRect?: ConfirmPopoverAnchorRect | null;
  onOpenChange?: (open: boolean) => void;
  onConfirm: () => void | Promise<void>;
  children: React.ReactElement<{ onClick?: (e: React.MouseEvent) => void }>;
}

function computePopoverPosition(rect: ConfirmPopoverAnchorRect): {
  top: number;
  left: number;
} {
  const width = 264;
  const left = Math.max(
    10,
    Math.min(rect.right - width, window.innerWidth - width - 10)
  );
  const spaceBelow = window.innerHeight - rect.bottom;
  const top =
    spaceBelow < 150 && rect.top > 150 ? rect.top - 122 : rect.bottom + 8;
  return { top: Math.max(10, top), left };
}

export function handleConfirmPopoverEscapeKey(
  e: Pick<
    KeyboardEvent,
    "key" | "preventDefault" | "stopPropagation" | "stopImmediatePropagation"
  >,
  onClose: () => void
): boolean {
  if (e.key !== "Escape") return false;
  e.preventDefault();
  e.stopPropagation();
  e.stopImmediatePropagation();
  onClose();
  return true;
}

export const ConfirmPopover: React.FC<ConfirmPopoverProps> = ({
  title,
  description,
  okText = "确认",
  cancelText = "取消",
  danger = false,
  disabled = false,
  open: controlledOpen,
  anchorRect,
  onOpenChange,
  onConfirm,
  children,
}) => {
  const [uncontrolledOpen, setUncontrolledOpen] = useState(false);
  const [uncontrolledPos, setUncontrolledPos] = useState<{
    top: number;
    left: number;
  } | null>(null);
  const popRef = useRef<HTMLDivElement>(null);

  const isControlled = controlledOpen !== undefined;
  const open = isControlled ? controlledOpen : uncontrolledOpen;
  const setOpen = (next: boolean) => {
    if (isControlled) {
      onOpenChange?.(next);
    } else {
      setUncontrolledOpen(next);
    }
  };
  const pos = isControlled
    ? anchorRect
      ? computePopoverPosition(anchorRect)
      : null
    : uncontrolledPos;

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (popRef.current?.contains(e.target as Node)) return;
      if (isControlled) {
        onOpenChange?.(false);
      } else {
        setUncontrolledOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      handleConfirmPopoverEscapeKey(e, () => {
        if (isControlled) {
          onOpenChange?.(false);
        } else {
          setUncontrolledOpen(false);
        }
      });
    };
    window.addEventListener("mousedown", onDown, true);
    document.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("mousedown", onDown, true);
      document.removeEventListener("keydown", onKey, true);
    };
  }, [open, isControlled, onOpenChange]);

  const handleTriggerClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    if (disabled) return;
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    setUncontrolledPos(computePopoverPosition(rect));
    setUncontrolledOpen((v) => !v);
  };

  return (
    <>
      {isControlled
        ? children
        : React.cloneElement(children, {
            onClick: handleTriggerClick,
          })}

      {open &&
        pos &&
        createPortal(
          <div
            ref={popRef}
            data-confirm-popover="true"
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => e.stopPropagation()}
            style={{ position: "fixed", top: pos.top, left: pos.left, width: 264 }}
            className="z-[9999] rounded-xl bg-elevated border border-line-strong shadow-[0_14px_38px_rgba(0,0,0,0.75)] p-3.5 text-slate-200"
          >
            <div className="flex items-start gap-2">
              <AlertTriangle
                className={`w-4 h-4 shrink-0 mt-0.5 ${
                  danger ? "text-rose-400" : "text-amber-400"
                }`}
              />
              <div className="min-w-0">
                <p className="text-[12.5px] font-semibold text-slate-100 leading-snug">
                  {title}
                </p>
                {description && (
                  <p className="text-[11.5px] text-slate-400 mt-1 leading-relaxed">
                    {description}
                  </p>
                )}
              </div>
            </div>
            <div className="mt-3 flex items-center justify-end gap-1.5">
              <button
                type="button"
                onClick={() => setOpen(false)}
                className="px-2.5 py-1 rounded-lg text-[11.5px] text-slate-300 bg-tint hover:bg-tint-strong transition-colors cursor-pointer"
              >
                {cancelText}
              </button>
              <button
                type="button"
                onClick={() => {
                  setOpen(false);
                  void onConfirm();
                }}
                className={`px-2.5 py-1 rounded-lg text-[11.5px] font-medium transition-colors cursor-pointer ${
                  danger
                    ? "bg-rose-600 hover:bg-rose-500 text-white"
                    : "bg-indigo-600 hover:bg-indigo-500 text-white"
                }`}
              >
                {okText}
              </button>
            </div>
          </div>,
          document.body
        )}
    </>
  );
};
