import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  MarkdownBlock,
  isLocalFileHref,
  safeMarkdownUrlTransform,
} from "../components/MarkdownBlock";
import { api } from "../lib/api";
import {
  buildLocalImageCacheKey,
  classifyMarkdownImageSrc,
  clearLocalImageCache,
  isRelativeLocalImagePath,
  loadLocalImageDataUrl,
  localImageDataUrlCache,
} from "../lib/markdownImage";
import {
  highlightCodeToLines,
  splitHighlightedHtmlByLine,
} from "../lib/hljs";

describe("local file link detection and URL transform", () => {
  it("preserves file:// URLs, Windows paths, and safe inline raster images while stripping dangerous schemes", () => {
    expect(
      safeMarkdownUrlTransform("file:///Users/demo/docs/plan.md#L10-L25")
    ).toBe("file:///Users/demo/docs/plan.md#L10-L25");
    expect(safeMarkdownUrlTransform("C:\\Users\\demo\\diagram.png", "src")).toBe(
      "C:\\Users\\demo\\diagram.png"
    );
    expect(safeMarkdownUrlTransform("https://example.com/a")).toBe(
      "https://example.com/a"
    );
    expect(safeMarkdownUrlTransform("/Users/demo/foo.rs")).toBe(
      "/Users/demo/foo.rs"
    );
    expect(
      safeMarkdownUrlTransform("data:image/png;base64,iVBORw0KGgo=", "src")
    ).toBe("data:image/png;base64,iVBORw0KGgo=");
    // Inline data URLs must NOT be allowed in href links or as raw SVG/HTML payloads
    expect(
      safeMarkdownUrlTransform("data:image/png;base64,iVBORw0KGgo=", "href")
    ).toBe("");
    expect(
      safeMarkdownUrlTransform(
        "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=",
        "src"
      )
    ).toBe("");
    expect(
      safeMarkdownUrlTransform("data:text/html,<script>alert(1)</script>", "src")
    ).toBe("");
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

describe("Markdown local image classification, caching, and rendering", () => {
  afterEach(() => {
    clearLocalImageCache();
    vi.restoreAllMocks();
  });

  it("classifies local, remote, inline, and invalid image sources accurately", () => {
    expect(classifyMarkdownImageSrc("/Users/demo/board.png")).toBe("local");
    expect(classifyMarkdownImageSrc("file:///Users/demo/board.png")).toBe(
      "local"
    );
    expect(
      classifyMarkdownImageSrc("file://localhost/Users/demo/board.png")
    ).toBe("local");
    expect(classifyMarkdownImageSrc("~/Pictures/board.png")).toBe("local");
    expect(classifyMarkdownImageSrc("C:\\Users\\demo\\board.png")).toBe(
      "local"
    );
    expect(classifyMarkdownImageSrc("./board.png", "/Users/demo/docs")).toBe(
      "local"
    );
    expect(
      classifyMarkdownImageSrc("../assets/board.svg?v=1#dark", "/Users/demo/docs")
    ).toBe("local");

    expect(isRelativeLocalImagePath("./board.png")).toBe(true);
    expect(isRelativeLocalImagePath("assets/board.png")).toBe(true);
    expect(isRelativeLocalImagePath("/Users/demo/board.png")).toBe(false);
    expect(isRelativeLocalImagePath("file:///Users/demo/board.png")).toBe(
      false
    );
    expect(isRelativeLocalImagePath("~/board.png")).toBe(false);

    expect(classifyMarkdownImageSrc("https://example.com/pic.png")).toBe(
      "remote"
    );
    expect(classifyMarkdownImageSrc("http://example.com/pic.png")).toBe(
      "remote"
    );
    expect(classifyMarkdownImageSrc("//cdn.example.com/pic.png")).toBe(
      "remote"
    );

    expect(
      classifyMarkdownImageSrc("data:image/png;base64,iVBORw0KGgo=")
    ).toBe("inline");
    expect(classifyMarkdownImageSrc("blob:http://localhost:1420/abc")).toBe(
      "inline"
    );

    expect(classifyMarkdownImageSrc("javascript:alert(1)")).toBe("invalid");
    expect(
      classifyMarkdownImageSrc("data:image/svg+xml;base64,PHN2Zz4=")
    ).toBe("invalid");
    expect(classifyMarkdownImageSrc("")).toBe("invalid");
    expect(classifyMarkdownImageSrc("#anchor")).toBe("invalid");
  });

  it("caches loaded local image data URLs and deduplicates concurrent IPC requests", async () => {
    const spy = vi
      .spyOn(api, "readLocalImageDataUrl")
      .mockResolvedValue("data:image/png;base64,AAAA");

    const [a, b] = await Promise.all([
      loadLocalImageDataUrl("./board.png", "/Users/demo/docs"),
      loadLocalImageDataUrl("./board.png", "/Users/demo/docs"),
    ]);
    expect(a).toBe("data:image/png;base64,AAAA");
    expect(b).toBe("data:image/png;base64,AAAA");
    expect(spy).toHaveBeenCalledTimes(1);
    expect(spy).toHaveBeenCalledWith("./board.png", "/Users/demo/docs");

    // Subsequent read hits LRU cache with zero IPC calls
    const c = await loadLocalImageDataUrl("./board.png", "/Users/demo/docs");
    expect(c).toBe("data:image/png;base64,AAAA");
    expect(spy).toHaveBeenCalledTimes(1);

    // Different baseDir uses a distinct cache key
    await loadLocalImageDataUrl("./board.png", "/Users/demo/other");
    expect(spy).toHaveBeenCalledTimes(2);
  });

  it("renders cached local images (absolute, file://, relative) and safe fallbacks in MarkdownBlock", () => {
    const dataUrl = "data:image/png;base64,iVBORw0KGgo=";
    localImageDataUrlCache.set(
      buildLocalImageCacheKey("/Users/demo/board.png", "/Users/demo/docs"),
      dataUrl
    );
    localImageDataUrlCache.set(
      buildLocalImageCacheKey(
        "file:///Users/demo/file_board.png",
        "/Users/demo/docs"
      ),
      dataUrl
    );
    localImageDataUrlCache.set(
      buildLocalImageCacheKey("./rel_board.png", "/Users/demo/docs"),
      dataUrl
    );

    const html = renderToStaticMarkup(
      React.createElement(MarkdownBlock, {
        baseDir: "/Users/demo/docs",
        content: [
          "![绝对路径图](/Users/demo/board.png)",
          "![文件协议图](file:///Users/demo/file_board.png)",
          "![相对路径图](./rel_board.png)",
          "![未缓存图](./uncached.png)",
        ].join("\n\n"),
      })
    );

    expect(html).toContain('src="data:image/png;base64,iVBORw0KGgo="');
    expect(html).toContain('alt="绝对路径图"');
    expect(html).toContain('alt="文件协议图"');
    expect(html).toContain('alt="相对路径图"');
    // Uncached local image shows loading status rather than a raw broken filesystem <img src="./uncached.png">
    expect(html).not.toContain('src="./uncached.png"');
    expect(html).toContain('role="status"');
    expect(html).toContain("未缓存图");
  });

  it("shows a clean fallback instead of a broken image when a relative image has no baseDir", () => {
    const html = renderToStaticMarkup(
      React.createElement(MarkdownBlock, {
        content: "![棋盘示意图](./board.png)",
      })
    );
    expect(html).not.toContain("<img ");
    expect(html).toContain("棋盘示意图");
    expect(html).toContain("./board.png");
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
