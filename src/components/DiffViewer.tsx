import React, { useMemo, useState } from "react";
import { DiffView, DiffModeEnum } from "@git-diff-view/react";
import { Loader2, Columns2, Rows2, WrapText } from "lucide-react";
import type { DiffResult } from "../types";
import { CopyButton } from "./CopyButton";

interface DiffViewerProps {
  diff: DiffResult | null;
  loading: boolean;
}

function inferLang(filePath: string): string {
  const ext = filePath.split(".").pop()?.toLowerCase() || "";
  const map: Record<string, string> = {
    ts: "typescript",
    tsx: "tsx",
    js: "javascript",
    jsx: "jsx",
    rs: "rust",
    py: "python",
    go: "go",
    json: "json",
    md: "markdown",
    css: "css",
    scss: "scss",
    html: "xml",
    yml: "yaml",
    yaml: "yaml",
    toml: "ini",
    sh: "bash",
    sql: "sql",
    sol: "solidity",
  };
  return map[ext] || "plaintext";
}

function splitRawDiffByFile(rawDiff: string): Map<string, string> {
  const map = new Map<string, string>();
  if (!rawDiff.trim()) return map;
  let currentPath: string | null = null;
  let buf: string[] = [];

  for (const line of rawDiff.split("\n")) {
    if (line.startsWith("diff --git ")) {
      if (currentPath && buf.length > 0) {
        map.set(currentPath, buf.join("\n"));
      }
      const match = line.match(/ b\/(.+)$/);
      currentPath = match ? match[1] : line;
      buf = [line];
    } else if (currentPath) {
      buf.push(line);
    }
  }
  if (currentPath && buf.length > 0) {
    map.set(currentPath, buf.join("\n"));
  }
  return map;
}

export const DiffViewer: React.FC<DiffViewerProps> = ({ diff, loading }) => {
  const [selectedFile, setSelectedFile] = useState<string | null>(null);
  const [splitView, setSplitView] = useState(true);
  const [wrapLines, setWrapLines] = useState(false);

  const patchByFile = useMemo(
    () => splitRawDiffByFile(diff?.rawDiff || ""),
    [diff?.rawDiff]
  );

  const visibleFiles = useMemo(() => {
    if (!diff) return [];
    if (selectedFile) {
      return diff.files.filter((f) => f.path === selectedFile);
    }
    return diff.files;
  }, [diff, selectedFile]);

  return (
    <div className="flex-1 flex min-h-0">
      {/* File List Sidebar */}
      <div className="w-64 shrink-0 border-r border-white/[0.06] bg-[#0b0e15] overflow-y-auto p-3 space-y-1">
        <div className="flex items-center justify-between px-2 py-1 text-[11px] font-semibold uppercase tracking-wider text-slate-500">
          <span>变更文件 ({diff?.files.length ?? 0})</span>
          {selectedFile && (
            <button
              onClick={() => setSelectedFile(null)}
              className="text-indigo-400 hover:text-indigo-300 normal-case cursor-pointer"
            >
              看全部
            </button>
          )}
        </div>

        {loading ? (
          <div className="py-10 flex justify-center">
            <Loader2 className="w-4 h-4 animate-spin text-indigo-400" />
          </div>
        ) : !diff?.isGitRepo ? (
          <p className="text-[12px] text-slate-500 px-2 py-4">
            当前项目目录不是 Git 仓库。
          </p>
        ) : diff.files.length === 0 ? (
          <p className="text-[12px] text-slate-500 px-2 py-4">暂无代码变更。</p>
        ) : (
          diff.files.map((f) => {
            const active = selectedFile === f.path;
            return (
              <button
                key={f.path}
                onClick={() =>
                  setSelectedFile(active ? null : f.path)
                }
                className={`w-full text-left px-2.5 py-2 rounded-lg text-[12px] transition-colors cursor-pointer ${
                  active
                    ? "bg-indigo-500/20 text-white border border-indigo-400/30"
                    : "text-slate-300 hover:bg-white/[0.05] border border-transparent"
                }`}
              >
                <div className="flex items-center gap-1.5">
                  <span
                    className={`text-[10px] font-mono font-bold px-1 rounded ${
                      f.status === "A"
                        ? "bg-emerald-500/20 text-emerald-300"
                        : f.status === "D"
                        ? "bg-rose-500/20 text-rose-300"
                        : "bg-amber-500/20 text-amber-300"
                    }`}
                  >
                    {f.status}
                  </span>
                  <span className="truncate font-mono text-[11.5px] flex-1">
                    {f.path.split("/").pop()}
                  </span>
                </div>
                <div className="flex items-center justify-between mt-1 text-[10.5px] font-mono text-slate-500">
                  <span className="truncate max-w-[140px]">{f.path}</span>
                  <span>
                    <span className="text-emerald-400">+{f.additions}</span>{" "}
                    <span className="text-rose-400">-{f.deletions}</span>
                  </span>
                </div>
              </button>
            );
          })
        )}
      </div>

      {/* Main @git-diff-view/react Panel */}
      <div className="flex-1 flex flex-col min-w-0 bg-[#080a0f]">
        <div className="h-9 px-4 border-b border-white/[0.06] flex items-center justify-between bg-[#0c0f17] shrink-0">
          <span className="text-[12px] font-mono text-slate-300 truncate">
            {selectedFile || `全部变更 (${diff?.files.length ?? 0} 个文件)`}
          </span>

          <div className="flex items-center gap-2">
            <button
              onClick={() => setWrapLines((w) => !w)}
              className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] border cursor-pointer ${
                wrapLines
                  ? "bg-indigo-500/20 text-indigo-200 border-indigo-400/30"
                  : "text-slate-400 border-white/[0.06] hover:text-slate-200"
              }`}
              title="切换自动换行"
            >
              <WrapText className="w-3 h-3" />
              换行
            </button>

            <div className="inline-flex p-0.5 rounded-lg bg-white/[0.04] border border-white/[0.06]">
              <button
                onClick={() => setSplitView(false)}
                className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] cursor-pointer ${
                  !splitView
                    ? "bg-indigo-500/25 text-indigo-200"
                    : "text-slate-400 hover:text-slate-200"
                }`}
              >
                <Rows2 className="w-3 h-3" />
                单栏
              </button>
              <button
                onClick={() => setSplitView(true)}
                className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] cursor-pointer ${
                  splitView
                    ? "bg-indigo-500/25 text-indigo-200"
                    : "text-slate-400 hover:text-slate-200"
                }`}
              >
                <Columns2 className="w-3 h-3" />
                双栏对比
              </button>
            </div>
          </div>
        </div>

        <div className="flex-1 overflow-auto p-4 space-y-4">
          {visibleFiles.length === 0 ? (
            <div className="h-full flex items-center justify-center text-slate-500 text-[13px]">
              暂无可展示的 Diff 内容
            </div>
          ) : (
            visibleFiles.map((f) => {
              const patch = patchByFile.get(f.path);
              const lang = inferLang(f.path);
              return (
                <div
                  key={f.path}
                  className="rounded-xl overflow-hidden border border-white/[0.08] bg-[#0b0e15]"
                >
                  <div className="px-3.5 py-2 bg-[#111522] border-b border-white/[0.06] flex items-center justify-between text-[12px] font-mono">
                    <div className="flex items-center gap-2 min-w-0">
                      <span
                        className={`text-[10px] font-bold px-1.5 py-0.5 rounded ${
                          f.status === "A"
                            ? "bg-emerald-500/20 text-emerald-300"
                            : f.status === "D"
                            ? "bg-rose-500/20 text-rose-300"
                            : "bg-amber-500/20 text-amber-300"
                        }`}
                      >
                        {f.status}
                      </span>
                      <span className="text-slate-200 truncate">{f.path}</span>
                    </div>
                    <div className="flex items-center gap-2 shrink-0">
                      <span className="text-[11px]">
                        <span className="text-emerald-400">+{f.additions}</span>{" "}
                        <span className="text-rose-400">-{f.deletions}</span>
                      </span>
                      <CopyButton
                        text={f.path}
                        label="路径"
                        title="复制文件路径"
                      />
                      {patch && (
                        <CopyButton
                          text={patch}
                          label="Diff"
                          title="复制该文件完整 Diff"
                        />
                      )}
                    </div>
                  </div>

                  {patch ? (
                    <DiffView
                      data={{
                        oldFile: { fileName: f.path, fileLang: lang },
                        newFile: { fileName: f.path, fileLang: lang },
                        hunks: [patch],
                      }}
                      diffViewMode={
                        splitView ? DiffModeEnum.Split : DiffModeEnum.Unified
                      }
                      diffViewTheme="dark"
                      diffViewHighlight
                      diffViewWrap={wrapLines}
                      diffViewFontSize={12}
                    />
                  ) : (
                    <div className="p-4 text-[12px] text-slate-500">
                      二进制文件或无文本差异预览
                    </div>
                  )}
                </div>
              );
            })
          )}
        </div>
      </div>
    </div>
  );
};
