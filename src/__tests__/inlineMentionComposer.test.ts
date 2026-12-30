import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { MasterComposer } from "../components/MasterComposer";
import {
  applyPrefillToSegments,
  deleteBackwardAtSelection,
  deleteForwardAtSelection,
  deleteRange,
  extractSelectedSegments,
  findActiveTrigger,
  getDocumentLength,
  getDocumentMentions,
  insertAtTriggerAtSelection,
  insertMentionAtRange,
  insertSlashTrigger,
  insertTextAtRange,
  isDocumentEmpty,
  refreshSegmentsFromEntities,
  removeMentionAtSegmentIndex,
  removeMentionByKeyFromSegments,
  segmentsFromLegacyDraft,
  serializeComposerSegments,
  type ComposerSegment,
} from "../components/composer/composerDocument";
import {
  isComposerDraftEmpty,
  resolveRestorableDraftOnCancel,
} from "../components/composer/composerDraft";
import {
  hasNonCanonicalDomNodes,
  parseClipboardSegments,
  patchMentionChipsInDom,
  readEditorDomState,
  reconcileTrailingSentinelBr,
  setEditorDomSelection,
  writeEditorDomState,
  type InlineChipLabels,
} from "../components/composer/inlineEditorDom";
import {
  POST_COMPOSITION_ENTER_WINDOW_MS,
  classifyImeKeyDown,
  shouldClearPendingCompositionEndOnKeyUp,
} from "../components/composer/imeEnterGuard";
import {
  extractRelatedEntityIds,
  mentionKey,
  parseUserMessageContent,
  projectToMention,
  serializeComposerMentions,
  taskToMention,
  teamToMention,
  tokenizeUserMessageBody,
  type ComposerMention,
} from "../components/composer/mentionHelpers";
import type { Project, SkillDef, Task, TeamDetail } from "../types";

const PROJECTS: Project[] = [
  {
    id: "proj-1",
    name: "agent-teams",
    path: "/repo/agent-teams",
    description: "Multi-agent orchestrator",
    defaultMode: "turbo",
    initScript: null,
    defaultInstructions: "",
    createdAt: 1000,
  },
  {
    id: "proj-2",
    name: "My App Space",
    path: "/repo/my-app-space",
    description: "Project with spaces",
    defaultMode: "auto",
    initScript: null,
    defaultInstructions: "",
    createdAt: 2000,
  },
];

const TASKS: Task[] = [
  {
    id: "task-1",
    projectId: "proj-1",
    projectName: "agent-teams",
    prompt: "fix auth",
    title: "修复鉴权中间件",
    status: "running",
    mode: "auto",
    model: "gemini-4-hydrogen-low",
    provider: "agy",
    isolationType: "worktree",
    workdir: "/tmp/wt",
    branchName: "feat/auth",
    baseBranch: "main",
    agyConversationId: null,
    latestStepText: "",
    finalSummary: null,
    errorMessage: null,
    waitingReason: null,
    totalTokens: 0,
    diffFilesCount: 0,
    diffAdditions: 0,
    diffDeletions: 0,
    teamId: null,
    lastActivityAt: 5000,
    createdAt: 1000,
    updatedAt: 1000,
  },
];

const TEAMS: TeamDetail[] = [
  {
    team: {
      id: "team-1",
      title: "代码审计小队",
      goal: "审计安全问题",
      status: "active",
      maxHandoffRounds: 8,
      handoffRoundsUsed: 1,
      createdAt: 1000,
      updatedAt: 3000,
    },
    members: [],
    messages: [],
  },
];

const SKILLS: SkillDef[] = [
  {
    id: "audit",
    cmd: "/audit",
    label: "代码审计",
    desc: "深度代码审查",
    placeholder: "输入审计范围",
    icon: "shield",
    category: "inspect",
    categoryLabel: "审查",
    aliases: ["audit", "review"],
    requiresTarget: true,
    autoSend: false,
    executionMode: "playbook",
    source: "builtin",
    target: "master",
    projectName: null,
    directAction: null,
    promptSeed: null,
  },
];

const M_PROJ = projectToMention(PROJECTS[0]);
const M_PROJ_SPACE = projectToMention(PROJECTS[1]);
const M_TASK = taskToMention(TASKS[0]);
const M_TEAM = teamToMention(TEAMS[0]);

describe("composerDocument inline mention editing", () => {
  it("detects @ triggers at arbitrary cursor positions without false positives on emails or scoped paths", () => {
    // At start
    expect(findActiveTrigger([{ kind: "text", text: "@ag" }], 3, null)).toEqual({
      mode: "mention",
      query: "ag",
      start: 0,
      end: 3,
    });

    // Mid-sentence cursor before trailing text
    const mid: ComposerSegment[] = [
      { kind: "text", text: "请对比 " },
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: " 和 @修 的实现" },
    ];
    // Offsets: "请对比 "(4) + [chip](1) + " 和 @修"(5) => caret at 10
    expect(findActiveTrigger(mid, 10, null)).toEqual({
      mode: "mention",
      query: "修",
      start: 8,
      end: 10,
    });

    // Directly after a mention chip without space
    const afterChip: ComposerSegment[] = [
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: "@team" },
    ];
    expect(findActiveTrigger(afterChip, 6, null)).toEqual({
      mode: "mention",
      query: "team",
      start: 1,
      end: 6,
    });

    // Directly after CJK character or opening parenthesis
    expect(
      findActiveTrigger([{ kind: "text", text: "请看@agent" }], 8, null)
    ).toEqual({
      mode: "mention",
      query: "agent",
      start: 2,
      end: 8,
    });
    expect(
      findActiveTrigger([{ kind: "text", text: "(@agent" }], 7, null)
    ).toEqual({
      mode: "mention",
      query: "agent",
      start: 1,
      end: 7,
    });

    // Emails & scoped npm paths must NOT trigger
    expect(
      findActiveTrigger([{ kind: "text", text: "dev@agent-teams.io" }], 18, null)
    ).toBeNull();
    expect(
      findActiveTrigger([{ kind: "text", text: "node_modules/@types" }], 19, null)
    ).toBeNull();

    // Slash trigger works when no skill is mounted — both on empty doc and alongside existing mention chips
    expect(findActiveTrigger([{ kind: "text", text: "/au" }], 3, null)).toEqual({
      mode: "slash",
      query: "au",
      start: 0,
      end: 3,
    });
    expect(
      findActiveTrigger([{ kind: "text", text: "/au" }], 3, SKILLS[0])
    ).toBeNull();
    expect(
      findActiveTrigger(
        [
          { kind: "mention", mention: M_PROJ },
          { kind: "text", text: " /au" },
        ],
        5,
        null
      )
    ).toEqual({
      mode: "slash",
      query: "au",
      start: 2,
      end: 5,
    });
    expect(
      findActiveTrigger(
        [
          { kind: "mention", mention: M_PROJ },
          { kind: "text", text: "/au" },
        ],
        4,
        null
      )
    ).toEqual({
      mode: "slash",
      query: "au",
      start: 1,
      end: 4,
    });
    expect(
      findActiveTrigger(
        [
          { kind: "text", text: "/au " },
          { kind: "mention", mention: M_PROJ },
        ],
        3,
        null
      )
    ).toEqual({
      mode: "slash",
      query: "au",
      start: 0,
      end: 3,
    });
    // Must NOT trigger slash when prose or file paths exist alongside mentions
    expect(
      findActiveTrigger(
        [
          { kind: "mention", mention: M_PROJ },
          { kind: "text", text: " 检查 src/a.ts" },
        ],
        13,
        null
      )
    ).toBeNull();
    expect(
      findActiveTrigger(
        [
          { kind: "mention", mention: M_PROJ },
          { kind: "text", text: " /audit extra" },
        ],
        8,
        null
      )
    ).toBeNull();
    expect(
      findActiveTrigger([{ kind: "text", text: "/Users/dev/foo" }], 14, null)
    ).toBeNull();
  });

  it("preserves existing @ mention chips when triggering or applying / slash commands", () => {
    // Toolbar `/` on empty doc inserts `/`
    expect(insertSlashTrigger([])).toEqual({
      segments: [{ kind: "text", text: "/" }],
      cursor: 1,
    });

    // Toolbar `/` with existing mentions keeps all chips and opens slash palette immediately
    const withChips = insertSlashTrigger([
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: " " },
      { kind: "mention", mention: M_TASK },
    ]);
    expect(withChips.segments).toEqual([
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: " " },
      { kind: "mention", mention: M_TASK },
      { kind: "text", text: " /" },
    ]);
    const slashTrigger = findActiveTrigger(
      withChips.segments,
      withChips.cursor,
      null
    );
    expect(slashTrigger).toEqual({
      mode: "slash",
      query: "",
      start: 4,
      end: 5,
    });

    // Stripping only the slash trigger range preserves the mounted mention chips
    const stripped = deleteRange(
      withChips.segments,
      slashTrigger!.start,
      slashTrigger!.end
    );
    expect(getDocumentMentions(stripped.segments)).toEqual([M_PROJ, M_TASK]);
  });

  it("inserts inline mentions at cursor, preserves surrounding text, and adds smart trailing space", () => {
    // At end of input: adds trailing space so typing continues smoothly
    const atEnd = insertMentionAtRange(
      [{ kind: "text", text: "帮我检查 @ag" }],
      5,
      8,
      M_PROJ
    );
    expect(atEnd.segments).toEqual([
      { kind: "text", text: "帮我检查 " },
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: " " },
    ]);
    expect(atEnd.cursor).toBe(7);

    // Mid-sentence before existing space: does NOT duplicate space
    const beforeSpace = insertMentionAtRange(
      [{ kind: "text", text: "请看 @ag 的代码" }],
      3,
      6,
      M_PROJ
    );
    expect(beforeSpace.segments).toEqual([
      { kind: "text", text: "请看 " },
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: " 的代码" },
    ]);
    expect(beforeSpace.cursor).toBe(4);

    // Mid-sentence before Chinese punctuation: does NOT insert space before comma
    const beforeComma = insertMentionAtRange(
      [{ kind: "text", text: "联动 @ag，再查一下" }],
      3,
      6,
      M_PROJ
    );
    expect(beforeComma.segments).toEqual([
      { kind: "text", text: "联动 " },
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: "，再查一下" },
    ]);
    expect(beforeComma.cursor).toBe(4);
  });

  it("supports atomic whole-chip Backspace, Forward Delete, range deletion, and inline chip removal", () => {
    const doc: ComposerSegment[] = [
      { kind: "text", text: "请看 " },
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: " 和 " },
      { kind: "mention", mention: M_TASK },
    ];
    // Offsets: "请看 "(0..3), M_PROJ(3..4), " 和 "(4..7), M_TASK(7..8)

    // Caret right after M_PROJ (offset 4) -> Backspace deletes whole M_PROJ chip
    const bs = deleteBackwardAtSelection(doc, { start: 4, end: 4 });
    expect(bs).not.toBeNull();
    expect(bs!.segments).toEqual([
      { kind: "text", text: "请看  和 " },
      { kind: "mention", mention: M_TASK },
    ]);
    expect(bs!.cursor).toBe(3);

    // Caret inside normal text (offset 2) -> delegates to native text editing (`null`)
    expect(deleteBackwardAtSelection(doc, { start: 2, end: 2 })).toBeNull();

    // Caret right before M_TASK (offset 7) -> Forward Delete removes whole M_TASK chip
    const del = deleteForwardAtSelection(doc, { start: 7, end: 7 });
    expect(del).not.toBeNull();
    expect(del!.segments).toEqual([
      { kind: "text", text: "请看 " },
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: " 和 " },
    ]);
    expect(del!.cursor).toBe(7);

    // Non-collapsed selection spanning both chips -> deletes entire range
    const rangeDel = deleteBackwardAtSelection(doc, { start: 2, end: 8 });
    expect(rangeDel).not.toBeNull();
    expect(rangeDel!.segments).toEqual([{ kind: "text", text: "请看" }]);
    expect(rangeDel!.cursor).toBe(2);

    // Clicking × on middle chip collapses double space cleanly
    const removed = removeMentionAtSegmentIndex(doc, 1);
    expect(removed.segments).toEqual([
      { kind: "text", text: "请看 和 " },
      { kind: "mention", mention: M_TASK },
    ]);
    expect(removed.cursor).toBe(3);

    // Clicking × on leading chip strips leading space
    const leadingDoc: ComposerSegment[] = [
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: " 帮我总结" },
    ];
    const removedLeading = removeMentionAtSegmentIndex(leadingDoc, 0);
    expect(removedLeading.segments).toEqual([
      { kind: "text", text: "帮我总结" },
    ]);
    expect(removedLeading.cursor).toBe(0);
  });

  it("inserts toolbar @ trigger cleanly at cursor position", () => {
    const emptyRes = insertAtTriggerAtSelection([], { start: 0, end: 0 });
    expect(emptyRes.segments).toEqual([{ kind: "text", text: "@" }]);
    expect(emptyRes.cursor).toBe(1);

    const midRes = insertAtTriggerAtSelection(
      [{ kind: "text", text: "对比分析" }],
      { start: 2, end: 2 }
    );
    expect(midRes.segments).toEqual([{ kind: "text", text: "对比 @分析" }]);
    expect(midRes.cursor).toBe(4);

    const afterChipRes = insertAtTriggerAtSelection(
      [{ kind: "mention", mention: M_PROJ }],
      { start: 1, end: 1 }
    );
    expect(afterChipRes.segments).toEqual([
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: "@" },
    ]);
    expect(afterChipRes.cursor).toBe(2);
  });

  it("serializes inline mentions cleanly with guaranteed round-trip compatibility for Master and user bubbles", () => {
    const ctx = { projects: PROJECTS, teams: TEAMS, tasks: TASKS };

    // 1. Leading mentions match legacy serializeComposerMentions output identically
    const leadingSegs: ComposerSegment[] = [
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: " " },
      { kind: "mention", mention: M_TEAM },
      { kind: "text", text: " 帮我汇总" },
    ];
    expect(serializeComposerSegments(leadingSegs, "zh-CN")).toBe(
      serializeComposerMentions([M_PROJ, M_TEAM], "帮我汇总", "zh-CN")
    );

    // 2. Mid-sentence mentions (including adjacent chips & unspaced CJK/English text)
    const midSentence: ComposerSegment[] = [
      { kind: "text", text: "请对比" },
      { kind: "mention", mention: M_PROJ },
      { kind: "mention", mention: M_TASK },
      { kind: "text", text: "以及" },
      { kind: "mention", mention: M_TEAM },
      { kind: "text", text: "，给出方案" },
    ];
    const serializedZh = serializeComposerSegments(midSentence, "zh-CN");
    expect(serializedZh).toBe(
      "请对比 @agent-teams 任务「修复鉴权中间件」(agent-teams) 以及 小队「代码审计小队」，给出方案"
    );

    // Round-trip through user bubble parser & inline tokenizer
    const parsedZh = parseUserMessageContent(serializedZh, ctx);
    expect(parsedZh.mentions).toEqual([]);
    const tokens = tokenizeUserMessageBody(parsedZh.body, ctx);
    const roundTrippedMentions = tokens
      .filter((s) => s.kind === "mention")
      .map((s) => [s.mention.kind, s.mention.id]);
    expect(roundTrippedMentions).toEqual([
      ["project", "proj-1"],
      ["task", "task-1"],
      ["team", "team-1"],
    ]);

    // Authoritative relatedTaskIds extraction works seamlessly
    const relatedIds = extractRelatedEntityIds(
      getDocumentMentions(midSentence),
      serializedZh,
      ctx
    );
    expect(relatedIds).toEqual(["task-1", "team:team-1"]);

    // 3. English serialization with spaced project name round-trips inline
    const enDoc: ComposerSegment[] = [
      { kind: "text", text: "Compare" },
      { kind: "mention", mention: M_PROJ_SPACE },
      { kind: "text", text: "with" },
      { kind: "mention", mention: M_TASK },
    ];
    const serializedEn = serializeComposerSegments(enDoc, "en-US");
    expect(serializedEn).toBe(
      'Compare Project "My App Space" with Task "修复鉴权中间件" (agent-teams)'
    );
    const enTokens = tokenizeUserMessageBody(serializedEn, ctx);
    expect(
      enTokens
        .filter((s) => s.kind === "mention")
        .map((s) => [s.mention.kind, s.mention.id])
    ).toEqual([
      ["project", "proj-2"],
      ["task", "task-1"],
    ]);
  });

  it("refreshes renamed entities inside inline segments and applies structured/string prefill without duplicates", () => {
    const doc: ComposerSegment[] = [
      { kind: "text", text: "查看 " },
      { kind: "mention", mention: M_TASK },
      { kind: "text", text: " 进度" },
    ];
    const renamedTasks = TASKS.map((t) =>
      t.id === "task-1" ? { ...t, title: "重命名后的鉴权任务" } : t
    );
    const refreshed = refreshSegmentsFromEntities(doc, {
      projects: PROJECTS,
      teams: TEAMS,
      tasks: renamedTasks,
    });
    expect(refreshed[1]).toEqual({
      kind: "mention",
      mention: {
        kind: "task",
        id: "task-1",
        label: "重命名后的鉴权任务",
        subtitle: "agent-teams",
      },
    });
    expect(refreshed[0]).toEqual(doc[0]);
    expect(refreshed[2]).toEqual(doc[2]);

    // Structured prefill deduplicates mentions and preserves existing inline flow
    const ctx = { projects: PROJECTS, teams: TEAMS, tasks: TASKS };
    const firstPrefill = applyPrefillToSegments(
      [],
      { mentions: [M_TASK], text: "总结改动" },
      ctx,
      SKILLS
    );
    expect(firstPrefill.segments).toEqual([
      { kind: "mention", mention: M_TASK },
      { kind: "text", text: " 总结改动" },
    ]);

    const dupPrefill = applyPrefillToSegments(
      firstPrefill.segments,
      { mentions: [M_TASK, M_PROJ] },
      ctx,
      SKILLS
    );
    expect(getDocumentMentions(dupPrefill.segments).map(mentionKey)).toEqual([
      "task:task-1",
      "project:proj-1",
    ]);

    // String prefill with leading skill + inline mention converts to inline chip + skillId
    const strPrefill = applyPrefillToSegments(
      [],
      "/audit 请审查 @agent-teams 的锁逻辑",
      ctx,
      SKILLS
    );
    expect(strPrefill.matchedSkillId).toBe("audit");
    expect(strPrefill.segments).toEqual([
      { kind: "text", text: "请审查 " },
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: " 的锁逻辑" },
    ]);

    // String prefill with matchedSkill appended to existing mention without trailing space adds separator
    const skillOnChip = applyPrefillToSegments(
      [{ kind: "mention", mention: M_PROJ }],
      "/audit 检查安全",
      ctx,
      SKILLS
    );
    expect(skillOnChip.matchedSkillId).toBe("audit");
    expect(skillOnChip.segments).toEqual([
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: " 检查安全" },
    ]);

    const skillOnText = applyPrefillToSegments(
      [
        { kind: "mention", mention: M_PROJ },
        { kind: "text", text: "hello" },
      ],
      "/audit 检查安全",
      ctx,
      SKILLS
    );
    expect(skillOnText.segments).toEqual([
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: "hello 检查安全" },
    ]);

    // Key-validated fallback removes the right chip when a stale segment index mismatches
    const staleIdxDoc: ComposerSegment[] = [
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: " " },
      { kind: "mention", mention: M_TASK },
    ];
    const fallbackRemoved = removeMentionByKeyFromSegments(
      staleIdxDoc,
      mentionKey(M_TASK)
    );
    expect(getDocumentMentions(fallbackRemoved.segments)).toEqual([M_PROJ]);
  });

  it("preserves exact inline segment order on cancel-and-restore and validates clipboard segments", () => {
    const inlineSegs: ComposerSegment[] = [
      { kind: "text", text: "检查 " },
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: " 并发安全" },
    ];
    const restored = resolveRestorableDraftOnCancel(
      {
        text: "检查 并发安全",
        mentions: [M_PROJ],
        segments: inlineSegs,
        skillId: null,
        attachments: [],
      },
      { text: "", mentions: [], segments: [], skillId: null, attachments: [] }
    );
    expect(restored?.segments).toEqual(inlineSegs);
    expect(restored?.segments).not.toBe(inlineSegs);

    expect(
      isComposerDraftEmpty({
        text: "",
        mentions: [],
        segments: [{ kind: "mention", mention: M_PROJ }],
        skillId: null,
        attachments: [],
      })
    ).toBe(false);
    expect(isDocumentEmpty(segmentsFromLegacyDraft([], "   "))).toBe(true);

    // Selection extraction + clipboard validation
    const selected = extractSelectedSegments(inlineSegs, { start: 2, end: 6 });
    expect(selected).toEqual([
      { kind: "text", text: " " },
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: " 并" },
    ]);
    expect(parseClipboardSegments(JSON.stringify(selected))).toEqual(selected);
    expect(parseClipboardSegments("not-json")).toBeNull();
    expect(parseClipboardSegments(JSON.stringify([{ kind: "unknown" }]))).toBeNull();
  });
});

// Minimal mock DOM for testing inlineEditorDom write/read/patch round-trips in Node Vitest
interface FakeNode {
  nodeType: number;
  parentNode: FakeNode | null;
  childNodes: FakeNode[];
  ownerDocument: FakeDocument;
  contains(target: FakeNode | null): boolean;
  appendChild<T extends FakeNode>(child: T): T;
  insertBefore<T extends FakeNode>(child: T, ref: FakeNode | null): T;
  removeChild<T extends FakeNode>(child: T): T;
  remove(): void;
}

class FakeTextNode implements FakeNode {
  nodeType = 3;
  parentNode: FakeNode | null = null;
  childNodes: FakeNode[] = [];
  constructor(
    public ownerDocument: FakeDocument,
    public data: string
  ) {}
  get textContent() {
    return this.data;
  }
  set textContent(v: string) {
    this.data = v;
  }
  contains(target: FakeNode | null): boolean {
    return target === this;
  }
  appendChild<T extends FakeNode>(c: T): T {
    return c;
  }
  insertBefore<T extends FakeNode>(c: T): T {
    return c;
  }
  removeChild<T extends FakeNode>(c: T): T {
    return c;
  }
  remove() {
    this.parentNode?.removeChild(this);
  }
}

class FakeElement implements FakeNode {
  nodeType = 1;
  parentNode: FakeNode | null = null;
  childNodes: FakeNode[] = [];
  dataset: Record<string, string> = {};
  attrs: Record<string, string> = {};
  contentEditable = "";
  draggable = false;
  title = "";
  className = "";
  type = "";
  tabIndex = 0;
  tagName: string;

  constructor(
    public ownerDocument: FakeDocument,
    tag: string
  ) {
    this.tagName = tag.toUpperCase();
  }

  get firstChild(): FakeNode | null {
    return this.childNodes[0] ?? null;
  }

  get textContent(): string {
    return this.childNodes
      .map((c) =>
        c.nodeType === 3
          ? (c as FakeTextNode).data
          : (c as FakeElement).textContent
      )
      .join("");
  }

  set textContent(v: string) {
    this.childNodes = v ? [new FakeTextNode(this.ownerDocument, v)] : [];
    for (const c of this.childNodes) c.parentNode = this;
  }

  setAttribute(k: string, v: string) {
    this.attrs[k] = v;
    if (k.startsWith("data-")) {
      const camel = k
        .slice(5)
        .replace(/-([a-z])/g, (_, ch: string) => ch.toUpperCase());
      this.dataset[camel] = v;
    }
  }

  contains(target: FakeNode | null): boolean {
    let cur = target;
    while (cur) {
      if (cur === this) return true;
      cur = cur.parentNode;
    }
    return false;
  }

  appendChild<T extends FakeNode>(child: T): T {
    if (child.nodeType === 11) {
      for (const grand of [...child.childNodes]) {
        this.appendChild(grand);
      }
      child.childNodes = [];
      return child;
    }
    if (child.parentNode) child.parentNode.removeChild(child);
    child.parentNode = this;
    this.childNodes.push(child);
    return child;
  }

  insertBefore<T extends FakeNode>(child: T, ref: FakeNode | null): T {
    if (!ref) return this.appendChild(child);
    const idx = this.childNodes.indexOf(ref);
    if (idx < 0) return this.appendChild(child);
    if (child.parentNode) child.parentNode.removeChild(child);
    child.parentNode = this;
    this.childNodes.splice(idx, 0, child);
    return child;
  }

  removeChild<T extends FakeNode>(child: T): T {
    const idx = this.childNodes.indexOf(child);
    if (idx >= 0) this.childNodes.splice(idx, 1);
    child.parentNode = null;
    return child;
  }

  replaceChildren(...nodes: FakeNode[]) {
    for (const c of this.childNodes) c.parentNode = null;
    this.childNodes = [];
    for (const n of nodes) this.appendChild(n);
  }

  remove() {
    this.parentNode?.removeChild(this);
  }

  querySelectorAll(selector: string): FakeElement[] {
    const match = selector.match(/^\[data-([a-z-]+)="([^"]+)"\]$/);
    if (!match) return [];
    const camel = match[1].replace(/-([a-z])/g, (_, ch: string) =>
      ch.toUpperCase()
    );
    const expected = match[2];
    const out: FakeElement[] = [];
    const visit = (node: FakeNode) => {
      for (const c of node.childNodes) {
        if (c.nodeType === 1) {
          const el = c as FakeElement;
          if (el.dataset[camel] === expected) out.push(el);
          visit(el);
        }
      }
    };
    visit(this);
    return out;
  }

  querySelector(selector: string): FakeElement | null {
    return this.querySelectorAll(selector)[0] ?? null;
  }
}

class FakeFragment extends FakeElement {
  constructor(doc: FakeDocument) {
    super(doc, "#fragment");
    this.nodeType = 11;
  }
}

class FakeRange {
  startContainer: FakeNode | null = null;
  startOffset = 0;
  endContainer: FakeNode | null = null;
  endOffset = 0;
  setStart(node: FakeNode, offset: number) {
    this.startContainer = node;
    this.startOffset = offset;
  }
  setEnd(node: FakeNode, offset: number) {
    this.endContainer = node;
    this.endOffset = offset;
  }
}

class FakeSelection {
  ranges: FakeRange[] = [];
  get rangeCount() {
    return this.ranges.length;
  }
  getRangeAt(i: number) {
    return this.ranges[i];
  }
  removeAllRanges() {
    this.ranges = [];
  }
  addRange(r: FakeRange) {
    this.ranges.push(r);
  }
}

class FakeDocument {
  selection = new FakeSelection();
  defaultView = { getSelection: () => this.selection };
  createElement(tag: string) {
    return new FakeElement(this, tag);
  }
  createElementNS(_ns: string, tag: string) {
    return new FakeElement(this, tag);
  }
  createTextNode(text: string) {
    return new FakeTextNode(this, text);
  }
  createDocumentFragment() {
    return new FakeFragment(this);
  }
  createRange() {
    return new FakeRange();
  }
}

const CHIP_LABELS: InlineChipLabels = {
  badgeProject: "项目",
  badgeTeam: "小队",
  badgeTask: "任务",
  removeMentionTitle: "移除引用",
};

describe("inlineEditorDom bridge", () => {
  it("writes, reads back, restores caret selection, normalizes &nbsp; and trailing sentinel <br>, and patches renamed chips in place", () => {
    const doc = new FakeDocument();
    const root = doc.createElement("div") as unknown as HTMLElement;
    const registry = new Map<string, ComposerMention>([
      [mentionKey(M_PROJ), M_PROJ],
      [mentionKey(M_TASK), M_TASK],
    ]);

    const initial: ComposerSegment[] = [
      { kind: "text", text: "第一行 " },
      { kind: "mention", mention: M_PROJ },
      { kind: "text", text: " 和 " },
      { kind: "mention", mention: M_TASK },
      { kind: "text", text: "\n" },
    ];
    const totalLen = getDocumentLength(initial);

    writeEditorDomState(
      root,
      initial,
      { start: 5, end: 5 },
      CHIP_LABELS
    );

    // Trailing newline appends a sentinel <br> without corrupting read-back
    const rawRoot = root as unknown as FakeElement;
    const lastChild = rawRoot.childNodes[rawRoot.childNodes.length - 1] as FakeElement;
    expect(lastChild.tagName).toBe("BR");
    expect(lastChild.dataset.editorSentinel).toBe("true");

    // Simulate WebKit converting space to non-breaking space in a text node
    (rawRoot.childNodes[0] as FakeTextNode).data = "第一行\u00A0";

    const readBack = readEditorDomState(root, registry);
    expect(readBack.segments).toEqual(initial);
    expect(readBack.selection).toEqual({ start: 5, end: 5 });
    expect(getDocumentLength(readBack.segments)).toBe(totalLen);

    // In-place patch updates renamed chip without rebuilding text nodes
    const firstTextNodeRef = rawRoot.childNodes[0];
    const renamed: ComposerSegment[] = [
      ...initial.slice(0, 3),
      {
        kind: "mention",
        mention: { ...M_TASK, label: "已重命名任务", subtitle: "new-repo" },
      },
      initial[4],
    ];
    expect(patchMentionChipsInDom(root, renamed, CHIP_LABELS)).toBe(true);
    expect(rawRoot.childNodes[0]).toBe(firstTextNodeRef);
    const chips = rawRoot.querySelectorAll('[data-mention-chip="true"]');
    expect(chips[1].querySelector('[data-mention-label="true"]')?.textContent).toBe(
      "已重命名任务"
    );
    expect(chips[1].querySelector('[data-mention-sub="true"]')?.textContent).toBe(
      "· new-repo"
    );

    // Browser-inserted empty <div><br></div> reads back as empty document
    const emptyDiv = doc.createElement("div");
    emptyDiv.appendChild(doc.createElement("br"));
    rawRoot.replaceChildren(emptyDiv);
    const emptyRead = readEditorDomState(root, registry);
    expect(emptyRead.segments).toEqual([]);
    expect(emptyRead.selection).toEqual({ start: 0, end: 0 });
  });

  it("handles browser multiline <div> blocks, <br>, nested formatting nodes, and selection round-trips cleanly", () => {
    const doc = new FakeDocument();
    const root = doc.createElement("div") as unknown as HTMLElement;
    const rawRoot = root as unknown as FakeElement;
    const divEmpty = doc.createElement("div");
    divEmpty.appendChild(doc.createElement("br"));
    const divLine3 = doc.createElement("div");
    divLine3.appendChild(doc.createTextNode("line3"));
    rawRoot.replaceChildren(doc.createTextNode("line1"), divEmpty, divLine3);

    expect(hasNonCanonicalDomNodes(root)).toBe(true);
    const read = readEditorDomState(root, new Map());
    expect(read.segments).toEqual([{ kind: "text", text: "line1\n\nline3" }]);

    // Every linear offset in `[0..len]` round-trips cleanly across multiline <div> blocks
    const totalLen = getDocumentLength(read.segments);
    for (let offset = 0; offset <= totalLen; offset++) {
      setEditorDomSelection(root, { start: offset, end: offset });
      const roundTripped = readEditorDomState(root, new Map());
      expect(roundTripped.selection).toEqual({ start: offset, end: offset });
    }

    // Non-sentinel <br> and nested formatting tags (<b>/<span>) also round-trip offsets accurately
    const bold = doc.createElement("b");
    bold.appendChild(doc.createTextNode("hi"));
    const span = doc.createElement("span");
    span.appendChild(doc.createTextNode("ok"));
    rawRoot.replaceChildren(bold, doc.createElement("br"), span);
    expect(hasNonCanonicalDomNodes(root)).toBe(true);
    const nestedRead = readEditorDomState(root, new Map());
    expect(nestedRead.segments).toEqual([{ kind: "text", text: "hi\nok" }]);
    for (let offset = 0; offset <= 5; offset++) {
      setEditorDomSelection(root, { start: offset, end: offset });
      expect(readEditorDomState(root, new Map()).selection).toEqual({
        start: offset,
        end: offset,
      });
    }

    // Re-writing canonical segments clears non-canonical DOM nodes
    writeEditorDomState(root, nestedRead.segments, { start: 3, end: 3 }, CHIP_LABELS);
    expect(hasNonCanonicalDomNodes(root)).toBe(false);
    expect(readEditorDomState(root, new Map()).selection).toEqual({
      start: 3,
      end: 3,
    });
  });

  it("deduplicates browser trailing placeholder <br> at root and reconciles sentinel <br> in place", () => {
    const doc = new FakeDocument();
    const root = doc.createElement("div") as unknown as HTMLElement;
    const rawRoot = root as unknown as FakeElement;

    // Browser native Shift+Enter at root end inserts `[Text, <br>, <br>]` (second <br> is placeholder)
    rawRoot.replaceChildren(
      doc.createTextNode("第一行"),
      doc.createElement("br"),
      doc.createElement("br")
    );
    const singleBreak = readEditorDomState(root, new Map());
    expect(singleBreak.segments).toEqual([{ kind: "text", text: "第一行\n" }]);
    for (let offset = 0; offset <= 4; offset++) {
      setEditorDomSelection(root, { start: offset, end: offset });
      expect(readEditorDomState(root, new Map()).selection).toEqual({
        start: offset,
        end: offset,
      });
    }

    // Two native newlines (`[Text, <br>, <br>, <br>]`) read as `\n\n`, not `\n\n\n`
    rawRoot.replaceChildren(
      doc.createTextNode("第一行"),
      doc.createElement("br"),
      doc.createElement("br"),
      doc.createElement("br")
    );
    expect(readEditorDomState(root, new Map()).segments).toEqual([
      { kind: "text", text: "第一行\n\n" },
    ]);

    // Non-sentinel trailing `<br>` after a `\n` text node also collapses to one newline
    rawRoot.replaceChildren(
      doc.createTextNode("第一行\n"),
      doc.createElement("br")
    );
    expect(readEditorDomState(root, new Map()).segments).toEqual([
      { kind: "text", text: "第一行\n" },
    ]);

    // Typing on line 2 after Shift+Enter makes the trailing sentinel <br> stale;
    // reconcileTrailingSentinelBr removes it in place without replacing the text node.
    writeEditorDomState(
      root,
      [{ kind: "text", text: "hello\n" }],
      { start: 6, end: 6 },
      CHIP_LABELS
    );
    expect(hasNonCanonicalDomNodes(root)).toBe(false);
    const textNode = rawRoot.childNodes[0] as FakeTextNode;
    textNode.data = "hello\nx";
    expect(hasNonCanonicalDomNodes(root)).toBe(true);

    reconcileTrailingSentinelBr(root);
    expect(rawRoot.childNodes.length).toBe(1);
    expect(rawRoot.childNodes[0]).toBe(textNode);
    expect(hasNonCanonicalDomNodes(root)).toBe(false);

    // Deleting "x" back to "hello\n" restores the trailing sentinel <br> in place
    textNode.data = "hello\n";
    reconcileTrailingSentinelBr(root);
    expect(rawRoot.childNodes.length).toBe(2);
    expect(rawRoot.childNodes[0]).toBe(textNode);
    expect((rawRoot.childNodes[1] as FakeElement).dataset.editorSentinel).toBe("true");
    expect(hasNonCanonicalDomNodes(root)).toBe(false);

    // Deleting "\n" back to "hello" removes the sentinel <br> cleanly
    textNode.data = "hello";
    reconcileTrailingSentinelBr(root);
    expect(rawRoot.childNodes.length).toBe(1);
    expect(hasNonCanonicalDomNodes(root)).toBe(false);
  });
});

describe("imeEnterGuard", () => {
  const baseKey = {
    key: "Enter",
    keyCode: 13,
    shiftKey: false,
    metaKey: false,
    ctrlKey: false,
    altKey: false,
    nativeIsComposing: false,
    isComposingRef: false,
    pendingCompositionEndAt: 0,
    now: 1000,
  };

  it("distinguishes active composition, WebKit post-composition trailing Enter, Shift+Enter, and normal Enter", () => {
    // Active composition passes through to IME
    expect(
      classifyImeKeyDown({ ...baseKey, nativeIsComposing: true })
    ).toBe("pass_to_ime");
    expect(
      classifyImeKeyDown({ ...baseKey, isComposingRef: true })
    ).toBe("pass_to_ime");
    expect(
      classifyImeKeyDown({ ...baseKey, keyCode: 229 })
    ).toBe("pass_to_ime");

    // WebKit same-keystroke trailing plain Enter right after compositionend must be swallowed
    // (caller calls preventDefault so contentEditable never inserts a stray newline)
    expect(
      classifyImeKeyDown({
        ...baseKey,
        pendingCompositionEndAt: 1000,
        now: 1000 + POST_COMPOSITION_ENTER_WINDOW_MS - 1,
      })
    ).toBe("swallow_enter");

    // Plain Enter once window expires sends normally
    expect(
      classifyImeKeyDown({
        ...baseKey,
        pendingCompositionEndAt: 1000,
        now: 1000 + POST_COMPOSITION_ENTER_WINDOW_MS,
      })
    ).toBe("allow_editor");

    // Shift+Enter immediately after compositionend is NEVER hijacked by the IME window
    expect(
      classifyImeKeyDown({
        ...baseKey,
        shiftKey: true,
        pendingCompositionEndAt: 1000,
        now: 1001,
      })
    ).toBe("allow_editor");

    // Space/digit keyup invalidates the post-composition guard immediately
    expect(shouldClearPendingCompositionEndOnKeyUp(" ")).toBe(true);
    expect(shouldClearPendingCompositionEndOnKeyUp("1")).toBe(true);
    expect(shouldClearPendingCompositionEndOnKeyUp("Enter")).toBe(false);
    expect(shouldClearPendingCompositionEndOnKeyUp("Shift")).toBe(false);
    expect(shouldClearPendingCompositionEndOnKeyUp("Process")).toBe(false);
  });
});

describe("MasterComposer inline editor SSR integration", () => {
  it("renders inline contenteditable editor without a top standalone MentionChipBar", () => {
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(MasterComposer, {
          projects: PROJECTS,
          activeTeams: TEAMS,
          activeTasks: TASKS,
          models: [],
          providers: [],
          defaultWorkerProvider: "agy",
          hasMessages: false,
          isWorking: false,
          nativeDropEnabled: false,
          nextActions: [],
          onSend: async () => {},
          onCancelMaster: () => {},
          onReset: async () => {},
          onSendingChange: () => {},
          onBeforeSendScroll: () => {},
          onDragOverChange: () => {},
        }),
      })
    );

    expect(html).toContain('data-testid="master-composer-editor"');
    expect(html).toMatch(/contentEditable="true"/i);
    expect(html).toContain('role="textbox"');
    expect(html).toContain('aria-multiline="true"');
    expect(html).toContain('data-testid="composer-placeholder"');
    expect(html).not.toContain("<textarea");
  });
});
