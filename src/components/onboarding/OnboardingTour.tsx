import React, {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import {
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  FolderGit2,
  Lightbulb,
  MessageSquareText,
  Radar,
  Sparkles,
  TerminalSquare,
  X,
} from "lucide-react";
import {
  ONBOARDING_TARGETS,
  type OnboardingTargetId,
} from "./onboardingState";

export interface OnboardingTourStep {
  id: string;
  target: OnboardingTargetId;
  tag: string;
  title: string;
  description: string;
  tip: string;
  preferredPlacement: "bottom" | "top" | "inside-bottom";
}

export const ONBOARDING_TOUR_STEPS: OnboardingTourStep[] = [
  {
    id: "tasks",
    target: ONBOARDING_TARGETS.TOPBAR_TASKS,
    tag: "全局态势雷达",
    title: "顶部任务态势胶囊",
    description:
      "随时展开查看所有并发子 Agent 的实时进度、运行耗时与待处理事项，一键放行权限、看 Diff、合回分支或批量归档。",
    tip: "当子 Agent 需要你拍板或报错时，这里会自动亮起琥珀色提醒。",
    preferredPlacement: "bottom",
  },
  {
    id: "projects",
    target: ONBOARDING_TARGETS.TOPBAR_PROJECTS,
    tag: "多项目工作区",
    title: "项目列表胶囊",
    description:
      "集中管理已接入的本地仓库：点击项目即可带入 @ 指挥，支持一键用 IDE / 终端打开、查看 Diff 或通过 AI 扫描快速接入新项目。",
    tip: "也可以直接从 Finder 把代码文件夹拖进窗口自动接入。",
    preferredPlacement: "bottom",
  },
  {
    id: "composer",
    target: ONBOARDING_TARGETS.COMPOSER_INPUT,
    tag: "唯一总控入口",
    title: "万能总控输入栏",
    description:
      "派活、查进度、调模型与改配置全在这里一句话搞定。输入 @ 指定项目或任务，输入 / 探索全部指令，还支持直接粘贴截图或拖入文件夹。",
    tip: "按 ⌘K 随时快速聚焦输入栏，Enter 发送、Shift+Enter 换行。",
    preferredPlacement: "top",
  },
  {
    id: "canvas",
    target: ONBOARDING_TARGETS.CHAT_CANVAS,
    tag: "交互式交付流",
    title: "对话流与交互卡片",
    description:
      "子 Agent 完成后会自动在这里回调汇报，附带可交互的任务卡片与「下一步」建议胶囊；点击卡片即可直达双栏 Diff 与完整输出。",
    tip: "写代码想省空间？按 ⌘M 一键切换为迷你置顶浮窗。",
    preferredPlacement: "inside-bottom",
  },
];

export interface OnboardingTourProps {
  open: boolean;
  stepIndex?: number;
  onStepChange?: (nextIndex: number) => void;
  onClose: () => void;
  onComplete: () => void;
}

interface SpotlightRect {
  top: number;
  left: number;
  width: number;
  height: number;
}

const SPOTLIGHT_PADDING = 6;
const VIEWPORT_MARGIN = 12;
const POPOVER_GAP = 14;
const POPOVER_MAX_WIDTH = 380;

function renderStepIcon(target: OnboardingTargetId): React.ReactNode {
  switch (target) {
    case ONBOARDING_TARGETS.TOPBAR_TASKS:
      return <Radar className="w-4 h-4 text-sky-300" />;
    case ONBOARDING_TARGETS.TOPBAR_PROJECTS:
      return <FolderGit2 className="w-4 h-4 text-indigo-300" />;
    case ONBOARDING_TARGETS.COMPOSER_INPUT:
      return <TerminalSquare className="w-4 h-4 text-violet-300" />;
    case ONBOARDING_TARGETS.CHAT_CANVAS:
      return <MessageSquareText className="w-4 h-4 text-emerald-300" />;
  }
}

export const OnboardingTour: React.FC<OnboardingTourProps> = ({
  open,
  stepIndex: controlledStepIndex,
  onStepChange,
  onClose,
  onComplete,
}) => {
  const [internalStep, setInternalStep] = useState(0);

  // Reset to step 0 whenever reopened in uncontrolled mode
  useEffect(() => {
    if (open && controlledStepIndex === undefined) {
      setInternalStep(0);
    }
  }, [open, controlledStepIndex]);

  const currentIndex = Math.min(
    ONBOARDING_TOUR_STEPS.length - 1,
    Math.max(0, controlledStepIndex ?? internalStep)
  );

  const setIndex = useCallback(
    (next: number) => {
      const clamped = Math.min(
        ONBOARDING_TOUR_STEPS.length - 1,
        Math.max(0, next)
      );
      if (controlledStepIndex === undefined) {
        setInternalStep(clamped);
      }
      onStepChange?.(clamped);
    },
    [controlledStepIndex, onStepChange]
  );

  const step = ONBOARDING_TOUR_STEPS[currentIndex];
  const isFirst = currentIndex === 0;
  const isLast = currentIndex === ONBOARDING_TOUR_STEPS.length - 1;

  const [targetRect, setTargetRect] = useState<SpotlightRect | null>(null);
  const [viewport, setViewport] = useState(() => ({
    width: typeof window !== "undefined" ? window.innerWidth : 1280,
    height: typeof window !== "undefined" ? window.innerHeight : 840,
  }));
  const cardRef = useRef<HTMLDivElement>(null);
  const [cardSize, setCardSize] = useState({ width: POPOVER_MAX_WIDTH, height: 236 });

  const measureTarget = useCallback(() => {
    if (!open || typeof document === "undefined") {
      setTargetRect(null);
      return;
    }
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    setViewport({ width: vw, height: vh });

    const el = document.querySelector<HTMLElement>(
      `[data-onboarding-target="${step.target}"]`
    );
    if (!el) {
      setTargetRect(null);
      return;
    }
    const r = el.getBoundingClientRect();
    if (
      r.width <= 0 ||
      r.height <= 0 ||
      r.right <= 0 ||
      r.bottom <= 0 ||
      r.left >= vw ||
      r.top >= vh
    ) {
      setTargetRect(null);
      return;
    }

    const left = Math.max(4, r.left - SPOTLIGHT_PADDING);
    const top = Math.max(4, r.top - SPOTLIGHT_PADDING);
    const right = Math.min(vw - 4, r.right + SPOTLIGHT_PADDING);
    const bottom = Math.min(vh - 4, r.bottom + SPOTLIGHT_PADDING);

    if (right <= left || bottom <= top) {
      setTargetRect(null);
      return;
    }

    setTargetRect({
      left,
      top,
      width: right - left,
      height: bottom - top,
    });
  }, [open, step.target]);

  useLayoutEffect(() => {
    if (!open) return;
    measureTarget();

    const el =
      typeof document !== "undefined"
        ? document.querySelector<HTMLElement>(
            `[data-onboarding-target="${step.target}"]`
          )
        : null;

    let ro: ResizeObserver | null = null;
    if (el && typeof ResizeObserver !== "undefined") {
      ro = new ResizeObserver(() => measureTarget());
      ro.observe(el);
    }

    const onViewportChange = () => measureTarget();
    window.addEventListener("resize", onViewportChange);
    window.addEventListener("scroll", onViewportChange, true);

    return () => {
      ro?.disconnect();
      window.removeEventListener("resize", onViewportChange);
      window.removeEventListener("scroll", onViewportChange, true);
    };
  }, [open, step.target, measureTarget]);

  useLayoutEffect(() => {
    if (!open || !cardRef.current) return;
    const rect = cardRef.current.getBoundingClientRect();
    if (rect.width > 0 && rect.height > 0) {
      setCardSize((prev) =>
        Math.abs(prev.width - rect.width) > 2 ||
        Math.abs(prev.height - rect.height) > 2
          ? { width: rect.width, height: rect.height }
          : prev
      );
    }
  }, [open, currentIndex, targetRect]);

  const handleNext = useCallback(() => {
    if (isLast) {
      onComplete();
    } else {
      setIndex(currentIndex + 1);
    }
  }, [isLast, onComplete, setIndex, currentIndex]);

  const handlePrev = useCallback(() => {
    if (!isFirst) {
      setIndex(currentIndex - 1);
    }
  }, [isFirst, setIndex, currentIndex]);

  // Keyboard shortcuts: ArrowRight / ArrowLeft / Escape
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing) return;
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        e.stopPropagation();
        handleNext();
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        e.stopPropagation();
        handlePrev();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [open, onClose, handleNext, handlePrev]);

  const popoverStyle = useMemo<React.CSSProperties>(() => {
    const width = Math.min(POPOVER_MAX_WIDTH, viewport.width - VIEWPORT_MARGIN * 2);
    const height = cardSize.height;

    // Graceful centered fallback when target is not mounted
    if (!targetRect) {
      return {
        width,
        left: Math.max(VIEWPORT_MARGIN, (viewport.width - width) / 2),
        top: Math.max(VIEWPORT_MARGIN, (viewport.height - height) / 2),
      };
    }

    const clampLeft = (rawLeft: number) =>
      Math.min(
        Math.max(VIEWPORT_MARGIN, rawLeft),
        Math.max(VIEWPORT_MARGIN, viewport.width - width - VIEWPORT_MARGIN)
      );
    const clampTop = (rawTop: number) =>
      Math.min(
        Math.max(VIEWPORT_MARGIN, rawTop),
        Math.max(VIEWPORT_MARGIN, viewport.height - height - VIEWPORT_MARGIN)
      );

    // Large region (e.g. main chat canvas): float nicely inside the lower-center of the region
    const isLargeTarget =
      step.preferredPlacement === "inside-bottom" ||
      targetRect.height > viewport.height * 0.55;

    if (isLargeTarget) {
      const centerX = targetRect.left + targetRect.width / 2 - width / 2;
      const insideTop = targetRect.top + targetRect.height / 2 - height / 2;
      return {
        width,
        left: clampLeft(centerX),
        top: clampTop(insideTop),
      };
    }

    const spaceBelow = viewport.height - (targetRect.top + targetRect.height);
    const spaceAbove = targetRect.top;

    let top: number;
    if (step.preferredPlacement === "top") {
      if (spaceAbove >= height + POPOVER_GAP + VIEWPORT_MARGIN) {
        top = targetRect.top - height - POPOVER_GAP;
      } else if (spaceBelow >= height + POPOVER_GAP + VIEWPORT_MARGIN) {
        top = targetRect.top + targetRect.height + POPOVER_GAP;
      } else {
        top = clampTop(targetRect.top - height - POPOVER_GAP);
      }
    } else {
      if (spaceBelow >= height + POPOVER_GAP + VIEWPORT_MARGIN) {
        top = targetRect.top + targetRect.height + POPOVER_GAP;
      } else if (spaceAbove >= height + POPOVER_GAP + VIEWPORT_MARGIN) {
        top = targetRect.top - height - POPOVER_GAP;
      } else {
        top = clampTop(targetRect.top + targetRect.height + POPOVER_GAP);
      }
    }

    // Align horizontally to target left for small topbar items, or center for wide composer
    const preferredLeft =
      targetRect.width > width * 1.15
        ? targetRect.left + targetRect.width / 2 - width / 2
        : targetRect.left;

    return {
      width,
      left: clampLeft(preferredLeft),
      top: clampTop(top),
    };
  }, [targetRect, viewport, cardSize.height, step.preferredPlacement]);

  if (!open || typeof document === "undefined") {
    return null;
  }

  return createPortal(
    <div
      role="dialog"
      aria-modal="true"
      aria-label={`功能导览：${step.title}`}
      className="fixed inset-0 z-[70]"
    >
      {/* Clickable backdrop layer (dismisses on click outside) */}
      <div
        onClick={onClose}
        className={`fixed inset-0 transition-colors duration-200 ${
          targetRect ? "bg-transparent" : "bg-[#05070c]/75 backdrop-blur-[2px]"
        }`}
      />

      {/* Animated Spotlight Cutout when target element is mounted */}
      {targetRect && (
        <div
          aria-hidden="true"
          className="fixed pointer-events-none rounded-2xl border border-indigo-400/75 ring-4 ring-indigo-500/20 transition-all duration-300 ease-out"
          style={{
            top: targetRect.top,
            left: targetRect.left,
            width: targetRect.width,
            height: targetRect.height,
            boxShadow:
              "0 0 0 9999px rgba(5, 7, 12, 0.72), 0 0 28px rgba(99, 102, 241, 0.35)",
          }}
        />
      )}

      {/* Floating Tour Popover Card */}
      <div
        ref={cardRef}
        style={popoverStyle}
        onClick={(e) => e.stopPropagation()}
        className="fixed z-[71] rounded-2xl bg-[#111522]/98 border border-indigo-400/35 shadow-[0_24px_70px_rgba(0,0,0,0.82),inset_0_1px_0_rgba(255,255,255,0.06)] backdrop-blur-xl overflow-hidden transition-[top,left] duration-300 ease-out"
      >
        {/* Top Accent Line */}
        <div className="h-[2px] w-full bg-gradient-to-r from-indigo-500 via-violet-500 to-sky-400" />

        <div className="p-4">
          {/* Header */}
          <div className="flex items-center justify-between gap-2 mb-2.5">
            <div className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full bg-indigo-500/15 border border-indigo-400/30 text-[11px] font-medium text-indigo-200">
              <Sparkles className="w-3 h-3 text-indigo-300" />
              <span className="tabular-nums">
                {currentIndex + 1} / {ONBOARDING_TOUR_STEPS.length}
              </span>
              <span className="text-indigo-400/70">·</span>
              <span>{step.tag}</span>
            </div>

            <button
              type="button"
              onClick={onClose}
              title="关闭导览 (Esc)"
              className="p-1 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] transition-colors cursor-pointer"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>

          {/* Title & Body */}
          <div className="flex items-start gap-2.5">
            <div className="w-8 h-8 rounded-xl bg-white/[0.05] border border-white/[0.08] flex items-center justify-center shrink-0 mt-0.5">
              {renderStepIcon(step.target)}
            </div>
            <div className="min-w-0">
              <h3 className="text-[14px] font-semibold text-white leading-snug">
                {step.title}
              </h3>
              <p className="text-[12.5px] text-slate-300/95 leading-relaxed mt-1">
                {step.description}
              </p>
            </div>
          </div>

          {/* Practical Tip Box */}
          <div className="mt-3 px-3 py-2 rounded-xl bg-indigo-500/[0.07] border border-indigo-400/18 flex items-start gap-2 text-[11.5px] text-indigo-200/90 leading-relaxed">
            <Lightbulb className="w-3.5 h-3.5 text-amber-300 shrink-0 mt-0.5" />
            <span>{step.tip}</span>
          </div>

          {!targetRect && (
            <p className="mt-2 text-[10.5px] text-slate-500">
              当前视图暂未展示该区域（例如迷你模式），已切换为居中卡片说明。
            </p>
          )}

          {/* Footer: Step Dots + Navigation Buttons */}
          <div className="mt-4 pt-3 border-t border-white/[0.07] flex items-center justify-between gap-2">
            {/* Step Dots */}
            <div className="flex items-center gap-1.5" role="tablist" aria-label="导览步骤">
              {ONBOARDING_TOUR_STEPS.map((s, idx) => {
                const active = idx === currentIndex;
                return (
                  <button
                    key={s.id}
                    type="button"
                    role="tab"
                    aria-selected={active}
                    aria-label={`第 ${idx + 1} 步：${s.title}`}
                    onClick={() => setIndex(idx)}
                    className={`h-1.5 rounded-full transition-all cursor-pointer ${
                      active
                        ? "w-5 bg-indigo-400"
                        : idx < currentIndex
                        ? "w-1.5 bg-emerald-400/70 hover:bg-emerald-300"
                        : "w-1.5 bg-white/[0.18] hover:bg-white/[0.35]"
                    }`}
                  />
                );
              })}
            </div>

            {/* Action Buttons */}
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                onClick={onClose}
                className="px-2 py-1 rounded-lg text-[11.5px] text-slate-400 hover:text-slate-100 hover:bg-white/[0.06] transition-colors cursor-pointer"
              >
                跳过
              </button>

              {!isFirst && (
                <button
                  type="button"
                  onClick={handlePrev}
                  className="inline-flex items-center gap-0.5 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-slate-200 bg-white/[0.06] hover:bg-white/[0.11] border border-white/[0.08] transition-colors cursor-pointer"
                >
                  <ChevronLeft className="w-3.5 h-3.5" />
                  上一步
                </button>
              )}

              <button
                type="button"
                onClick={handleNext}
                className="inline-flex items-center gap-1 px-3 py-1 rounded-lg text-[11.5px] font-medium text-white bg-indigo-500 hover:bg-indigo-400 shadow-[0_4px_14px_rgba(99,102,241,0.35)] transition-colors cursor-pointer"
              >
                {isLast ? (
                  <>
                    <CheckCircle2 className="w-3.5 h-3.5" />
                    完成导览
                  </>
                ) : (
                  <>
                    下一步
                    <ChevronRight className="w-3.5 h-3.5" />
                  </>
                )}
              </button>
            </div>
          </div>

          <div className="mt-2 flex items-center justify-end text-[10px] font-mono text-slate-500">
            ← → 切换 · Esc 关闭
          </div>
        </div>
      </div>
    </div>,
    document.body
  );
};
