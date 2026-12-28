import { useEffect, useState } from "react";
import { RELEASES_URL } from "../i18n";

export interface LatestReleaseInfo {
  version: string;
  appleSiliconUrl: string;
  intelUrl: string;
  stars: number | null;
}

const FALLBACK_INFO: LatestReleaseInfo = {
  version: "v0.1.0",
  appleSiliconUrl: RELEASES_URL,
  intelUrl: RELEASES_URL,
  stars: null,
};

const CACHE_KEY = "baton_latest_release_v1";
const CACHE_TTL_MS = 15 * 60 * 1000; // 15 minutes
const FETCH_TIMEOUT_MS = 5000;

interface CachedRelease {
  ts: number;
  data: LatestReleaseInfo;
}

function readCachedRelease(): LatestReleaseInfo | null {
  try {
    const raw = sessionStorage.getItem(CACHE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<CachedRelease>;
    if (
      typeof parsed.ts === "number" &&
      Date.now() - parsed.ts < CACHE_TTL_MS &&
      parsed.data &&
      typeof parsed.data.version === "string"
    ) {
      return parsed.data;
    }
  } catch {
    // Ignore storage access or malformed JSON errors
  }
  return null;
}

function writeCachedRelease(data: LatestReleaseInfo): void {
  try {
    const payload: CachedRelease = { ts: Date.now(), data };
    sessionStorage.setItem(CACHE_KEY, JSON.stringify(payload));
  } catch {
    // Ignore quota or privacy mode errors
  }
}

async function fetchJsonWithTimeout<T>(
  url: string,
  signal: AbortSignal
): Promise<T | null> {
  const controller = new AbortController();
  const onParentAbort = () => controller.abort();
  signal.addEventListener("abort", onParentAbort, { once: true });
  const timer = window.setTimeout(() => controller.abort(), FETCH_TIMEOUT_MS);

  try {
    const res = await fetch(url, {
      headers: { Accept: "application/vnd.github+json" },
      signal: controller.signal,
    });
    if (!res.ok) return null;
    return (await res.json()) as T;
  } catch {
    return null;
  } finally {
    window.clearTimeout(timer);
    signal.removeEventListener("abort", onParentAbort);
  }
}

export function useLatestRelease(): LatestReleaseInfo {
  const [info, setInfo] = useState<LatestReleaseInfo>(
    () => readCachedRelease() ?? FALLBACK_INFO
  );

  useEffect(() => {
    if (readCachedRelease()) return;

    const controller = new AbortController();

    async function fetchMetadata() {
      const [relData, repoData] = await Promise.all([
        fetchJsonWithTimeout<{
          tag_name?: string;
          html_url?: string;
          assets?: Array<{ name?: string; browser_download_url?: string }>;
        }>(
          "https://api.github.com/repos/sj719045032/agent-teams/releases/latest",
          controller.signal
        ),
        fetchJsonWithTimeout<{ stargazers_count?: number }>(
          "https://api.github.com/repos/sj719045032/agent-teams",
          controller.signal
        ),
      ]);

      if (controller.signal.aborted) return;

      let version = FALLBACK_INFO.version;
      let appleSiliconUrl = RELEASES_URL;
      let intelUrl = RELEASES_URL;
      let stars: number | null = null;
      let fetchedAny = false;

      if (relData) {
        fetchedAny = true;
        if (relData.tag_name) version = relData.tag_name;
        const assets = relData.assets ?? [];
        const armDmg = assets.find(
          (a) =>
            a.name?.endsWith(".dmg") &&
            (a.name.includes("aarch64") || a.name.includes("arm64"))
        );
        const x64Dmg = assets.find(
          (a) =>
            a.name?.endsWith(".dmg") &&
            (a.name.includes("x64") || a.name.includes("x86_64"))
        );
        appleSiliconUrl =
          armDmg?.browser_download_url ?? relData.html_url ?? RELEASES_URL;
        intelUrl =
          x64Dmg?.browser_download_url ?? relData.html_url ?? RELEASES_URL;
      }

      if (repoData && typeof repoData.stargazers_count === "number") {
        fetchedAny = true;
        stars = repoData.stargazers_count;
      }

      const nextInfo: LatestReleaseInfo = {
        version,
        appleSiliconUrl,
        intelUrl,
        stars,
      };
      setInfo(nextInfo);
      if (fetchedAny) {
        writeCachedRelease(nextInfo);
      }
    }

    void fetchMetadata();
    return () => {
      controller.abort();
    };
  }, []);

  return info;
}
