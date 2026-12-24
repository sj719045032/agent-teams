import type { ModelInfo } from "../types";
import type { DarkSelectOption } from "../components/DarkSelect";
import { normalizeProviderId } from "./registry";

export const REASONING_EFFORT_ORDER = [
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
] as const;

export type ReasoningEffort = (typeof REASONING_EFFORT_ORDER)[number];

export const REASONING_EFFORT_LABELS: Record<ReasoningEffort, string> = {
  low: "Low",
  medium: "Medium",
  high: "High",
  xhigh: "XHigh",
  max: "Max",
};

const VALID_EFFORT_SET = new Set<string>(REASONING_EFFORT_ORDER);

export interface GroupedModelFamily {
  baseId: string;
  baseLabel: string;
  /** For agy: maps effort -> concrete model ID (e.g. "low" -> "gemini-4-hydrogen-low"). */
  variants: Record<string, string>;
  /** Ordered effort levels supported by this model family. */
  efforts: ReasoningEffort[];
  /** Direct model ID when no effort suffix variants exist. */
  standaloneId?: string;
}

const AGY_ID_EFFORT_RE = /^(.*)-(low|medium|high|xhigh|max)$/i;
const AGY_LABEL_EFFORT_RE = /\s*\((Low|Medium|High|XHigh|Max)\)\s*$/i;

function sortEfforts(efforts: Iterable<string>): ReasoningEffort[] {
  const present = new Set(
    Array.from(efforts, (e) => e.toLowerCase()).filter((e) =>
      VALID_EFFORT_SET.has(e)
    )
  );
  return REASONING_EFFORT_ORDER.filter((e) => present.has(e));
}

/**
 * Groups raw CLI models into compact Base Model families + Reasoning Effort tiers.
 *
 * - `agy`: collapses `gemini-4-hydrogen-low/medium/high/xhigh` into a single
 *   `Gemini Hydrogen` entry with effort options `Low / Medium / High / XHigh`.
 * - `codex` & `claude`: exposes each discovered model with standard CLI effort
 *   tiers (`Low / Medium / High / XHigh / Max`, encoded as `<model>@<effort>`).
 */
export function groupModelsByBase(
  providerId: string | undefined,
  models: ModelInfo[]
): GroupedModelFamily[] {
  const pid = normalizeProviderId(providerId);

  if (pid !== "agy") {
    return models.map((m) => ({
      baseId: m.id,
      baseLabel: m.label,
      variants: {},
      efforts: [...REASONING_EFFORT_ORDER],
      standaloneId: m.id,
    }));
  }

  const familyOrder: string[] = [];
  const familyMap = new Map<
    string,
    {
      baseId: string;
      baseLabel: string;
      variants: Record<string, string>;
      standaloneId?: string;
    }
  >();

  for (const m of models) {
    const match = m.id.match(AGY_ID_EFFORT_RE);
    if (match) {
      const baseId = match[1];
      const effort = match[2].toLowerCase();
      const baseLabel = m.label.replace(AGY_LABEL_EFFORT_RE, "").trim() || baseId;
      let entry = familyMap.get(baseId);
      if (!entry) {
        entry = { baseId, baseLabel, variants: {} };
        familyMap.set(baseId, entry);
        familyOrder.push(baseId);
      }
      entry.variants[effort] = m.id;
    } else {
      let entry = familyMap.get(m.id);
      if (!entry) {
        entry = {
          baseId: m.id,
          baseLabel: m.label,
          variants: {},
          standaloneId: m.id,
        };
        familyMap.set(m.id, entry);
        familyOrder.push(m.id);
      } else {
        entry.standaloneId = m.id;
      }
    }
  }

  return familyOrder.map((baseId) => {
    const entry = familyMap.get(baseId)!;
    return {
      baseId: entry.baseId,
      baseLabel: entry.baseLabel,
      variants: entry.variants,
      efforts: sortEfforts(Object.keys(entry.variants)),
      standaloneId: entry.standaloneId,
    };
  });
}

export function parseSelectedModelEffort(
  providerId: string | undefined,
  value: string,
  families: GroupedModelFamily[]
): { baseId: string; effort: string } {
  const pid = normalizeProviderId(providerId);
  const trimmed = (value || "").trim();
  if (!trimmed) {
    return { baseId: "", effort: "" };
  }

  if (pid === "agy") {
    for (const fam of families) {
      for (const [eff, fullId] of Object.entries(fam.variants)) {
        if (fullId === trimmed) {
          return { baseId: fam.baseId, effort: eff };
        }
      }
      if (fam.standaloneId === trimmed || fam.baseId === trimmed) {
        return { baseId: fam.baseId, effort: "" };
      }
    }
    const match = trimmed.match(AGY_ID_EFFORT_RE);
    if (match) {
      return { baseId: match[1], effort: match[2].toLowerCase() };
    }
    return { baseId: trimmed, effort: "" };
  }

  const atIdx = trimmed.lastIndexOf("@");
  if (atIdx >= 0) {
    const suffix = trimmed.slice(atIdx + 1).toLowerCase();
    if (VALID_EFFORT_SET.has(suffix)) {
      return { baseId: trimmed.slice(0, atIdx).trim(), effort: suffix };
    }
  }
  return { baseId: trimmed, effort: "" };
}

export function composeModelEffort(
  providerId: string | undefined,
  baseId: string,
  effort: string,
  families: GroupedModelFamily[]
): string {
  const pid = normalizeProviderId(providerId);
  const cleanBase = baseId.trim();
  const cleanEffort = effort.trim().toLowerCase();

  if (pid === "agy") {
    if (!cleanBase) return "";
    const fam = families.find((f) => f.baseId === cleanBase);
    if (!fam) {
      return cleanEffort && VALID_EFFORT_SET.has(cleanEffort)
        ? `${cleanBase}-${cleanEffort}`
        : cleanBase;
    }
    if (cleanEffort && fam.variants[cleanEffort]) {
      return fam.variants[cleanEffort];
    }
    if (fam.efforts.length > 0) {
      // Pick sensible default effort when switching to a family that lacks the previous effort
      const preferred: ReasoningEffort[] = [
        "medium",
        "low",
        "high",
        "xhigh",
        "max",
      ];
      for (const p of preferred) {
        if (fam.variants[p]) return fam.variants[p];
      }
      return fam.variants[fam.efforts[0]];
    }
    return fam.standaloneId || fam.baseId;
  }

  if (!cleanEffort || !VALID_EFFORT_SET.has(cleanEffort)) {
    return cleanBase;
  }
  return cleanBase ? `${cleanBase}@${cleanEffort}` : `@${cleanEffort}`;
}

export function buildGroupedModelOptions(
  families: GroupedModelFamily[],
  currentBaseId: string,
  defaultLabel: string
): DarkSelectOption[] {
  const opts: DarkSelectOption[] = [
    { value: "", label: defaultLabel },
    ...families.map((f) => ({ value: f.baseId, label: f.baseLabel })),
  ];
  if (currentBaseId && !opts.some((o) => o.value === currentBaseId)) {
    opts.push({ value: currentBaseId, label: currentBaseId });
  }
  return opts;
}

export function buildEffortOptions(
  providerId: string | undefined,
  baseId: string,
  families: GroupedModelFamily[],
  defaultEffortLabel: string
): DarkSelectOption[] {
  const pid = normalizeProviderId(providerId);

  if (pid === "agy") {
    if (!baseId) return [];
    const fam = families.find((f) => f.baseId === baseId);
    if (!fam || fam.efforts.length === 0) return [];
    return fam.efforts.map((eff) => ({
      value: eff,
      label: REASONING_EFFORT_LABELS[eff],
    }));
  }

  return [
    { value: "", label: defaultEffortLabel },
    ...REASONING_EFFORT_ORDER.map((eff) => ({
      value: eff,
      label: REASONING_EFFORT_LABELS[eff],
    })),
  ];
}
