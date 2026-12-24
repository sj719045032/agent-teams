import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type {
  AppSettings,
  HealthStatus,
  MasterMessage,
  Project,
  Task,
} from "../../types";

export const ONBOARDING_STORAGE_KEY = "agent-teams:onboarding:v1";

const ONBOARDING_SYNC_EVENT = "agent-teams:onboarding-sync";

export const ONBOARDING_TARGETS = {
  TOPBAR_TASKS: "topbar-tasks",
  TOPBAR_PROJECTS: "topbar-projects",
  COMPOSER_INPUT: "composer-input",
  CHAT_CANVAS: "chat-canvas",
} as const;

export type OnboardingTargetId =
  (typeof ONBOARDING_TARGETS)[keyof typeof ONBOARDING_TARGETS];

export interface OnboardingPersistedState {
  dismissed: boolean;
  collapsed: boolean;
  tourCompleted: boolean;
  firstCommandSent: boolean;
  hasOpenedDiff: boolean;
  explicitlyOpened: boolean;
  updatedAt: number;
}

export const DEFAULT_ONBOARDING_STATE: OnboardingPersistedState = {
  dismissed: false,
  collapsed: false,
  tourCompleted: false,
  firstCommandSent: false,
  hasOpenedDiff: false,
  explicitlyOpened: false,
  updatedAt: 0,
};

export interface OnboardingLiveContext {
  projects: Project[];
  tasks: Task[];
  health: HealthStatus | null;
  messages: MasterMessage[];
  settings?: Pick<AppSettings, "defaultWorkerMode">;
}

export interface OnboardingStepStatus {
  id: "project" | "environment" | "firstCommand";
  index: 1 | 2 | 3;
  completed: boolean;
}

export interface OnboardingProgress {
  steps: {
    project: OnboardingStepStatus;
    environment: OnboardingStepStatus;
    firstCommand: OnboardingStepStatus;
  };
  orderedSteps: OnboardingStepStatus[];
  completedCount: number;
  totalSteps: 3;
  percent: number;
  allCompleted: boolean;
  activeStep: 1 | 2 | 3;
  healthPending: boolean;
  isTurboMode: boolean;
}

function isBrowserStorageAvailable(): boolean {
  return (
    typeof window !== "undefined" && typeof window.localStorage !== "undefined"
  );
}

function sanitizeState(raw: unknown): OnboardingPersistedState {
  if (!raw || typeof raw !== "object") {
    return { ...DEFAULT_ONBOARDING_STATE };
  }
  const obj = raw as Partial<OnboardingPersistedState>;
  return {
    dismissed: Boolean(obj.dismissed),
    collapsed: Boolean(obj.collapsed),
    tourCompleted: Boolean(obj.tourCompleted),
    firstCommandSent: Boolean(obj.firstCommandSent),
    hasOpenedDiff: Boolean(obj.hasOpenedDiff),
    explicitlyOpened: Boolean(obj.explicitlyOpened),
    updatedAt: typeof obj.updatedAt === "number" ? obj.updatedAt : 0,
  };
}

export function loadOnboardingState(): OnboardingPersistedState {
  if (!isBrowserStorageAvailable()) {
    return { ...DEFAULT_ONBOARDING_STATE };
  }
  try {
    const raw = window.localStorage.getItem(ONBOARDING_STORAGE_KEY);
    if (!raw) return { ...DEFAULT_ONBOARDING_STATE };
    return sanitizeState(JSON.parse(raw));
  } catch {
    return { ...DEFAULT_ONBOARDING_STATE };
  }
}

export function saveOnboardingState(
  patch: Partial<OnboardingPersistedState>
): OnboardingPersistedState {
  const current = loadOnboardingState();
  const next: OnboardingPersistedState = {
    ...current,
    ...patch,
    updatedAt: patch.updatedAt ?? Date.now(),
  };
  if (isBrowserStorageAvailable()) {
    try {
      window.localStorage.setItem(ONBOARDING_STORAGE_KEY, JSON.stringify(next));
      window.dispatchEvent(
        new CustomEvent<OnboardingPersistedState>(ONBOARDING_SYNC_EVENT, {
          detail: next,
        })
      );
    } catch {
      // Ignore storage quota / private mode failures
    }
  }
  return next;
}

/**
 * Resets onboarding progress and re-opens the quickstart card
 * (used by TopBar `?` button or `/guide` slash command).
 */
export function resetOnboarding(): OnboardingPersistedState {
  const fresh: OnboardingPersistedState = {
    dismissed: false,
    collapsed: false,
    tourCompleted: false,
    firstCommandSent: false,
    hasOpenedDiff: false,
    explicitlyOpened: true,
    updatedAt: Date.now(),
  };
  if (isBrowserStorageAvailable()) {
    try {
      window.localStorage.setItem(ONBOARDING_STORAGE_KEY, JSON.stringify(fresh));
      window.dispatchEvent(
        new CustomEvent<OnboardingPersistedState>(ONBOARDING_SYNC_EVENT, {
          detail: fresh,
        })
      );
    } catch {
      // Ignore storage failures
    }
  }
  return fresh;
}

export function computeOnboardingProgress(
  ctx: OnboardingLiveContext,
  persisted: OnboardingPersistedState
): OnboardingProgress {
  const hasProject = ctx.projects.length > 0;
  const healthPending = ctx.health === null;
  const cliReady = Boolean(ctx.health?.agyFound);
  const hasUserMessage = ctx.messages.some((m) => m.role === "user");
  const hasActiveOrPastTask = ctx.tasks.length > 0;
  const firstCommandDone =
    persisted.firstCommandSent || hasUserMessage || hasActiveOrPastTask;

  const project: OnboardingStepStatus = {
    id: "project",
    index: 1,
    completed: hasProject,
  };
  const environment: OnboardingStepStatus = {
    id: "environment",
    index: 2,
    completed: cliReady,
  };
  const firstCommand: OnboardingStepStatus = {
    id: "firstCommand",
    index: 3,
    completed: firstCommandDone,
  };

  const orderedSteps = [project, environment, firstCommand];
  const completedCount = orderedSteps.filter((s) => s.completed).length;
  const totalSteps = 3 as const;
  const percent = Math.round((completedCount / totalSteps) * 100);
  const allCompleted = completedCount === totalSteps;
  const activeStep: 1 | 2 | 3 = !project.completed
    ? 1
    : !environment.completed
    ? 2
    : 3;

  const isTurboMode = (ctx.settings?.defaultWorkerMode ?? "turbo") === "turbo";

  return {
    steps: { project, environment, firstCommand },
    orderedSteps,
    completedCount,
    totalSteps,
    percent,
    allCompleted,
    activeStep,
    healthPending,
    isTurboMode,
  };
}

export interface UseOnboardingReturn {
  state: OnboardingPersistedState;
  progress: OnboardingProgress;
  shouldShowQuickstart: boolean;
  collapsed: boolean;
  tourOpen: boolean;
  tourStep: number;
  setTourStep: (step: number) => void;
  dismiss: () => void;
  reopenQuickstart: () => void;
  toggleCollapsed: () => void;
  setCollapsed: (collapsed: boolean) => void;
  startTour: (initialStep?: number) => void;
  closeTour: () => void;
  completeTour: () => void;
  markFirstCommandSent: () => void;
  markOpenedDiff: () => void;
  reset: () => void;
}

export function useOnboarding(
  ctx: OnboardingLiveContext
): UseOnboardingReturn {
  const [state, setState] = useState<OnboardingPersistedState>(() =>
    loadOnboardingState()
  );
  const [tourOpen, setTourOpen] = useState(false);
  const [tourStep, setTourStep] = useState(0);

  // Sync across multiple hook instances and browser tabs
  useEffect(() => {
    if (typeof window === "undefined") return;
    const onCustomSync = (ev: Event) => {
      const detail = (ev as CustomEvent<OnboardingPersistedState>).detail;
      if (detail) setState(sanitizeState(detail));
    };
    const onStorage = (ev: StorageEvent) => {
      if (ev.key === ONBOARDING_STORAGE_KEY) {
        setState(loadOnboardingState());
      }
    };
    window.addEventListener(ONBOARDING_SYNC_EVENT, onCustomSync);
    window.addEventListener("storage", onStorage);
    return () => {
      window.removeEventListener(ONBOARDING_SYNC_EVENT, onCustomSync);
      window.removeEventListener("storage", onStorage);
    };
  }, []);

  // Automatically persist firstCommandSent once user messages or tasks exist
  const hasObservedCommand = useMemo(
    () =>
      ctx.messages.some((m) => m.role === "user") || ctx.tasks.length > 0,
    [ctx.messages, ctx.tasks]
  );

  const syncedCommandRef = useRef(state.firstCommandSent);
  syncedCommandRef.current = state.firstCommandSent;

  useEffect(() => {
    if (hasObservedCommand && !syncedCommandRef.current) {
      // Passive observation preserves current updatedAt so veteran implicit-skip is not broken
      const next = saveOnboardingState({
        firstCommandSent: true,
        updatedAt: loadOnboardingState().updatedAt,
      });
      setState(next);
    }
  }, [hasObservedCommand]);

  const progress = useMemo(
    () => computeOnboardingProgress(ctx, state),
    [ctx.projects, ctx.tasks, ctx.health, ctx.messages, ctx.settings?.defaultWorkerMode, state]
  );

  // Existing veteran users (never interacted with onboarding yet, already have projects + messages + healthy CLI)
  // are not interrupted by the quickstart card unless they explicitly reopen via `?` or `/guide`.
  const isVeteranImplicitSkip =
    !state.explicitlyOpened &&
    state.updatedAt === 0 &&
    ctx.projects.length > 0 &&
    ctx.messages.length > 0 &&
    Boolean(ctx.health?.agyFound);

  const shouldShowQuickstart = !state.dismissed && !isVeteranImplicitSkip;

  const dismiss = useCallback(() => {
    setState(saveOnboardingState({ dismissed: true }));
  }, []);

  const reopenQuickstart = useCallback(() => {
    setState(
      saveOnboardingState({
        dismissed: false,
        collapsed: false,
        explicitlyOpened: true,
      })
    );
  }, []);

  const toggleCollapsed = useCallback(() => {
    setState((prev) => saveOnboardingState({ collapsed: !prev.collapsed }));
  }, []);

  const setCollapsed = useCallback((collapsed: boolean) => {
    setState(saveOnboardingState({ collapsed }));
  }, []);

  const startTour = useCallback((initialStep = 0) => {
    setTourStep(initialStep);
    setTourOpen(true);
  }, []);

  const closeTour = useCallback(() => {
    setTourOpen(false);
  }, []);

  const completeTour = useCallback(() => {
    setTourOpen(false);
    setState(saveOnboardingState({ tourCompleted: true }));
  }, []);

  const markFirstCommandSent = useCallback(() => {
    if (!syncedCommandRef.current) {
      setState(saveOnboardingState({ firstCommandSent: true }));
    }
  }, []);

  const markOpenedDiff = useCallback(() => {
    setState((prev) =>
      prev.hasOpenedDiff ? prev : saveOnboardingState({ hasOpenedDiff: true })
    );
  }, []);

  const reset = useCallback(() => {
    setTourOpen(false);
    setTourStep(0);
    setState(resetOnboarding());
  }, []);

  return {
    state,
    progress,
    shouldShowQuickstart,
    collapsed: state.collapsed,
    tourOpen,
    tourStep,
    setTourStep,
    dismiss,
    reopenQuickstart,
    toggleCollapsed,
    setCollapsed,
    startTour,
    closeTour,
    completeTour,
    markFirstCommandSent,
    markOpenedDiff,
    reset,
  };
}
