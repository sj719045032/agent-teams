import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { MarkdownBlock } from "../components/MarkdownBlock";

describe("MarkdownBlock CJK-friendly emphasis", () => {
  it("renders bold emphasis wrapping CJK punctuation followed directly by CJK text", () => {
    const html = renderToStaticMarkup(
      React.createElement(MarkdownBlock, {
        content:
          "**《修复产出结论截断与轨迹丢失》**已完成**「只读排查」**与**（自动放行）**验证。",
      })
    );
    expect(html).toContain("<strong");
    expect(html).toContain("《修复产出结论截断与轨迹丢失》</strong>已完成");
    expect(html).toContain("「只读排查」</strong>与");
    expect(html).toContain("（自动放行）</strong>验证。");
    expect(html).not.toContain("**");
  });

  it("preserves literal asterisks inside inline code and fenced code blocks", () => {
    const html = renderToStaticMarkup(
      React.createElement(MarkdownBlock, {
        content: "示例代码 `**《原样保留》**` 不受影响。",
      })
    );
    expect(html).toContain("**《原样保留》**");
    expect(html).not.toContain("<strong");
  });
});
