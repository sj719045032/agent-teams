import { describe, expect, it } from "vitest";
import {
  extractQuoteExcerpt,
  parseLeadingUserQuote,
  serializeQuotedUserMessage,
} from "../components/composer/messageQuote";

describe("messageQuote helpers", () => {
  it("preserves markdown semantics and avoids leaking half-open tokens when truncating", () => {
    const raw =
      "已通知 **cbdc-chain**「部署测试环境」Worker 修改 `cbdc-tool`（跳过 `dockery`），报告已保存至 [dsi_unassigned_triage_plan.md](file:///tmp/dsi_unassigned_triage_plan.md)。\n\n\n- 建议优先处理 `DSI-30`";
    expect(extractQuoteExcerpt(raw)).toBe(
      "已通知 **cbdc-chain**「部署测试环境」Worker 修改 `cbdc-tool`（跳过 `dockery`），报告已保存至 [dsi_unassigned_triage_plan.md](file:///tmp/dsi_unassigned_triage_plan.md)。\n\n- 建议优先处理 `DSI-30`"
    );

    // Truncating mid-code-span trims back cleanly instead of leaving an unmatched backtick
    const midCode = "Prefix text before `very_long_identifier_name` tail";
    const clipped = extractQuoteExcerpt(midCode, 30);
    expect(clipped).toBe("Prefix text before…");
    expect((clipped.match(/`/g) ?? []).length % 2).toBe(0);

    // Truncating mid-bold trims back cleanly instead of leaving an unmatched `**`
    const midBold = "Prefix text before **very long bold segment** tail";
    const clippedBold = extractQuoteExcerpt(midBold, 30);
    expect(clippedBold).toBe("Prefix text before…");
    expect((clippedBold.match(/\*\*/g) ?? []).length % 2).toBe(0);
  });

  it("round-trips zh-CN and en-US quoted user messages cleanly", () => {
    const zhSerialized = serializeQuotedUserMessage(
      {
        messageId: "m-1",
        sourceLabel: "后台任务完成",
        excerpt: "先拍板 DSI-26 与 DSI-29 的冲突。\n第二行说明",
      },
      "把这两个冲突拆成对比调研任务",
      "zh-CN"
    );
    expect(zhSerialized).toBe(
      "> **引用 · 后台任务完成**：先拍板 DSI-26 与 DSI-29 的冲突。\n> 第二行说明\n\n把这两个冲突拆成对比调研任务"
    );

    const parsedZh = parseLeadingUserQuote(zhSerialized);
    expect(parsedZh).toEqual({
      quote: {
        sourceLabel: "后台任务完成",
        excerpt: "先拍板 DSI-26 与 DSI-29 的冲突。\n第二行说明",
      },
      rest: "把这两个冲突拆成对比调研任务",
    });

    const enSerialized = serializeQuotedUserMessage(
      {
        messageId: "m-2",
        sourceLabel: "Master Orchestrator",
        excerpt: "Found 2 conflicting policies.",
      },
      "Dispatch a read-only investigation",
      "en-US"
    );
    expect(parseLeadingUserQuote(enSerialized)).toEqual({
      quote: {
        sourceLabel: "Master Orchestrator",
        excerpt: "Found 2 conflicting policies.",
      },
      rest: "Dispatch a read-only investigation",
    });
  });

  it("leaves ordinary messages and bare blockquotes without follow-up untouched", () => {
    expect(parseLeadingUserQuote("普通消息内容")).toEqual({
      quote: null,
      rest: "普通消息内容",
    });
    expect(parseLeadingUserQuote("> 只有引用没有正文")).toEqual({
      quote: null,
      rest: "> 只有引用没有正文",
    });
  });
});
