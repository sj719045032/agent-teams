import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import {
  extractClipboardImageFiles,
  hasFileDragTransfer,
} from "../hooks/useImageAttachments";
import { TeamBoardDrawer } from "../components/TeamBoardDrawer";
import { TaskArtifactDrawer } from "../components/TaskArtifactDrawer";
import { AgentTimeline } from "../components/AgentTimeline";
import { appStoreActions } from "../store/appStore";
import type { Attachment, Task, TaskEvent, TeamDetail } from "../types";

function makeAttachment(overrides: Partial<Attachment> = {}): Attachment {
  return {
    id: overrides.id ?? "att_test_1",
    fileName: overrides.fileName ?? "layout-bug.png",
    mimeType: overrides.mimeType ?? "image/png",
    storagePath: overrides.storagePath ?? "/tmp/att_test_1.png",
    byteSize: overrides.byteSize ?? 12_288,
    createdAt: overrides.createdAt ?? 1_700_000_000_000,
  };
}

function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: overrides.id ?? "task-att-1",
    projectId: overrides.projectId ?? "proj-1",
    projectName: overrides.projectName ?? "agent-teams",
    title: overrides.title ?? "Fix header spacing",
    prompt: overrides.prompt ?? "Inspect layout screenshot",
    status: overrides.status ?? "done",
    mode: overrides.mode ?? "accept-edits",
    model: overrides.model ?? "",
    provider: overrides.provider ?? "agy",
    isolationType: overrides.isolationType ?? "worktree",
    workdir: overrides.workdir ?? "/tmp/wt",
    branchName: overrides.branchName ?? "task/header",
    baseBranch: overrides.baseBranch ?? "main",
    agyConversationId: overrides.agyConversationId ?? null,
    latestStepText: overrides.latestStepText ?? "",
    finalSummary: overrides.finalSummary ?? "Done",
    errorMessage: overrides.errorMessage ?? null,
    waitingReason: overrides.waitingReason ?? null,
    totalTokens: overrides.totalTokens ?? 0,
    diffFilesCount: overrides.diffFilesCount ?? 0,
    diffAdditions: overrides.diffAdditions ?? 0,
    diffDeletions: overrides.diffDeletions ?? 0,
    teamId: overrides.teamId ?? null,
    memberName: overrides.memberName ?? "",
    lastActivityAt: overrides.lastActivityAt ?? 1_700_000_001_000,
    createdAt: overrides.createdAt ?? 1_700_000_000_000,
    updatedAt: overrides.updatedAt ?? 1_700_000_001_000,
  };
}

describe("useImageAttachments helpers", () => {
  it("extracts image files from clipboardData.files and filters non-images", () => {
    const img = { name: "clip.png", type: "image/png" } as File;
    const txt = { name: "notes.txt", type: "text/plain" } as File;
    const extracted = extractClipboardImageFiles({
      files: [txt, img],
      items: [],
    });
    expect(extracted).toEqual([img]);
  });

  it("falls back to clipboardData.items when files is empty (macOS screenshot paste)", () => {
    const shot = { name: "screenshot.png", type: "image/png" } as File;
    const extracted = extractClipboardImageFiles({
      files: [],
      items: [
        { kind: "string", type: "text/plain", getAsFile: () => null },
        { kind: "file", type: "image/png", getAsFile: () => shot },
      ],
    });
    expect(extracted).toEqual([shot]);
    expect(extractClipboardImageFiles(null)).toEqual([]);
  });

  it("detects file drag transfers accurately", () => {
    expect(hasFileDragTransfer({ types: ["Files"] })).toBe(true);
    expect(hasFileDragTransfer({ types: ["text/plain"] })).toBe(false);
    expect(
      hasFileDragTransfer({
        files: [{ name: "a.png", type: "image/png" } as File],
      })
    ).toBe(true);
    expect(hasFileDragTransfer(undefined)).toBe(false);
  });
});

describe("Drawer image attachment rendering", () => {
  it("renders sent team message attachments and image picker button in TeamBoardDrawer", () => {
    const att = makeAttachment({ fileName: "board-shot.png", byteSize: 4096 });
    const teamDetail: TeamDetail = {
      team: {
        id: "team-1",
        title: "UI Polish Team",
        goal: "Fix layout",
        status: "active",
        maxHandoffRounds: 8,
        handoffRoundsUsed: 1,
        createdAt: 1_700_000_000_000,
        updatedAt: 1_700_000_001_000,
      },
      members: [makeTask({ teamId: "team-1", memberName: "ui-dev" })],
      messages: [
        {
          seq: 1,
          teamId: "team-1",
          senderTaskId: null,
          senderName: "user",
          mentions: ["ui-dev"],
          content: "@ui-dev check this screenshot",
          artifactSummary: "",
          attachments: [att],
          createdAt: 1_700_000_001_000,
        },
      ],
    };

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(TeamBoardDrawer, {
          teams: [teamDetail],
          activeTeamId: "team-1",
          onSelectTeam: () => {},
          onClose: () => {},
          onInspectTask: () => {},
          onPostMessage: async () => {},
          onDisbandTeam: async () => {},
        }),
      })
    );

    expect(html).toContain("board-shot.png (4 KB)");
    expect(html).toContain(
      "Attach images or files (or paste with Cmd+V / drag &amp; drop)"
    );
  });

  it("renders non-image file attachments (PDF / Markdown) as compact file chips in TeamBoardDrawer", () => {
    const pdfAtt = makeAttachment({
      id: "att_pdf_1",
      fileName: "architecture-spec.pdf",
      mimeType: "application/pdf",
      storagePath: "/tmp/att_pdf_1.pdf",
      byteSize: 204_800,
    });
    const teamDetail: TeamDetail = {
      team: {
        id: "team-2",
        title: "Spec Review Team",
        goal: "Review PDF",
        status: "active",
        maxHandoffRounds: 8,
        handoffRoundsUsed: 1,
        createdAt: 1_700_000_000_000,
        updatedAt: 1_700_000_001_000,
      },
      members: [makeTask({ teamId: "team-2", memberName: "reviewer" })],
      messages: [
        {
          seq: 1,
          teamId: "team-2",
          senderTaskId: null,
          senderName: "user",
          mentions: ["reviewer"],
          content: "@reviewer check this spec",
          artifactSummary: "",
          attachments: [pdfAtt],
          createdAt: 1_700_000_001_000,
        },
      ],
    };

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(TeamBoardDrawer, {
          teams: [teamDetail],
          activeTeamId: "team-2",
          onSelectTeam: () => {},
          onClose: () => {},
          onInspectTask: () => {},
          onPostMessage: async () => {},
          onDisbandTeam: async () => {},
        }),
      })
    );

    expect(html).toContain("architecture-spec.pdf");
    expect(html).toContain("PDF · 200 KB");
  });

  it("renders image picker button in TaskArtifactDrawer follow-up input", () => {
    const task = makeTask({ status: "done" });
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TaskArtifactDrawer, {
          task,
          events: [],
          onClose: () => {},
          onRefreshEvents: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onQuickMerge: () => {},
          onArchiveTask: () => {},
          onUnarchiveTask: () => {},
          onDeleteTask: () => {},
          onQuoteToMaster: () => {},
        }),
      })
    );

    expect(html).toContain("添加图片或文件附件（支持拖拽 / Cmd+V 粘贴）");
  });

  it("renders attachments on both followup and team_handoff events in AgentTimeline", () => {
    const task = makeTask({ status: "done" });
    const followupAtt = makeAttachment({
      id: "att_followup",
      fileName: "followup-screen.png",
      byteSize: 2048,
    });
    const handoffAtt = makeAttachment({
      id: "att_handoff",
      fileName: "handoff-spec.webp",
      mimeType: "image/webp",
      byteSize: 8192,
    });
    const events: TaskEvent[] = [
      {
        id: 1,
        taskId: task.id,
        eventType: "followup",
        stepIndex: null,
        stepType: "user_input",
        content: "追问/批复：看看这个按钮对齐",
        attachments: [followupAtt],
        createdAt: 1_700_000_001_000,
      },
      {
        id: 2,
        taskId: task.id,
        eventType: "team_handoff",
        stepIndex: null,
        stepType: "team_board",
        content: "**@user** (#2)\n\n请核对设计稿",
        attachments: [handoffAtt],
        createdAt: 1_700_000_002_000,
      },
    ];

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, { task, events }),
      })
    );

    expect(html).toContain("followup-screen.png (2 KB)");
    expect(html).toContain("handoff-spec.webp (8 KB)");
  });

  it("keeps TaskArtifactDrawer follow-up input enabled while running and renders queued follow-ups with steer/cancel controls", () => {
    const task = makeTask({ id: "task-running-queue", status: "running" });
    appStoreActions.setTaskQueuedFollowups(task.id, [
      {
        id: "qf-1",
        taskId: task.id,
        message: "部署完后顺便验证健康检查接口",
        attachmentIds: ["att-1"],
        createdAt: 1_700_000_005_000,
      },
    ]);

    try {
      const html = renderToStaticMarkup(
        React.createElement(I18nProvider, {
          initialLocale: "zh-CN",
          children: React.createElement(TaskArtifactDrawer, {
            task,
            events: [],
            onClose: () => {},
            onRefreshEvents: () => {},
            onStopTask: () => {},
            onResumeTask: () => {},
            onQuickApprove: () => {},
            onQuickMerge: () => {},
            onArchiveTask: () => {},
            onUnarchiveTask: () => {},
            onDeleteTask: () => {},
            onQuoteToMaster: () => {},
          }),
        })
      );

      // Textarea must NOT have HTML `disabled` attribute while running
      expect(html).toContain("追加指令（Enter 排队，⌘+Enter 立即插话）…");
      expect(html).not.toMatch(/<textarea[^>]*\sdisabled(?:=|\s|>)/);
      // Button shows "排队" instead of locked "发送"
      expect(html).toContain(">排队<");
      // Queued follow-up panel shows queued item, attachment badge, and immediate steer action
      expect(html).toContain('data-testid="queued-followups-panel"');
      expect(html).toContain("待发送追问 (1)");
      expect(html).toContain("部署完后顺便验证健康检查接口");
      expect(html).toContain("1 个附件");
      expect(html).toContain("立即插话");
    } finally {
      appStoreActions.setTaskQueuedFollowups(task.id, []);
    }
  });
});
