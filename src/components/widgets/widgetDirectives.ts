export interface NextActionChip {
  label: string;
  prompt: string;
  send: boolean;
}

export interface UiCardSpec {
  type: string;
  [key: string]: unknown;
}

export interface ParsedMessageDirectives {
  cleanText: string;
  cards: UiCardSpec[];
  actions: NextActionChip[];
}

const SINGLETON_CARD_TYPES = new Set(["tasks", "projects", "repos"]);
const DIRECTIVE_PREFIXES = ["<ui_cards", "<next_actions"];

export const REGISTERED_WIDGET_TYPES = new Set(["tasks", "projects", "repos"]);

export function isRegisteredWidgetType(type: string): boolean {
  return REGISTERED_WIDGET_TYPES.has(type.trim());
}

/**
 * Unified message directive parser:
 * - Extracts and strips both `<ui_cards>[...]</ui_cards>` and `<next_actions>[...]</next_actions>`
 * - Protects streaming output from flashing incomplete/partial tag prefixes (e.g. `<`, `<ui_`, `<next_`)
 */
export function parseMessageDirectives(raw: string): ParsedMessageDirectives {
  const cards: UiCardSpec[] = [];
  const seenSingleton = new Set<string>();

  const cardRe = /<ui_cards>\s*([\s\S]*?)\s*<\/ui_cards>/gi;
  let match: RegExpExecArray | null;
  while ((match = cardRe.exec(raw)) !== null) {
    try {
      const parsed = JSON.parse(match[1].trim());
      const items = Array.isArray(parsed) ? parsed : [parsed];
      for (const item of items) {
        if (
          item &&
          typeof item === "object" &&
          typeof (item as Record<string, unknown>).type === "string"
        ) {
          const cardType = ((item as Record<string, unknown>).type as string).trim();
          if (!cardType) continue;
          if (SINGLETON_CARD_TYPES.has(cardType)) {
            if (seenSingleton.has(cardType)) continue;
            seenSingleton.add(cardType);
          }
          cards.push({ ...(item as Record<string, unknown>), type: cardType });
        }
      }
    } catch {
      // Ignore malformed JSON blocks safely
    }
  }

  let actions: NextActionChip[] = [];
  const actionRe = /<next_actions>\s*([\s\S]*?)\s*<\/next_actions>/gi;
  while ((match = actionRe.exec(raw)) !== null) {
    try {
      const parsed = JSON.parse(match[1].trim());
      if (Array.isArray(parsed)) {
        actions = parsed
          .filter(
            (x) =>
              x &&
              typeof x.label === "string" &&
              typeof x.prompt === "string" &&
              x.label.trim() &&
              x.prompt.trim()
          )
          .slice(0, 3)
          .map((x) => ({
            label: x.label.trim().slice(0, 20),
            prompt: x.prompt.trim(),
            send: x.send !== false,
          }));
      }
    } catch {
      // Ignore malformed JSON blocks safely
    }
  }

  const fencedCardRe =
    /```[a-zA-Z0-9_-]*[ \t]*\r?\n[ \t]*<ui_cards>\s*[\s\S]*?\s*<\/ui_cards>[ \t]*\r?\n[ \t]*```/gi;
  const fencedActionRe =
    /```[a-zA-Z0-9_-]*[ \t]*\r?\n[ \t]*<next_actions>\s*[\s\S]*?\s*<\/next_actions>[ \t]*\r?\n[ \t]*```/gi;

  let cleanText = raw
    .replace(fencedCardRe, "")
    .replace(fencedActionRe, "")
    .replace(cardRe, "")
    .replace(actionRe, "");

  // Hide incomplete unclosed `<ui_cards...` or `<next_actions...` during streaming
  const lower = cleanText.toLowerCase();
  let cutIdx = -1;
  for (const prefix of DIRECTIVE_PREFIXES) {
    const idx = lower.lastIndexOf(prefix);
    if (idx !== -1 && (cutIdx === -1 || idx < cutIdx)) {
      cutIdx = idx;
    }
  }
  if (cutIdx !== -1) {
    cleanText = cleanText.slice(0, cutIdx);
  } else {
    // Also guard partial tag prefix at very end (e.g. `<`, `<u`, `<ui_`, `<n`, `<next_`)
    const lastLt = cleanText.lastIndexOf("<");
    if (lastLt !== -1) {
      const tail = cleanText.slice(lastLt).toLowerCase();
      if (
        DIRECTIVE_PREFIXES.some(
          (p) => tail.length < p.length && p.startsWith(tail)
        )
      ) {
        cleanText = cleanText.slice(0, lastLt);
      }
    }
  }

  return {
    cleanText: cleanText.trimEnd(),
    cards,
    actions,
  };
}

/**
 * Declarative lifecycle policy per widget type:
 * - `"live-singleton"`: global live state view (`tasks`, `projects`).
 *   Only the most recent occurrence in the conversation mounts the live interactive
 *   widget; older occurrences collapse into a zero-subscription static stub so
 *   high-frequency task updates never cause O(N) duplicate re-renders.
 * - `"snapshot"`: point-in-time immutable payload (`repos`).
 */
export type WidgetLifecycle = "live-singleton" | "snapshot";

export const WIDGET_LIFECYCLE_BY_TYPE: Record<string, WidgetLifecycle> = {
  tasks: "live-singleton",
  projects: "live-singleton",
  repos: "snapshot",
};

export function getWidgetLifecycle(type: string): WidgetLifecycle {
  return WIDGET_LIFECYCLE_BY_TYPE[type] ?? "snapshot";
}

/**
 * Computes, for every `"live-singleton"` widget type present in `messages`,
 * the ID of the latest message that actually renders the live mounted view.
 */
export function computeLatestSingletonOwners(
  messages: ReadonlyArray<{
    id: string;
    role: string;
    content: string;
    relatedTaskIds?: ReadonlyArray<string>;
  }>
): Record<string, string> {
  const owners: Record<string, string> = {};
  for (let i = messages.length - 1; i >= 0; i--) {
    const m = messages[i];
    if (m.role === "user") continue;
    if (!m.content.toLowerCase().includes("<ui_cards>")) continue;
    const { cards } = parseMessageDirectives(m.content);
    const suppressesTasksCard =
      m.role === "system_event" || (m.relatedTaskIds?.length ?? 0) > 0;
    for (const card of cards) {
      if (!isRegisteredWidgetType(card.type)) continue;
      if (card.type === "tasks" && suppressesTasksCard) continue;
      if (
        getWidgetLifecycle(card.type) === "live-singleton" &&
        !(card.type in owners)
      ) {
        owners[card.type] = m.id;
      }
    }
  }
  return owners;
}

