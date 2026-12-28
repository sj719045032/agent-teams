import { describe, expect, it } from "vitest";
import type { MasterMessage } from "../types";
import {
  countActiveUncompactedMessages,
  isCompactionDividerMessage,
  sliceActiveUncompactedMessages,
} from "../components/composer/compactSessionHelpers";

function makeMsg(
  role: MasterMessage["role"],
  content: string,
  idx: number
): MasterMessage {
  return {
    id: `m-${idx}`,
    role,
    content,
    relatedTaskIds: [],
    createdAt: 1_700_000_000_000 + idx * 1000,
  };
}

function makeDivider(idx: number): MasterMessage {
  return makeMsg(
    "system_event",
    "📦 已自动压缩会话上下文（底层占用 112K / 1.0M，已轻量重建并保留近期对话）\n\n### 已敲定决策\n- 保留近期对话",
    idx
  );
}

describe("compactSessionHelpers — post-compaction divider slicing", () => {
  it("identifies backend compaction dividers and slices strictly after the latest one", () => {
    const msgs: MasterMessage[] = [
      makeMsg("user", "old 1", 1),
      makeMsg("assistant", "old 2", 2),
      makeDivider(3),
      makeMsg("user", "fresh 1", 4),
      makeMsg("assistant", "fresh 2", 5),
    ];

    expect(isCompactionDividerMessage(msgs[2])).toBe(true);
    expect(isCompactionDividerMessage(msgs[0])).toBe(false);
    expect(countActiveUncompactedMessages(msgs)).toBe(2);
    expect(sliceActiveUncompactedMessages(msgs).map((m) => m.id)).toEqual([
      "m-4",
      "m-5",
    ]);
  });

  it("resets active count to zero immediately after a compaction divider", () => {
    const msgs: MasterMessage[] = [
      makeMsg("user", "u1", 1),
      makeMsg("assistant", "a1", 2),
      makeDivider(3),
    ];
    expect(countActiveUncompactedMessages(msgs)).toBe(0);
    expect(sliceActiveUncompactedMessages(msgs)).toEqual([]);
  });
});
