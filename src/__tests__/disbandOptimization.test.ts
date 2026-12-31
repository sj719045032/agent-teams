/// <reference types="vite/client" />
import { describe, expect, it, vi } from "vitest";
import {
  createBackendBridge,
  WINDOW_FOCUS_NOTIFY_THROTTLE_MS,
  type BackendBridgeApi,
} from "../hooks/useBackendBridge";
import { createAppStore, DEFAULT_SETTINGS } from "../store/appStore";
import { mergeTeamDisbandPreflight } from "../components/SafeArchiveAction";
import useAppCommandsSource from "../hooks/useAppCommands.ts?raw";
import useDisbandedTeamsQuerySource from "../components/topbar/useDisbandedTeamsQuery.ts?raw";
import safeArchiveActionSource from "../components/SafeArchiveAction.tsx?raw";
import tauriLibSource from "../../src-tauri/src/lib.rs?raw";
import type { TeamDisbandPreflight } from "../types";

function makePreflight(
  overrides: Partial<TeamDisbandPreflight> = {}
): TeamDisbandPreflight {
  return {
    teamId: "team-1",
    teamTitle: "Alpha Team",
    status: "completed",
    closureStage: "closed",
    riskLevel: "safe",
    safeForBatchCleanup: true,
    requiresHighRiskConfirmation: false,
    reasons: [],
    activeWorkflowIds: [],
    pendingContinuationIds: [],
    affectedMembers: [],
    detail: "ok",
    ...overrides,
  };
}

describe("P0/P1/P2 frontend disband & focus optimization invariants", () => {
  it("TeamDisbandAction opens popover immediately and upgrades risk when async preflight resolves higher risk", () => {
    const localSafe = makePreflight();
    const remoteHighRisk = makePreflight({
      closureStage: "pending_acceptance",
      riskLevel: "high_risk",
      safeForBatchCleanup: false,
      requiresHighRiskConfirmation: true,
      reasons: ["unmerged_worktree"],
      affectedMembers: [
        {
          taskId: "t-1",
          memberName: "coder",
          status: "done",
          branchName: "feat/demo",
          prUrl: null,
          reasons: ["unmerged_worktree"],
        },
      ],
    });

    const upgraded = mergeTeamDisbandPreflight(localSafe, remoteHighRisk);
    expect(upgraded.requiresHighRiskConfirmation).toBe(true);
    expect(upgraded.riskLevel).toBe("high_risk");
    expect(upgraded.reasons).toEqual(["unmerged_worktree"]);

    // Mismatched teamId from stale response must never override current team
    const staleOtherTeam = makePreflight({
      teamId: "team-other",
      riskLevel: "protected",
      requiresHighRiskConfirmation: true,
    });
    expect(mergeTeamDisbandPreflight(localSafe, staleOtherTeam)).toEqual(
      localSafe
    );

    // Structural check: TeamDisbandAction opens ConfirmPopover before awaiting fetcher
    // and guards re-entrant clicks via inFlightDisbandingTeamIds
    const triggerIdx = safeArchiveActionSource.indexOf(
      "setOpen(true);"
    );
    const fetchIdx = safeArchiveActionSource.indexOf(
      "void fetcher(preflight.teamId)"
    );
    expect(triggerIdx).toBeGreaterThan(-1);
    expect(fetchIdx).toBeGreaterThan(triggerIdx);
    expect(safeArchiveActionSource).toContain("inFlightDisbandingTeamIds");
  });

  it("handleDisbandTeam, handleDisbandCompletedTeams, handleResumeTeam, and handleRestoreTeam do not trigger redundant listTeams/listTasks IPC after backend broadcast", () => {
    const disbandStart = useAppCommandsSource.indexOf(
      "const handleDisbandTeam = useCallback("
    );
    const resumeTaskStart = useAppCommandsSource.indexOf(
      "const handleResumeTask = useCallback("
    );
    expect(disbandStart).toBeGreaterThan(-1);
    expect(resumeTaskStart).toBeGreaterThan(disbandStart);

    const teamLifecycleSection = useAppCommandsSource.slice(
      disbandStart,
      resumeTaskStart
    );
    expect(teamLifecycleSection).not.toContain("api.listTeams()");
    expect(teamLifecycleSection).not.toContain("api.listTasks(");
    expect(teamLifecycleSection).toContain("api.disbandTeamSafe");
    expect(teamLifecycleSection).toContain("api.disbandCompletedTeams");
    expect(teamLifecycleSection).toContain("api.resumeTeam");
    expect(teamLifecycleSection).toContain("api.restoreTeam");
  });

  it("lifecycle and query Tauri commands are async spawn_blocking (never block IPC thread)", () => {
    for (const cmd of [
      "list_tasks",
      "list_teams",
      "list_disbanded_teams",
      "get_team_detail",
      "disband_team",
      "disband_team_safe",
      "disband_completed_teams",
      "resume_team",
      "restore_team",
      "archive_task",
      "unarchive_task",
      "delete_task",
    ]) {
      expect(
        tauriLibSource,
        `expected Tauri command '${cmd}' to be async fn`
      ).toContain(`async fn ${cmd}(`);
    }
  });

  it("useDisbandedTeamsQuery skips backend page fetches while on active tab", () => {
    const activeBranchStart = useDisbandedTeamsQuerySource.indexOf(
      'if (teamFilter === "active") {'
    );
    const activeBranchEnd = useDisbandedTeamsQuerySource.indexOf(
      "const searchChanged =",
      activeBranchStart
    );
    expect(activeBranchStart).toBeGreaterThan(-1);
    expect(activeBranchEnd).toBeGreaterThan(activeBranchStart);

    const activeBranch = useDisbandedTeamsQuerySource.slice(
      activeBranchStart,
      activeBranchEnd
    );
    expect(activeBranch).not.toContain("fetchFirstPage");
  });

  it("createBackendBridge binds window focus wakeup with 15s throttle and cleans up on dispose", async () => {
    const listeners = new Map<string, Set<() => void>>();
    const mockWindow = {
      addEventListener: vi.fn((event: string, fn: () => void) => {
        if (!listeners.has(event)) listeners.set(event, new Set());
        listeners.get(event)!.add(fn);
      }),
      removeEventListener: vi.fn((event: string, fn: () => void) => {
        listeners.get(event)?.delete(fn);
      }),
    };
    const prevWindow = (globalThis as Record<string, unknown>).window;
    (globalThis as Record<string, unknown>).window = mockWindow;

    const notifyWindowFocused = vi.fn(async () => {});
    const store = createAppStore();
    const mockApi: BackendBridgeApi = {
      listProjects: vi.fn(async () => []),
      listTasks: vi.fn(async () => []),
      listMasterMessages: vi.fn(async () => []),
      getMasterRuntimeState: vi.fn(async () => ({
        busy: false,
        statusText: "",
        stream: { active: false, role: "assistant", text: "" },
        trace: { active: false, steps: [] },
      })),
      getSettings: vi.fn(async () => ({ ...DEFAULT_SETTINGS })),
      listAvailableModels: vi.fn(async () => []),
      detectProviders: vi.fn(async () => []),
      listSkills: vi.fn(async () => []),
      checkHealth: vi.fn(async () => ({
        agyFound: true,
        agyPath: "agy",
        mcpReady: true,
        masterConnected: true,
        logFile: "/tmp/log",
        warnings: [],
      })),
      listPendingApprovals: vi.fn(async () => []),
      listTeams: vi.fn(async () => []),
      notifyWindowFocused,
      onTasksUpdated: vi.fn(async () => () => {}),
      onTaskUpdated: vi.fn(async () => () => {}),
      onProjectsUpdated: vi.fn(async () => () => {}),
      onMasterMessagesUpdated: vi.fn(async () => () => {}),
      onMasterBusy: vi.fn(async () => () => {}),
      onMasterStream: vi.fn(async () => () => {}),
      onMasterTrace: vi.fn(async () => () => {}),
      onMasterContextUsage: vi.fn(async () => () => {}),
      onHealthUpdated: vi.fn(async () => () => {}),
      onSettingsUpdated: vi.fn(async () => () => {}),
      onTaskStream: vi.fn(async () => () => {}),
      onTaskQueuedFollowups: vi.fn(async () => () => {}),
      onApprovalRequested: vi.fn(async () => () => {}),
      onApprovalResolved: vi.fn(async () => () => {}),
      onTeamsUpdated: vi.fn(async () => () => {}),
      onSkillsChanged: vi.fn(async () => () => {}),
      onTaskEvent: vi.fn(async () => () => {}),
      onUiAction: vi.fn(async () => () => {}),
    };

    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date("2026-12-30T12:00:00Z"));
      const bridge = createBackendBridge(
        {
          onSyncBackendLocale: () => {},
          onTaskEvent: () => {},
          onUiAction: () => {},
          onInitError: () => {},
        },
        { api: mockApi, store }
      );
      await bridge.start();

      const focusSet = listeners.get("focus");
      expect(focusSet?.size).toBe(1);

      // First focus triggers notifyWindowFocused immediately
      for (const fn of focusSet!) fn();
      expect(notifyWindowFocused).toHaveBeenCalledTimes(1);

      // Rapid focus within 15s throttle window is ignored
      vi.advanceTimersByTime(5_000);
      for (const fn of focusSet!) fn();
      expect(notifyWindowFocused).toHaveBeenCalledTimes(1);

      // Focus after 15s throttle window fires again
      vi.advanceTimersByTime(WINDOW_FOCUS_NOTIFY_THROTTLE_MS);
      for (const fn of focusSet!) fn();
      expect(notifyWindowFocused).toHaveBeenCalledTimes(2);

      // Dispose removes listener cleanly
      bridge.dispose();
      expect(listeners.get("focus")?.size).toBe(0);
    } finally {
      vi.useRealTimers();
      if (prevWindow === undefined) {
        delete (globalThis as Record<string, unknown>).window;
      } else {
        (globalThis as Record<string, unknown>).window = prevWindow;
      }
    }
  });
});
