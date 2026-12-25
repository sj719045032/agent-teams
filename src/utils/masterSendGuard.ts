/**
 * Pure, deterministic client-side send idempotency & double-submit guard for Master messages.
 *
 * Prevents:
 * 1. Synchronous double-Enter / double-click / multi-entry concurrent sends before React flushes `sending=true`.
 * 2. Rapid duplicate submissions of identical `(text, attachmentIds, skillId)` within `dedupWindowMs`.
 * 3. Generates a stable `clientMessageId` per accepted send attempt so backend SQLite idempotency
 *    can safely deduplicate across IPC retries or staggered dev-mode reconnects.
 */

export const DEFAULT_MASTER_SEND_DEDUP_WINDOW_MS = 3_000;

export interface MasterSendGuardOptions {
  dedupWindowMs?: number;
  now?: () => number;
  generateId?: () => string;
}

export interface MasterSendAttempt {
  clientMessageId: string;
  fingerprint: string;
  finish: (succeeded: boolean) => void;
}

export interface MasterSendGuard {
  begin: (
    text: string,
    attachmentIds: ReadonlyArray<string>,
    skillId?: string | null
  ) => MasterSendAttempt | null;
  isInFlight: () => boolean;
  reset: () => void;
}

let fallbackSeq = 0;

export function createClientMessageId(): string {
  if (
    typeof crypto !== "undefined" &&
    typeof crypto.randomUUID === "function"
  ) {
    return crypto.randomUUID();
  }
  fallbackSeq += 1;
  return `cmid-${Date.now().toString(36)}-${fallbackSeq.toString(36)}-${Math.random()
    .toString(36)
    .slice(2, 8)}`;
}

export function buildMasterMessageFingerprint(
  text: string,
  attachmentIds: ReadonlyArray<string>,
  skillId?: string | null
): string {
  const normalizedText = text.trim();
  const normalizedSkill = (skillId ?? "").trim().toLowerCase();
  const normalizedAtts = Array.from(
    new Set(attachmentIds.map((id) => id.trim()).filter(Boolean))
  ).sort();
  return `${normalizedSkill}::${normalizedText}::${normalizedAtts.join(",")}`;
}

export function createMasterSendGuard(
  options: MasterSendGuardOptions = {}
): MasterSendGuard {
  const dedupWindowMs =
    options.dedupWindowMs ?? DEFAULT_MASTER_SEND_DEDUP_WINDOW_MS;
  const now = options.now ?? (() => Date.now());
  const generateId = options.generateId ?? createClientMessageId;

  let activeToken: symbol | null = null;
  let lastCompleted: { fingerprint: string; at: number } | null = null;

  const begin = (
    text: string,
    attachmentIds: ReadonlyArray<string>,
    skillId?: string | null
  ): MasterSendAttempt | null => {
    if (activeToken !== null) {
      return null;
    }

    const fingerprint = buildMasterMessageFingerprint(
      text,
      attachmentIds,
      skillId
    );
    const ts = now();
    if (
      lastCompleted &&
      lastCompleted.fingerprint === fingerprint &&
      ts - lastCompleted.at >= 0 &&
      ts - lastCompleted.at < dedupWindowMs
    ) {
      return null;
    }

    const token = Symbol("master-send");
    activeToken = token;
    let finished = false;

    return {
      clientMessageId: generateId(),
      fingerprint,
      finish: (succeeded: boolean) => {
        if (finished) return;
        finished = true;
        if (activeToken === token) {
          activeToken = null;
        }
        if (succeeded) {
          lastCompleted = { fingerprint, at: now() };
        }
      },
    };
  };

  return {
    begin,
    isInFlight: () => activeToken !== null,
    reset: () => {
      activeToken = null;
      lastCompleted = null;
    },
  };
}
