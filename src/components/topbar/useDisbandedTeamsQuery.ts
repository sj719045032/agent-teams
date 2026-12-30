import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { TeamDetail, TeamPage } from "../../types";
import { api } from "../../lib/api";
import { getTeamSortRank } from "../../utils/status";

export const DISBANDED_TEAMS_PAGE_SIZE = 24;
const DISBANDED_SEARCH_DEBOUNCE_MS = 160;

export type DisbandedTeamsPageFetcher = (options: {
  limit: number;
  offset: number;
  search: string | null;
}) => Promise<TeamPage>;

export interface DisbandedTeamsQueryState {
  items: TeamDetail[];
  total: number;
  unfilteredTotal: number | null;
  hasMore: boolean;
  loading: boolean;
  loadingMore: boolean;
  loadedFromBackend: boolean;
  activeSearch: string;
}

export function createInitialDisbandedTeamsQueryState(): DisbandedTeamsQueryState {
  return {
    items: [],
    total: 0,
    unfilteredTotal: null,
    hasMore: false,
    loading: false,
    loadingMore: false,
    loadedFromBackend: false,
    activeSearch: "",
  };
}

/**
 * Shared client-side team filter & sort (matches backend search fields: title, goal, memberName).
 */
export function filterAndSortTeams(
  teams: TeamDetail[],
  search: string
): TeamDetail[] {
  const q = search.trim().toLowerCase();
  const filtered = q
    ? teams.filter(
        (item) =>
          item.team.title.toLowerCase().includes(q) ||
          item.team.goal.toLowerCase().includes(q) ||
          item.members.some((m) =>
            (m.memberName ?? "").toLowerCase().includes(q)
          )
      )
    : teams;
  return [...filtered].sort((a, b) => {
    const d = getTeamSortRank(a) - getTeamSortRank(b);
    return d !== 0 ? d : b.team.updatedAt - a.team.updatedAt;
  });
}

/**
 * Merges a paginated disbanded-team response into the current list without duplicate IDs.
 * - `offset <= 0` replaces the list (deduplicated).
 * - `offset > 0` appends unseen items and refreshes already-present items in place.
 */
export function mergeDisbandedTeamsPage(
  prevItems: TeamDetail[],
  pageItems: TeamDetail[],
  offset: number
): TeamDetail[] {
  if (offset <= 0) {
    const seen = new Set<string>();
    const out: TeamDetail[] = [];
    for (const item of pageItems) {
      if (seen.has(item.team.id)) continue;
      seen.add(item.team.id);
      out.push(item);
    }
    return out;
  }

  const indexById = new Map<string, number>();
  const out = prevItems.slice();
  out.forEach((item, idx) => indexById.set(item.team.id, idx));

  for (const item of pageItems) {
    const existingIdx = indexById.get(item.team.id);
    if (existingIdx !== undefined) {
      out[existingIdx] = item;
    } else {
      indexById.set(item.team.id, out.length);
      out.push(item);
    }
  }
  return out;
}

export function shouldShowTeamSearch(params: {
  activeCount: number;
  disbandedTotal: number;
  search: string;
}): boolean {
  return (
    params.activeCount > 5 ||
    params.disbandedTotal > 5 ||
    params.search.trim().length > 0
  );
}

/**
 * Pure async state controller for backend-paginated & searchable disbanded teams.
 * Guards against out-of-order responses with a monotonic sequence token.
 */
export class DisbandedTeamsQueryController {
  private state: DisbandedTeamsQueryState =
    createInitialDisbandedTeamsQueryState();
  private requestSeq = 0;
  private readonly fetcher: DisbandedTeamsPageFetcher;
  private readonly pageSize: number;
  private readonly onChange: (next: DisbandedTeamsQueryState) => void;

  constructor(options: {
    fetcher: DisbandedTeamsPageFetcher;
    pageSize?: number;
    onChange?: (next: DisbandedTeamsQueryState) => void;
  }) {
    this.fetcher = options.fetcher;
    this.pageSize = Math.max(1, options.pageSize ?? DISBANDED_TEAMS_PAGE_SIZE);
    this.onChange = options.onChange ?? (() => {});
  }

  getState(): DisbandedTeamsQueryState {
    return this.state;
  }

  private setState(
    updater: (prev: DisbandedTeamsQueryState) => DisbandedTeamsQueryState
  ) {
    this.state = updater(this.state);
    this.onChange(this.state);
  }

  async fetchFirstPage(
    search: string,
    options?: { refreshUnfilteredTotal?: boolean }
  ): Promise<DisbandedTeamsQueryState> {
    const normalized = search.trim();
    const seq = ++this.requestSeq;
    const shouldRefreshUnfiltered =
      Boolean(normalized) && Boolean(options?.refreshUnfilteredTotal);
    this.setState((prev) => ({
      ...prev,
      loading: true,
      loadingMore: false,
    }));

    try {
      const [page, unfilteredPage] = await Promise.all([
        this.fetcher({
          limit: this.pageSize,
          offset: 0,
          search: normalized || null,
        }),
        shouldRefreshUnfiltered
          ? this.fetcher({
              limit: 1,
              offset: 0,
              search: null,
            }).catch(() => null)
          : Promise.resolve(null),
      ]);
      if (seq !== this.requestSeq) {
        return this.state;
      }
      const merged = mergeDisbandedTeamsPage([], page.items, 0);
      this.setState((prev) => ({
        ...prev,
        items: merged,
        total: page.total,
        unfilteredTotal: !normalized
          ? page.total
          : unfilteredPage
          ? unfilteredPage.total
          : prev.unfilteredTotal,
        hasMore: page.hasMore,
        loading: false,
        loadingMore: false,
        loadedFromBackend: true,
        activeSearch: normalized,
      }));
    } catch {
      if (seq === this.requestSeq) {
        this.setState((prev) => ({
          ...prev,
          loading: false,
          loadingMore: false,
        }));
      }
    }
    return this.state;
  }

  async loadMore(): Promise<DisbandedTeamsQueryState> {
    if (this.state.loading || this.state.loadingMore || !this.state.hasMore) {
      return this.state;
    }
    const search = this.state.activeSearch;
    const offset = this.state.items.length;
    const seq = ++this.requestSeq;
    this.setState((prev) => ({
      ...prev,
      loadingMore: true,
    }));

    try {
      const page = await this.fetcher({
        limit: this.pageSize,
        offset,
        search: search || null,
      });
      if (seq !== this.requestSeq) {
        return this.state;
      }
      this.setState((prev) => {
        const merged = mergeDisbandedTeamsPage(prev.items, page.items, offset);
        return {
          ...prev,
          items: merged,
          total: page.total,
          unfilteredTotal: search ? prev.unfilteredTotal : page.total,
          hasMore: page.hasMore && page.items.length > 0,
          loading: false,
          loadingMore: false,
          loadedFromBackend: true,
        };
      });
    } catch {
      if (seq === this.requestSeq) {
        this.setState((prev) => ({
          ...prev,
          loadingMore: false,
        }));
      }
    }
    return this.state;
  }

  cancelPending() {
    this.requestSeq += 1;
  }
}

export function useDisbandedTeamsQuery(params: {
  isOpen: boolean;
  teamFilter: "active" | "disbanded";
  search: string;
  fallbackDisbandedTeams: TeamDetail[];
  activeTeamsCount?: number;
  fetcher?: DisbandedTeamsPageFetcher;
}) {
  const {
    isOpen,
    teamFilter,
    search,
    fallbackDisbandedTeams,
    activeTeamsCount = 0,
    fetcher,
  } = params;
  const [queryState, setQueryState] = useState<DisbandedTeamsQueryState>(
    createInitialDisbandedTeamsQueryState
  );

  const fetcherRef = useRef<DisbandedTeamsPageFetcher | undefined>(fetcher);
  fetcherRef.current = fetcher;

  const controllerRef = useRef<DisbandedTeamsQueryController | null>(null);
  if (!controllerRef.current) {
    controllerRef.current = new DisbandedTeamsQueryController({
      fetcher: (opts) =>
        fetcherRef.current
          ? fetcherRef.current(opts)
          : api.listDisbandedTeams({
              limit: opts.limit,
              offset: opts.offset,
              search: opts.search,
            }),
      pageSize: DISBANDED_TEAMS_PAGE_SIZE,
      onChange: setQueryState,
    });
  }

  const disbandedVersionKey = useMemo(() => {
    const head = fallbackDisbandedTeams[0];
    return `${activeTeamsCount}:${fallbackDisbandedTeams.length}:${head?.team.id ?? ""}:${head?.team.updatedAt ?? 0}`;
  }, [activeTeamsCount, fallbackDisbandedTeams]);

  const effectiveSearch = teamFilter === "disbanded" ? search.trim() : "";
  const prevTeamFilterRef = useRef<"active" | "disbanded">(teamFilter);
  const lastFetchedVersionRef = useRef<string | null>(null);

  useEffect(() => {
    const controller = controllerRef.current;
    const switchedTab = prevTeamFilterRef.current !== teamFilter;
    prevTeamFilterRef.current = teamFilter;
    if (!controller || !isOpen) return;

    const currentState = controller.getState();
    const versionChanged = lastFetchedVersionRef.current !== disbandedVersionKey;

    if (teamFilter === "active") {
      // Lazy-load disbanded teams only when the user actually visits the "disbanded" tab,
      // eliminating repeated full-page IPC fetches during rapid disbanding on the active tab.
      // When the fallback disbanded snapshot changes while on the active tab, mark any previously
      // fetched page stale so switching to "disbanded" fetches fresh results immediately.
      if (versionChanged && currentState.loadedFromBackend) {
        lastFetchedVersionRef.current = null;
      }
      return;
    }

    const searchChanged =
      !currentState.loadedFromBackend ||
      currentState.activeSearch !== effectiveSearch;
    if (!versionChanged && !searchChanged) {
      return;
    }

    const refreshUnfilteredTotal =
      versionChanged && effectiveSearch.length > 0;
    const shouldDebounce =
      !switchedTab && searchChanged && effectiveSearch.length > 0;
    if (shouldDebounce) {
      const timer = setTimeout(() => {
        lastFetchedVersionRef.current = disbandedVersionKey;
        void controller.fetchFirstPage(effectiveSearch, {
          refreshUnfilteredTotal,
        });
      }, DISBANDED_SEARCH_DEBOUNCE_MS);
      return () => clearTimeout(timer);
    }

    lastFetchedVersionRef.current = disbandedVersionKey;
    void controller.fetchFirstPage(effectiveSearch, {
      refreshUnfilteredTotal,
    });
  }, [isOpen, teamFilter, effectiveSearch, disbandedVersionKey]);

  useEffect(() => {
    return () => {
      controllerRef.current?.cancelPending();
    };
  }, []);

  const loadMore = useCallback(() => {
    void controllerRef.current?.loadMore();
  }, []);

  const disbandedTeams = useMemo(() => {
    if (queryState.loadedFromBackend) {
      return queryState.items;
    }
    return filterAndSortTeams(fallbackDisbandedTeams, search);
  }, [queryState.loadedFromBackend, queryState.items, fallbackDisbandedTeams, search]);

  const disbandedTabCount =
    fallbackDisbandedTeams.length < DISBANDED_TEAMS_PAGE_SIZE
      ? lastFetchedVersionRef.current === disbandedVersionKey &&
        queryState.unfilteredTotal !== null
        ? queryState.unfilteredTotal
        : fallbackDisbandedTeams.length
      : Math.max(queryState.unfilteredTotal ?? 0, fallbackDisbandedTeams.length);

  return {
    disbandedTeams,
    disbandedTabCount,
    disbandedMatchedTotal: queryState.loadedFromBackend
      ? queryState.total
      : disbandedTeams.length,
    hasMoreDisbanded: queryState.loadedFromBackend && queryState.hasMore,
    loadingDisbanded: queryState.loading,
    loadingMoreDisbanded: queryState.loadingMore,
    loadMoreDisbanded: loadMore,
  };
}
