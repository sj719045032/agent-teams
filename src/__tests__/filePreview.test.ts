import { describe, expect, it } from "vitest";
import {
  isLocalFileHref,
  safeMarkdownUrlTransform,
} from "../components/MarkdownBlock";
import {
  highlightCodeToLines,
  splitHighlightedHtmlByLine,
} from "../lib/hljs";

describe("local file link detection and URL transform", () => {
  it("preserves file:// URLs while keeping dangerous protocols stripped", () => {
    expect(
      safeMarkdownUrlTransform("file:///Users/demo/docs/plan.md#L10-L25")
    ).toBe("file:///Users/demo/docs/plan.md#L10-L25");
    expect(safeMarkdownUrlTransform("https://example.com/a")).toBe(
      "https://example.com/a"
    );
    expect(safeMarkdownUrlTransform("/Users/demo/foo.rs")).toBe(
      "/Users/demo/foo.rs"
    );
    expect(safeMarkdownUrlTransform("javascript:alert(1)")).toBe("");
  });

  it("identifies local file links accurately and excludes external or anchor-only links", () => {
    expect(isLocalFileHref("file:///tmp/report.md#L10-L25")).toBe(true);
    expect(isLocalFileHref("file://localhost/tmp/report.md")).toBe(true);
    expect(isLocalFileHref("/Users/demo/src/main.rs#L42")).toBe(true);
    expect(isLocalFileHref("~/notes/todo.md")).toBe(true);
    expect(isLocalFileHref("docs/ARCHITECTURE.md")).toBe(true);
    expect(isLocalFileHref("src/App.tsx#L1-L20")).toBe(true);
    expect(isLocalFileHref("Makefile", "/Users/demo/project")).toBe(true);

    expect(isLocalFileHref("https://github.com/org/repo")).toBe(false);
    expect(isLocalFileHref("http://localhost:3000")).toBe(false);
    expect(isLocalFileHref("mailto:dev@example.com")).toBe(false);
    expect(isLocalFileHref("#section-heading")).toBe(false);
    expect(isLocalFileHref("//cdn.example.com/app.js")).toBe(false);
    expect(isLocalFileHref("plain-word-without-ext")).toBe(false);
  });
});

describe("highlight.js line splitting", () => {
  it("keeps multi-line span tags balanced on every output line", () => {
    const html = '<span class="hljs-comment">/* line 1\nline 2 */</span>\nconst x = 1;';
    const lines = splitHighlightedHtmlByLine(html);
    expect(lines).toEqual([
      '<span class="hljs-comment">/* line 1</span>',
      '<span class="hljs-comment">line 2 */</span>',
      "const x = 1;",
    ]);
  });

  it("highlights supported languages into matching line counts", () => {
    const code = "fn main() {\n    println!(\"hi\");\n}";
    const lines = highlightCodeToLines(code, "rust");
    expect(lines).not.toBeNull();
    expect(lines).toHaveLength(3);
    expect(highlightCodeToLines("hello", "text")).toBeNull();
  });
});
