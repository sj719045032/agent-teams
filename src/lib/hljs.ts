import hljs from "highlight.js/lib/core";
import typescript from "highlight.js/lib/languages/typescript";
import javascript from "highlight.js/lib/languages/javascript";
import rust from "highlight.js/lib/languages/rust";
import python from "highlight.js/lib/languages/python";
import bash from "highlight.js/lib/languages/bash";
import json from "highlight.js/lib/languages/json";
import css from "highlight.js/lib/languages/css";
import xml from "highlight.js/lib/languages/xml";
import sql from "highlight.js/lib/languages/sql";
import yaml from "highlight.js/lib/languages/yaml";
import diff from "highlight.js/lib/languages/diff";
import go from "highlight.js/lib/languages/go";
import markdown from "highlight.js/lib/languages/markdown";

hljs.registerLanguage("typescript", typescript);
hljs.registerLanguage("ts", typescript);
hljs.registerLanguage("tsx", typescript);
hljs.registerLanguage("javascript", javascript);
hljs.registerLanguage("js", javascript);
hljs.registerLanguage("jsx", javascript);
hljs.registerLanguage("rust", rust);
hljs.registerLanguage("rs", rust);
hljs.registerLanguage("python", python);
hljs.registerLanguage("py", python);
hljs.registerLanguage("bash", bash);
hljs.registerLanguage("sh", bash);
hljs.registerLanguage("zsh", bash);
hljs.registerLanguage("shell", bash);
hljs.registerLanguage("json", json);
hljs.registerLanguage("css", css);
hljs.registerLanguage("html", xml);
hljs.registerLanguage("xml", xml);
hljs.registerLanguage("sql", sql);
hljs.registerLanguage("yaml", yaml);
hljs.registerLanguage("yml", yaml);
hljs.registerLanguage("diff", diff);
hljs.registerLanguage("go", go);
hljs.registerLanguage("markdown", markdown);
hljs.registerLanguage("md", markdown);

export { hljs };

/**
 * Splits highlight.js HTML output into balanced per-line HTML strings so
 * multi-line tokens (comments, template strings) stay valid on every row.
 */
export function splitHighlightedHtmlByLine(html: string): string[] {
  const lines: string[] = [];
  const openTags: string[] = [];
  let current = "";
  let i = 0;

  while (i < html.length) {
    const ch = html[i];
    if (ch === "\n") {
      if (openTags.length > 0) {
        current += "</span>".repeat(openTags.length);
      }
      lines.push(current);
      current = openTags.join("");
      i += 1;
      continue;
    }

    if (ch === "<") {
      const end = html.indexOf(">", i);
      if (end !== -1) {
        const tag = html.slice(i, end + 1);
        if (tag.startsWith("</span")) {
          openTags.pop();
        } else if (tag.startsWith("<span")) {
          openTags.push(tag);
        }
        current += tag;
        i = end + 1;
        continue;
      }
    }

    current += ch;
    i += 1;
  }

  if (openTags.length > 0) {
    current += "</span>".repeat(openTags.length);
  }
  lines.push(current);
  return lines;
}

/**
 * Highlights a code snippet into per-line HTML strings, returning `null`
 * if the language is unknown, content is huge, or highlighting fails.
 */
export function highlightCodeToLines(
  code: string,
  language: string
): string[] | null {
  if (!code || code.length > 250_000) return null;
  const normalized = language.toLowerCase().trim();
  if (!normalized || normalized === "text" || !hljs.getLanguage(normalized)) {
    return null;
  }
  try {
    const html = hljs.highlight(code, {
      language: normalized,
      ignoreIllegals: true,
    }).value;
    return splitHighlightedHtmlByLine(html);
  } catch {
    return null;
  }
}
