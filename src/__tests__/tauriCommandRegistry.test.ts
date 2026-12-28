/// <reference types="vite/client" />
import { describe, expect, it } from "vitest";
import apiSource from "../lib/api.ts?raw";
import rustSource from "../../src-tauri/src/lib.rs?raw";

function snakeToCamel(input: string): string {
  return input.replace(/_([a-z0-9])/g, (_, ch: string) => ch.toUpperCase());
}

/**
 * Splits a parameter list or object literal at top-level commas, respecting nested
 * generics (`<...>`), parentheses (`(...)`), braces (`{...}`), and brackets (`[...]`).
 */
function splitTopLevelCommas(raw: string): string[] {
  const parts: string[] = [];
  let cur = "";
  let depthAngle = 0;
  let depthRound = 0;
  let depthBrace = 0;
  let depthBracket = 0;
  let inSingle = false;
  let inDouble = false;
  let escaped = false;

  for (let i = 0; i < raw.length; i++) {
    const ch = raw[i];
    if (escaped) {
      cur += ch;
      escaped = false;
      continue;
    }
    if ((inSingle || inDouble) && ch === "\\") {
      cur += ch;
      escaped = true;
      continue;
    }
    if (!inDouble && ch === "'") {
      // Avoid toggling on Rust lifetime tokens like `'_,`
      const next = raw[i + 1] ?? "";
      if (next === "_" || /[a-z]/i.test(next)) {
        cur += ch;
        continue;
      }
      inSingle = !inSingle;
      cur += ch;
      continue;
    }
    if (!inSingle && ch === '"') {
      inDouble = !inDouble;
      cur += ch;
      continue;
    }
    if (inSingle || inDouble) {
      cur += ch;
      continue;
    }
    if (ch === "<") depthAngle++;
    else if (ch === ">" && depthAngle > 0) depthAngle--;
    else if (ch === "(") depthRound++;
    else if (ch === ")" && depthRound > 0) depthRound--;
    else if (ch === "{") depthBrace++;
    else if (ch === "}" && depthBrace > 0) depthBrace--;
    else if (ch === "[") depthBracket++;
    else if (ch === "]" && depthBracket > 0) depthBracket--;
    else if (
      ch === "," &&
      depthAngle === 0 &&
      depthRound === 0 &&
      depthBrace === 0 &&
      depthBracket === 0
    ) {
      parts.push(cur);
      cur = "";
      continue;
    }
    cur += ch;
  }
  if (cur.trim()) parts.push(cur);
  return parts;
}

function extractFrontendInvokes(apiSource: string): Map<string, string[]> {
  const result = new Map<string, string[]>();
  const invokeRe = /\binvoke\s*(?:<[\s\S]*?>)?\s*\(\s*"([a-z0-9_]+)"/g;
  let match: RegExpExecArray | null;

  while ((match = invokeRe.exec(apiSource)) !== null) {
    const cmdName = match[1];
    let idx = invokeRe.lastIndex;
    while (idx < apiSource.length && /\s/.test(apiSource[idx])) idx++;

    const keys: string[] = [];
    if (apiSource[idx] === ",") {
      idx++;
      while (idx < apiSource.length && /\s/.test(apiSource[idx])) idx++;
      if (apiSource[idx] === "{") {
        // Find matching closing brace
        let depth = 0;
        const start = idx + 1;
        let end = start;
        for (; idx < apiSource.length; idx++) {
          const ch = apiSource[idx];
          if (ch === "{") depth++;
          else if (ch === "}") {
            depth--;
            if (depth === 0) {
              end = idx;
              break;
            }
          }
        }
        const body = apiSource.slice(start, end);
        for (const entry of splitTopLevelCommas(body)) {
          const trimmed = entry.trim();
          if (!trimmed || trimmed.startsWith("...")) continue;
          const key = trimmed.split(":")[0].trim();
          if (/^[A-Za-z0-9_]+$/.test(key)) {
            keys.push(key);
          }
        }
      }
    }
    result.set(cmdName, keys.sort());
  }

  return result;
}

function extractRustCommands(rustSource: string): {
  defined: Map<string, string[]>;
  registered: Set<string>;
} {
  const defined = new Map<string, string[]>();
  const fnRe =
    /#\[tauri::command\]\s*(?:pub\s+)?(?:async\s+)?fn\s+([a-z0-9_]+)\s*\(([\s\S]*?)\)\s*(?:->|\{)/g;
  let match: RegExpExecArray | null;

  while ((match = fnRe.exec(rustSource)) !== null) {
    const fnName = match[1];
    const paramsRaw = match[2];
    const params: string[] = [];
    for (const part of splitTopLevelCommas(paramsRaw)) {
      const trimmed = part.trim();
      if (!trimmed) continue;
      const colonIdx = trimmed.indexOf(":");
      if (colonIdx === -1) continue;
      const paramName = trimmed.slice(0, colonIdx).trim();
      const paramType = trimmed.slice(colonIdx + 1).trim();
      if (
        paramType.includes("State<") ||
        paramType === "AppHandle" ||
        paramType.endsWith("::AppHandle")
      ) {
        continue;
      }
      params.push(snakeToCamel(paramName));
    }
    defined.set(fnName, params.sort());
  }

  const handlerMatch = rustSource.match(
    /tauri::generate_handler!\s*\[([\s\S]*?)\]/
  );
  const registered = new Set<string>();
  if (handlerMatch) {
    for (const token of handlerMatch[1].split(",")) {
      const name = token.replace(/\/\/.*$/gm, "").trim();
      if (/^[a-z0-9_]+$/.test(name)) {
        registered.add(name);
      }
    }
  }

  return { defined, registered };
}

describe("Tauri command registry parity (src/lib/api.ts <-> src-tauri/src/lib.rs)", () => {
  const frontendInvokes = extractFrontendInvokes(apiSource);
  const { defined: rustDefined, registered: rustRegistered } =
    extractRustCommands(rustSource);

  it("registers every frontend invoke() command in tauri::generate_handler!", () => {
    expect(frontendInvokes.size).toBeGreaterThan(50);

    const missingDefinitions: string[] = [];
    const missingRegistrations: string[] = [];

    for (const cmdName of frontendInvokes.keys()) {
      if (!rustDefined.has(cmdName)) {
        missingDefinitions.push(cmdName);
      }
      if (!rustRegistered.has(cmdName)) {
        missingRegistrations.push(cmdName);
      }
    }

    expect(missingDefinitions).toEqual([]);
    expect(missingRegistrations).toEqual([]);
  });

  it("registers every #[tauri::command] in tauri::generate_handler! with no orphans", () => {
    const unregistered = Array.from(rustDefined.keys())
      .filter((name) => !rustRegistered.has(name))
      .sort();
    expect(unregistered).toEqual([]);
  });

  it("aligns camelCase JS payload keys with Rust #[tauri::command] parameter names", () => {
    const mismatches: Array<{
      command: string;
      frontend: string[];
      rust: string[];
    }> = [];

    for (const [cmdName, frontendKeys] of frontendInvokes.entries()) {
      const rustKeys = rustDefined.get(cmdName);
      if (!rustKeys) continue;
      if (JSON.stringify(frontendKeys) !== JSON.stringify(rustKeys)) {
        mismatches.push({
          command: cmdName,
          frontend: frontendKeys,
          rust: rustKeys,
        });
      }
    }

    expect(mismatches).toEqual([]);
  });
});
