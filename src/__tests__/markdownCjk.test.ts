import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import ReactMarkdown from "react-markdown";
import remarkCjkFriendly from "remark-cjk-friendly";
import remarkGfm from "remark-gfm";
import { describe, expect, it } from "vitest";
import { MarkdownBlock } from "../components/MarkdownBlock";
import {
  remarkAsciiAutolink,
  splitAsciiAutolinkUrl,
} from "../lib/remarkAsciiAutolink";

function renderMd(content: string, preserveLineBreaks = false): string {
  return renderToStaticMarkup(
    React.createElement(MarkdownBlock, { content, preserveLineBreaks })
  );
}

function renderRawRemark(content: string): string {
  return renderToStaticMarkup(
    React.createElement(
      ReactMarkdown,
      { remarkPlugins: [remarkGfm, remarkAsciiAutolink, remarkCjkFriendly] },
      content
    )
  );
}

function extractLinks(html: string): Array<{ href: string; text: string }> {
  const matches: Array<{ href: string; text: string }> = [];
  const re = /<a\b[^>]*href="([^"]*)"[^>]*>([\s\S]*?)<\/a>/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(html)) !== null) {
    matches.push({ href: m[1], text: m[2] });
  }
  return matches;
}

describe("MarkdownBlock CJK-friendly emphasis", () => {
  it("renders bold emphasis wrapping CJK punctuation followed directly by CJK text", () => {
    const html = renderMd(
      "**《修复产出结论截断与轨迹丢失》**已完成**「只读排查」**与**（自动放行）**验证。"
    );
    expect(html).toContain("<strong");
    expect(html).toContain("《修复产出结论截断与轨迹丢失》</strong>已完成");
    expect(html).toContain("「只读排查」</strong>与");
    expect(html).toContain("（自动放行）</strong>验证。");
    expect(html).not.toContain("**");
  });

  it("preserves literal asterisks inside inline code and fenced code blocks", () => {
    const html = renderMd("示例代码 `**《原样保留》**` 不受影响。");
    expect(html).toContain("**《原样保留》**");
    expect(html).not.toContain("<strong");
  });
});

describe("MarkdownBlock ASCII-only autolinks with CJK punctuation & non-ASCII", () => {
  it("stops autolinks before full-width CJK punctuation such as （ ） 、 。 ， 「 」 《 》 【 】", () => {
    const cases: Array<{ input: string; expectedUrl: string; tail: string }> = [
      {
        input: "参见 https://example.com/a（说明）",
        expectedUrl: "https://example.com/a",
        tail: "</a>（说明）",
      },
      {
        input: "参见（https://example.com/a）",
        expectedUrl: "https://example.com/a",
        tail: "</a>）",
      },
      {
        input: "参见 https://example.com/a。",
        expectedUrl: "https://example.com/a",
        tail: "</a>。",
      },
      {
        input: "参见 https://example.com/a，详见下文",
        expectedUrl: "https://example.com/a",
        tail: "</a>，详见下文",
      },
      {
        input: "参见「https://example.com/a」与【https://example.com/b】！",
        expectedUrl: "https://example.com/a",
        tail: "</a>」与【",
      },
      {
        input: "参见 https://example.com/（根路径）",
        expectedUrl: "https://example.com/",
        tail: "</a>（根路径）",
      },
    ];

    for (const c of cases) {
      const html = renderMd(c.input);
      const links = extractLinks(html);
      expect(links.length).toBeGreaterThanOrEqual(1);
      expect(links[0]).toEqual({ href: c.expectedUrl, text: c.expectedUrl });
      expect(html).toContain(c.tail);
    }
  });

  it("splits multiple URLs separated by Chinese punctuation without spaces", () => {
    const html = renderMd(
      "参考 https://a.example.com/1、https://b.example.com/2、https://c.example.com/3。"
    );
    expect(extractLinks(html)).toEqual([
      { href: "https://a.example.com/1", text: "https://a.example.com/1" },
      { href: "https://b.example.com/2", text: "https://b.example.com/2" },
      { href: "https://c.example.com/3", text: "https://c.example.com/3" },
    ]);
    expect(html).toContain("</a>、");
    expect(html).toContain("</a>。");

    const wwwHtml = renderMd("（www.example.com/a、www.example.org/b）");
    expect(extractLinks(wwwHtml)).toEqual([
      { href: "http://www.example.com/a", text: "www.example.com/a" },
      { href: "http://www.example.org/b", text: "www.example.org/b" },
    ]);
    expect(wwwHtml).toContain("（<a ");
    expect(wwwHtml).toContain("</a>）");
  });

  it("truncates URLs before non-ASCII text and strips trailing ASCII punctuation before CJK", () => {
    expect(extractLinks(renderMd("访问 https://example.com中文说明"))).toEqual([
      { href: "https://example.com", text: "https://example.com" },
    ]);
    expect(
      extractLinks(renderMd("访问 https://example.com/path中文说明"))
    ).toEqual([
      { href: "https://example.com/path", text: "https://example.com/path" },
    ]);

    const dotBeforeCjk = renderMd("访问 https://example.com/path.中文");
    expect(extractLinks(dotBeforeCjk)).toEqual([
      { href: "https://example.com/path", text: "https://example.com/path" },
    ]);
    expect(dotBeforeCjk).toContain("</a>.中文");

    const asciiParenBeforeCjk = renderMd("访问 https://example.com/a(中文说明)");
    expect(extractLinks(asciiParenBeforeCjk)).toEqual([
      { href: "https://example.com/a", text: "https://example.com/a" },
    ]);
    expect(asciiParenBeforeCjk).toContain("</a>(中文说明)");

    // Invalid non-ASCII domains after scheme/www must not produce broken links
    expect(extractLinks(renderMd("无效链接 https://中文 或 www.中文"))).toEqual(
      []
    );
  });

  it("keeps subsequent Markdown formatting intact when immediately following CJK punctuation after a URL", () => {
    const boldAfterUrl = renderMd("参见 https://example.com/a（**重点说明**）");
    expect(extractLinks(boldAfterUrl)).toEqual([
      { href: "https://example.com/a", text: "https://example.com/a" },
    ]);
    expect(boldAfterUrl).toContain("</a>（<strong");
    expect(boldAfterUrl).toContain("重点说明</strong>）");

    const codeAfterUrl = renderMd("参见 https://example.com/a、`pnpm test`");
    expect(extractLinks(codeAfterUrl)).toEqual([
      { href: "https://example.com/a", text: "https://example.com/a" },
    ]);
    expect(codeAfterUrl).toContain("</a>、<code");
    expect(codeAfterUrl).toContain("pnpm test</code>");

    const mdLinkAfterUrl = renderMd(
      "参见 https://example.com/a，详见[文档](https://bar.example.com)"
    );
    expect(extractLinks(mdLinkAfterUrl)).toEqual([
      { href: "https://example.com/a", text: "https://example.com/a" },
      { href: "https://bar.example.com", text: "文档" },
    ]);

    const wrappedBold = renderMd("**https://example.com/a**（说明）");
    expect(extractLinks(wrappedBold)).toEqual([
      { href: "https://example.com/a", text: "https://example.com/a" },
    ]);
    expect(wrappedBold).toContain("<strong");
    expect(wrappedBold).toContain("</strong>（说明）");

    const wrappedDel = renderMd("~~https://example.com/a~~（已废弃）");
    expect(extractLinks(wrappedDel)).toEqual([
      { href: "https://example.com/a", text: "https://example.com/a" },
    ]);
    expect(wrappedDel).toContain("<del>");
    expect(wrappedDel).toContain("</del>（已废弃）");
  });

  it("preserves balanced ASCII parentheses, query params, fragments, ports, and percent-encoded paths", () => {
    const wikiUrl = "https://en.wikipedia.org/wiki/Rust_(programming_language)";
    expect(extractLinks(renderMd(`参见 ${wikiUrl} 了解更多`))).toEqual([
      { href: wikiUrl, text: wikiUrl },
    ]);

    const wrappedWiki = renderMd(`参见 (${wikiUrl}) 了解更多`);
    expect(extractLinks(wrappedWiki)).toEqual([
      { href: wikiUrl, text: wikiUrl },
    ]);
    expect(wrappedWiki).toContain("</a>) 了解更多");

    const wikiBeforeCjk = renderMd(`参见 ${wikiUrl}（维基百科）`);
    expect(extractLinks(wikiBeforeCjk)).toEqual([
      { href: wikiUrl, text: wikiUrl },
    ]);
    expect(wikiBeforeCjk).toContain("</a>（维基百科）");

    const wrappedWikiBeforeCjk = renderMd(`参见 (${wikiUrl})（维基百科）`);
    expect(extractLinks(wrappedWikiBeforeCjk)).toEqual([
      { href: wikiUrl, text: wikiUrl },
    ]);
    expect(wrappedWikiBeforeCjk).toContain("</a>)（维基百科）");

    const queryHtml = renderMd(
      "接口 https://example.com:8443/search?a=1&b=2&tags[0]=ts#sec-1（查询参数）"
    );
    expect(extractLinks(queryHtml)).toEqual([
      {
        href: "https://example.com:8443/search?a=1&amp;b=2&amp;tags%5B0%5D=ts#sec-1",
        text: "https://example.com:8443/search?a=1&amp;b=2&amp;tags[0]=ts#sec-1",
      },
    ]);
    expect(queryHtml).toContain("</a>（查询参数）");

    // Nested balanced parens, uppercase schemes, and consecutive trailing ASCII punctuation before CJK
    const nestedParenHtml = renderMd(
      "详见 (https://example.com/a_(b_(c)))（嵌套括号）与 HTTPS://EXAMPLE.COM/UP?!。"
    );
    expect(extractLinks(nestedParenHtml)).toEqual([
      {
        href: "https://example.com/a_(b_(c))",
        text: "https://example.com/a_(b_(c))",
      },
      {
        href: "HTTPS://EXAMPLE.COM/UP",
        text: "HTTPS://EXAMPLE.COM/UP",
      },
    ]);
    expect(nestedParenHtml).toContain("</a>)（嵌套括号）");
    expect(nestedParenHtml).toContain("</a>?!。");

    const pctHtml = renderMd(
      "文档 https://example.com/path/%E4%B8%AD%E6%96%87（UTF-8 编码）"
    );
    expect(extractLinks(pctHtml)).toEqual([
      {
        href: "https://example.com/path/%E4%B8%AD%E6%96%87",
        text: "https://example.com/path/%E4%B8%AD%E6%96%87",
      },
    ]);
    expect(pctHtml).toContain("</a>（UTF-8 编码）");

    const localhostHtml = renderMd(
      "本地回调 http://localhost:3000/cb?next=https://example.com/a（测试）"
    );
    expect(extractLinks(localhostHtml)).toEqual([
      {
        href: "http://localhost:3000/cb?next=https://example.com/a",
        text: "http://localhost:3000/cb?next=https://example.com/a",
      },
    ]);
    expect(localhostHtml).toContain("</a>（测试）");

    const entityTrailHtml = renderMd("参见 https://example.com/a?x=1&amp;（注）");
    expect(extractLinks(entityTrailHtml)).toEqual([
      {
        href: "https://example.com/a?x=1",
        text: "https://example.com/a?x=1",
      },
    ]);
    expect(entityTrailHtml).toContain("</a>&amp;（注）");
  });

  it("handles transform-layer fallbacks, tables, explicit links, code, and preserveLineBreaks safely", () => {
    // Decoded entity before www. exercises the fromMarkdown transform path
    const entityBeforeWww = renderMd("&quot;www.example.com/a_(b)（注）");
    expect(extractLinks(entityBeforeWww)).toEqual([
      { href: "http://www.example.com/a_(b)", text: "www.example.com/a_(b)" },
    ]);
    expect(entityBeforeWww).toContain("</a>（注）");

    // Explicit Markdown links & angle-bracket autolinks remain untouched
    const explicitHtml = renderMd(
      "[文档](https://example.com/a?x=1)（说明）与 <https://example.com/b>。"
    );
    expect(extractLinks(explicitHtml)).toEqual([
      { href: "https://example.com/a?x=1", text: "文档" },
      { href: "https://example.com/b", text: "https://example.com/b" },
    ]);

    // Link labels containing bare URLs must not create nested <a> tags
    const nestedLabelHtml = renderMd(
      "[查看 https://example.com/a](https://other.example.com)"
    );
    expect(extractLinks(nestedLabelHtml)).toEqual([
      {
        href: "https://other.example.com",
        text: "查看 https://example.com/a",
      },
    ]);

    // Inline code must never be autolinked
    expect(
      extractLinks(renderMd("命令 `https://example.com/a（说明）` 原样保留"))
    ).toEqual([]);

    // GFM tables remain intact alongside ASCII autolinks
    const tableHtml = renderMd(
      "| 链接 | 备注 |\n| --- | --- |\n| https://example.com/a（主站） | 正常 |"
    );
    expect(tableHtml).toContain("<table");
    expect(extractLinks(tableHtml)).toEqual([
      { href: "https://example.com/a", text: "https://example.com/a" },
    ]);
    expect(tableHtml).toContain("</a>（主站）</td>");

    // Email autolinks followed by CJK punctuation never swallow trailing CJK text
    const emailHtml = renderMd("联系：\ncontact@example.com（邮箱）");
    expect(emailHtml).toContain(">contact@example.com</a>（邮箱）");

    // `www.*@domain` must stay a mailto: email autolink (not hijacked as http://)
    const wwwEmailRaw = renderRawRemark(
      "联系 www.admin@example.com 与 www.support@example.com（客服）"
    );
    expect(extractLinks(wwwEmailRaw)).toEqual([
      {
        href: "mailto:www.admin@example.com",
        text: "www.admin@example.com",
      },
      {
        href: "mailto:www.support@example.com",
        text: "www.support@example.com",
      },
    ]);
    expect(wwwEmailRaw).toContain("</a>（客服）");
    const wwwEmailBlock = renderMd("联系 www.admin@example.com（客服）");
    expect(wwwEmailBlock).not.toContain("http://www.admin@example.com");
    expect(wwwEmailBlock).toContain(">www.admin@example.com</a>（客服）");

    // Paired empty parentheses `()` at the end of a URL must be preserved
    // in both micromark and transform-layer paths
    const emptyParenCases = [
      {
        input: "调用 https://example.com/api/fn()（说明）",
        url: "https://example.com/api/fn()",
        tail: "</a>（说明）",
      },
      {
        input: "调用 (https://example.com/api/fn())（说明）",
        url: "https://example.com/api/fn()",
        tail: "</a>)（说明）",
      },
      {
        input: "调用 https://example.com/a_(b)()（说明）",
        url: "https://example.com/a_(b)()",
        tail: "</a>（说明）",
      },
      {
        input: "&quot;https://example.com/api/fn()（说明）",
        url: "https://example.com/api/fn()",
        tail: "</a>（说明）",
      },
    ];
    for (const c of emptyParenCases) {
      const html = renderMd(c.input);
      expect(extractLinks(html)).toEqual([{ href: c.url, text: c.url }]);
      expect(html).toContain(c.tail);
    }

    // Invalid domains with `_` in the last two segments must be rejected by BOTH
    // micromark and transform layers, while valid `_` in earlier segments and
    // italic `_https://example.com_` still work
    expect(extractLinks(renderMd("https://example.com_/a"))).toEqual([]);
    expect(extractLinks(renderMd("&quot;https://example.com_/a"))).toEqual([]);
    expect(extractLinks(renderMd("www.example.com_/a"))).toEqual([]);
    expect(extractLinks(renderMd("&quot;www.example.com_/a"))).toEqual([]);
    expect(extractLinks(renderMd("https://a_b.example.com/ok（正常）"))).toEqual([
      {
        href: "https://a_b.example.com/ok",
        text: "https://a_b.example.com/ok",
      },
    ]);
    const italicUrlHtml = renderMd("_https://example.com_（斜体）");
    expect(extractLinks(italicUrlHtml)).toEqual([
      { href: "https://example.com", text: "https://example.com" },
    ]);
    expect(italicUrlHtml).toContain("<em>");
    expect(italicUrlHtml).toContain("</em>（斜体）");

    // preserveLineBreaks mode uses the same ASCII autolink rules
    const breaksHtml = renderMd("https://example.com/a（说明）\n第二行", true);
    expect(extractLinks(breaksHtml)).toEqual([
      { href: "https://example.com/a", text: "https://example.com/a" },
    ]);
    expect(breaksHtml).toMatch(/<\/a>（说明）<br\s*\/>\s*第二行/);
  });

  it("splitAsciiAutolinkUrl trims trailing punctuation while restoring balanced parentheses", () => {
    expect(splitAsciiAutolinkUrl("example.com/Foo_(bar)).")).toEqual([
      "example.com/Foo_(bar)",
      ").",
    ]);
    expect(splitAsciiAutolinkUrl("example.com/api/fn()")).toEqual([
      "example.com/api/fn()",
      "",
    ]);
    expect(splitAsciiAutolinkUrl("example.com/api/fn().")).toEqual([
      "example.com/api/fn()",
      ".",
    ]);
    expect(splitAsciiAutolinkUrl("example.com/api/fn())")).toEqual([
      "example.com/api/fn()",
      ")",
    ]);
    expect(splitAsciiAutolinkUrl("example.com/a_(b)()(")).toEqual([
      "example.com/a_(b)()",
      "(",
    ]);
    expect(splitAsciiAutolinkUrl("example.com/a(")).toEqual([
      "example.com/a",
      "(",
    ]);
    expect(splitAsciiAutolinkUrl("example.com/a?x=1&amp;).")).toEqual([
      "example.com/a?x=1",
      "&amp;).",
    ]);
  });
});
