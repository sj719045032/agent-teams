import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { Task, TeamDetail, TeamPage, TeamStatus } from "../types";
import { I18nProvider } from "../i18n";
import { TopBarTeamsPopover } from "../components/topbar/TopBarTeamsPopover";
import { TeamBoardDrawer } from "../components/TeamBoardDrawer";
import { TeamSummaryRow } from "../components/TeamSummaryRow";
import { resolveTeamCardCapabilities } from "../utils/cardQuickActions";
import {
  DISBANDED_TEAMS_PAGE_SIZE,
  DisbandedTeamsQueryController,
  filterAndSortTeams,
  mergeDisbandedTeamsPage,
  shouldShowTeamSearch,
} from "../components/topbar/useDisbandedTeamsQuery";

function makeMember(overrides: Partial<Task> & { id: string }): Task {
  return {
    projectId: "proj-1",
    projectName: "agent-teams",
    title: "Member task",
    prompt: "work",
    status: "done",
    mode: "auto",
    model: "",
    provider: "agy",
    isolationType: "direct",
    workdir: "/tmp/repo",
    branchName: null,
    baseBranch: null,
    prUrl: null,
    agyConversationId: null,
    latestStepText: "",
    finalSummary: null,
    errorMessage: null,
    waitingReason: null,
    totalTokens: 0,
    diffFilesCount: 0,
    diffAdditions: 0,
    diffDeletions: 0,
    teamId: "team-1",
    memberName: "coder",
    lastActivityAt: 1000,
    createdAt: 1000,
    updatedAt: 1000,
    ...overrides,
  };
}

function makeTeamDetail(
  id: string,
  status: TeamStatus,
  overrides?: {
    title?: string;
    goal?: string;
    updatedAt?: number;
    memberName?: string;
  }
): TeamDetail {
  const updatedAt = overrides?.updatedAt ?? 1000;
  return {
    team: {
      id,
      title: overrides?.title ?? `Team ${id}`,
      goal: overrides?.goal ?? `Goal ${id}`,
      status,
      maxHandoffRounds: 8,
      handoffRoundsUsed: 1,
      createdAt: updatedAt,
      updatedAt,
    },
    members: [
      makeMember({
        id: `m-${id}`,
        teamId: id,
        memberName: overrides?.memberName ?? "coder",
        status: status === "disbanded" ? "archived" : "done",
        updatedAt,
      }),
    ],
    messages: [],
  };
}

describe("tiered team list & disbanded pagination/search", () => {
  it("renders more than 24 active teams (including DSI-14 and DSI-16) without truncation alongside disbanded teams", () => {
    const activeTeams: TeamDetail[] = Array.from({ length: 28 }, (_, idx) => {
      const title =
        idx === 0
          ? "DSI-14 修复小队"
          : idx === 1
          ? "DSI-16 验证小队"
          : `Active Team #${idx}`;
      return makeTeamDetail(`active-${idx}`, idx % 2 === 0 ? "active" : "paused", {
        title,
        updatedAt: 1_000 + idx,
      });
    });
    const disbandedTeams: TeamDetail[] = Array.from({ length: 24 }, (_, idx) =>
      makeTeamDetail(`disbanded-${idx}`, "disbanded", {
        title: `Disbanded #${idx}`,
        updatedAt: 10_000 + idx,
      })
    );

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TopBarTeamsPopover, {
          teams: [...activeTeams, ...disbandedTeams],
          isOpen: true,
          onToggle: () => {},
          onClose: () => {},
          onOpenTeamBoard: () => {},
        }),
      })
    );

    expect(html).toContain("小队 (28)");
    expect(html).toContain("活跃 (28)");
    expect(html).toContain("已解散 (24)");
    expect(html).toContain("DSI-14 修复小队");
    expect(html).toContain("DSI-16 验证小队");
    expect(html).toContain("Active Team #27");
    expect(html).toContain("筛选小队名称、目标或成员...");
  });

  it("paginates disbanded teams, supports backend search beyond initial window, and preserves unfiltered tab count", async () => {
    const allDisbanded: TeamDetail[] = Array.from({ length: 30 }, (_, idx) =>
      makeTeamDetail(`d-${idx}`, "disbanded", {
        title: idx === 29 ? "DSI-14 Historical Archive" : `Archived Team #${idx}`,
        goal: idx === 28 ? "Deep backend goal" : `Goal #${idx}`,
        memberName: idx === 27 ? "reviewer-omega" : "coder",
        updatedAt: 50_000 - idx,
      })
    );

    const fetcher = vi.fn(
      async ({
        limit,
        offset,
        search,
      }: {
        limit: number;
        offset: number;
        search: string | null;
      }): Promise<TeamPage> => {
        const q = (search ?? "").trim().toLowerCase();
        const filtered = q
          ? allDisbanded.filter(
              (d) =>
                d.team.title.toLowerCase().includes(q) ||
                d.team.goal.toLowerCase().includes(q) ||
                d.members.some((m) =>
                  (m.memberName ?? "").toLowerCase().includes(q)
                )
            )
          : allDisbanded;
        const slice = filtered.slice(offset, offset + limit);
        return {
          items: slice,
          total: filtered.length,
          hasMore: offset + slice.length < filtered.length,
        };
      }
    );

    const controller = new DisbandedTeamsQueryController({
      fetcher,
      pageSize: DISBANDED_TEAMS_PAGE_SIZE,
    });

    // 1. First page returns newest 24 of 30 disbanded teams.
    const page1 = await controller.fetchFirstPage("");
    expect(page1.loadedFromBackend).toBe(true);
    expect(page1.items).toHaveLength(24);
    expect(page1.total).toBe(30);
    expect(page1.unfilteredTotal).toBe(30);
    expect(page1.hasMore).toBe(true);

    // 2. Load more fetches remaining 6 items (offset = 24) without duplicates.
    const page2 = await controller.loadMore();
    expect(page2.items).toHaveLength(30);
    expect(page2.items[29].team.id).toBe("d-29");
    expect(page2.hasMore).toBe(false);

    // 3. Backend search finds item #29 beyond initial 24 window while preserving unfilteredTotal = 30.
    const searched = await controller.fetchFirstPage("DSI-14");
    expect(searched.items.map((d) => d.team.id)).toEqual(["d-29"]);
    expect(searched.total).toBe(1);
    expect(searched.unfilteredTotal).toBe(30);
    expect(searched.hasMore).toBe(false);

    // 4. Backend search by memberName finds item #27.
    const byMember = await controller.fetchFirstPage("omega");
    expect(byMember.items.map((d) => d.team.id)).toEqual(["d-27"]);
    expect(byMember.unfilteredTotal).toBe(30);
  });

  it("ignores stale out-of-order backend responses and keeps activeSearch consistent across errors and loadMore", async () => {
    let resolveSlow!: (page: TeamPage) => void;
    const slowPromise = new Promise<TeamPage>((resolve) => {
      resolveSlow = resolve;
    });
    const fastPage1: TeamPage = {
      items: [makeTeamDetail("d-fast-1", "disbanded", { title: "Fast Match 1" })],
      total: 2,
      hasMore: true,
    };
    const fastPage2: TeamPage = {
      items: [makeTeamDetail("d-fast-2", "disbanded", { title: "Fast Match 2" })],
      total: 2,
      hasMore: false,
    };

    const fetcher = vi
      .fn()
      .mockImplementationOnce(() => slowPromise)
      .mockImplementationOnce(async () => fastPage1)
      .mockImplementationOnce(async () => {
        throw new Error("IPC temporarily unavailable");
      })
      .mockImplementationOnce(async () => fastPage2);

    const controller = new DisbandedTeamsQueryController({ fetcher });

    const req1 = controller.fetchFirstPage("slow");
    const req2 = controller.fetchFirstPage("fast");

    const afterFast = await req2;
    expect(afterFast.items.map((d) => d.team.id)).toEqual(["d-fast-1"]);
    expect(afterFast.activeSearch).toBe("fast");

    // Resolve earlier slow request after fast request already settled: must be ignored.
    resolveSlow({
      items: [makeTeamDetail("d-stale", "disbanded", { title: "Stale Match" })],
      total: 1,
      hasMore: false,
    });
    await req1;
    expect(controller.getState().items.map((d) => d.team.id)).toEqual([
      "d-fast-1",
    ]);
    expect(controller.getState().activeSearch).toBe("fast");

    // Failed search must NOT overwrite committed activeSearch or corrupt subsequent loadMore().
    const afterError = await controller.fetchFirstPage("err");
    expect(afterError.loading).toBe(false);
    expect(afterError.items.map((d) => d.team.id)).toEqual(["d-fast-1"]);
    expect(afterError.activeSearch).toBe("fast");
    expect(afterError.hasMore).toBe(true);

    const afterLoadMore = await controller.loadMore();
    expect(fetcher).toHaveBeenLastCalledWith({
      limit: DISBANDED_TEAMS_PAGE_SIZE,
      offset: 1,
      search: "fast",
    });
    expect(afterLoadMore.items.map((d) => d.team.id)).toEqual([
      "d-fast-1",
      "d-fast-2",
    ]);
    expect(afterLoadMore.hasMore).toBe(false);
  });

  it("deduplicates merged pages, filters by memberName, and shows search when disbandedTotal > 5 or query non-empty", () => {
    const a = makeTeamDetail("d-1", "disbanded", { title: "First", updatedAt: 200 });
    const b = makeTeamDetail("d-2", "disbanded", { title: "Second", updatedAt: 150 });
    const bUpdated = makeTeamDetail("d-2", "disbanded", {
      title: "Second Updated",
      updatedAt: 150,
    });
    const c = makeTeamDetail("d-3", "disbanded", {
      title: "Third",
      memberName: "reviewer-zen",
      updatedAt: 100,
    });

    const merged = mergeDisbandedTeamsPage([a, b], [bUpdated, c], 2);
    expect(merged.map((d) => d.team.id)).toEqual(["d-1", "d-2", "d-3"]);
    expect(merged[1].team.title).toBe("Second Updated");

    expect(filterAndSortTeams([a, b, c], "ZEN").map((d) => d.team.id)).toEqual([
      "d-3",
    ]);

    expect(
      shouldShowTeamSearch({ activeCount: 2, disbandedTotal: 4, search: "" })
    ).toBe(false);
    expect(
      shouldShowTeamSearch({ activeCount: 2, disbandedTotal: 6, search: "" })
    ).toBe(true);
    expect(
      shouldShowTeamSearch({ activeCount: 1, disbandedTotal: 1, search: "dsi" })
    ).toBe(true);
  });

  it("shows loading state in TeamBoardDrawer instead of flashing teams[0] when opening an older disbanded team not yet in store", () => {
    const activeTeam = makeTeamDetail("active-1", "active", {
      title: "Unrelated Active Team",
    });

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TeamBoardDrawer, {
          teams: [activeTeam],
          activeTeamId: "old-disbanded-99",
          onSelectTeam: () => {},
          onClose: () => {},
          onInspectTask: () => {},
          onPostMessage: async () => {},
          onDisbandTeam: async () => {},
        }),
      })
    );

    expect(html).toContain("正在加载小队详情...");
    expect(html).not.toContain("Unrelated Active Team");
  });

  it("exposes restore action only for disbanded teams across card capabilities, TeamSummaryRow, and TeamBoardDrawer", () => {
    const activeTeam = makeTeamDetail("active-restore-check", "active", {
      title: "Active Team",
    });
    const disbandedTeam = makeTeamDetail("disbanded-restore-1", "disbanded", {
      title: "Disbanded Team",
    });

    expect(resolveTeamCardCapabilities(activeTeam).canRestore).toBe(false);
    expect(resolveTeamCardCapabilities(disbandedTeam).canRestore).toBe(true);

    const activeRowHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TeamSummaryRow, {
          detail: activeTeam,
          density: "popover",
          onOpenTeamBoard: () => {},
          onRestoreTeam: () => {},
        }),
      })
    );
    expect(activeRowHtml).not.toContain("team-restore-btn-active-restore-check");

    const disbandedRowHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TeamSummaryRow, {
          detail: disbandedTeam,
          density: "popover",
          onOpenTeamBoard: () => {},
          onRestoreTeam: () => {},
        }),
      })
    );
    expect(disbandedRowHtml).toContain("team-restore-btn-disbanded-restore-1");
    expect(disbandedRowHtml).toContain("恢复小队");

    const drawerHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TeamBoardDrawer, {
          teams: [disbandedTeam],
          activeTeamId: "disbanded-restore-1",
          onSelectTeam: () => {},
          onClose: () => {},
          onInspectTask: () => {},
          onPostMessage: async () => {},
          onRestoreTeam: async () => {},
          onDisbandTeam: async () => {},
        }),
      })
    );
    expect(drawerHtml).not.toContain("team-drawer-restore-btn");
    expect(drawerHtml).toContain("team-drawer-footer-restore-btn");
    expect(drawerHtml).toContain("该协作小队已解散");
  });

  it("refreshes unfilteredTotal alongside filtered results when restoring a team while searching disbanded teams", async () => {
    let unfilteredCount = 5;
    let searchItems = [
      makeTeamDetail("d-match-1", "disbanded", { title: "Alpha Squad" }),
      makeTeamDetail("d-match-2", "disbanded", { title: "Alpha Review" }),
    ];

    const controller = new DisbandedTeamsQueryController({
      pageSize: 10,
      fetcher: async ({ search }) => {
        if (!search) {
          return {
            items: searchItems.slice(0, 1),
            total: unfilteredCount,
            hasMore: unfilteredCount > 1,
          };
        }
        return {
          items: searchItems,
          total: searchItems.length,
          hasMore: false,
        };
      },
    });

    // Prime unfiltered total = 5, then search "Alpha" (2 matches, unfilteredTotal stays 5)
    await controller.fetchFirstPage("");
    expect(controller.getState().unfilteredTotal).toBe(5);

    await controller.fetchFirstPage("Alpha");
    expect(controller.getState().total).toBe(2);
    expect(controller.getState().unfilteredTotal).toBe(5);

    // Simulate restoring one matching disbanded team while keeping the "Alpha" search active
    unfilteredCount = 4;
    searchItems = [searchItems[1]];
    await controller.fetchFirstPage("Alpha", { refreshUnfilteredTotal: true });

    expect(controller.getState().items.map((x) => x.team.id)).toEqual([
      "d-match-2",
    ]);
    expect(controller.getState().total).toBe(1);
    expect(controller.getState().unfilteredTotal).toBe(4);
  });
});
