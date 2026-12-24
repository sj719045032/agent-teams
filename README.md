# Agent Teams

单总控跨项目多 Agent 编排桌面工作台（基于 **Tauri v2 + React 19 + Ant Design X + `@git-diff-view/react` + Rust + SQLite + `agy` CLI**）。

解决多项目、多会话并行开发时的上下文切换痛点：**你只跟一个“总控大管家”对话，由它自动跨项目派发任务、灵活创建 Git Worktree 隔离、后台盯进度，只在完成、报错、待拍板或超时卡住时主动汇报并弹出 macOS 原生通知。**

## 核心特性

- **极速常驻总控（`agy acp` 长连接 + 薄调度层）**：
  - 应用启动即后台预热常驻 ACP 进程，发消息、切模型（`session/set_model`）、重置上下文零冷启动；
  - 总控运行在隔离目录 `~/.agent-teams/master-workspace/`，严禁直接读写业务源码，仅通过内置本地 Streamable HTTP MCP 调度 13 个控制工具（派发、追问、查详情/Diff、停止、安全合并 Worktree、清理 Worktree、归档/取消归档、修改默认权限等）；
  - 任务状态持久化在本地 SQLite（`~/.agent-teams/data.db`），随时可重置总控对话而不丢失全局进度。
- **方案 A 极简双栏 + 专注验收层 + 迷你侧停模式**：
  - 左侧：基于 `@ant-design/x`（`<Bubble>` / `<Sender>` / `<Welcome>` / `<Prompts>`）的单一总控对话框，实时流式输出 + 顶栏随时切换总控模型。
  - 右侧：按优先级分组看板（`⚠ 待你处理` → `● 运行中` → `⏸ 已暂停·可续跑` → `✓ 已完成·待验收`），卡片展示真实 1 行结论摘要、模型与权限标签，支持「一键恢复续跑 / 全部恢复」「一键归档 / 取消归档」「搜索任务」与「按项目」视图。
  - 专注验收层：点击任意卡片弹出 90% 宽视图，基于 `<ThoughtChain>`、`<CodeHighlighter>`、懒加载 `<Mermaid>` 与 `<DiffView>`（真实语法高亮 + 双栏/单栏对比 + 行内词级高亮），支持子 Agent 实时直播流、多行 `<Sender>` 直接接管追问、随时切模型与权限、一键打开终端/IDE、安全合并与清理 Worktree。
  - 迷你模式：`⌘M` 或点顶部「迷你」一键缩成置顶 430×780 竖条贴屏边使用。
- **Turbo 权限与灵活 Worktree 隔离**：
  - 默认 `⚡ Turbo` 全自动无阻断（支持全局/项目/单任务切 `turbo` / `auto` / `accept-edits` / `plan`）；
  - 同项目并发或主仓有未提交改动时自动在 `~/.agent-teams/worktrees/` 建独立 Worktree + `agent/<slug>` 分支，支持项目级 `init_script` 与「默认执行约束」。

## 快捷键

- `⌘K`：聚焦总控大管家输入框
- `⌘N`：打开直接派活弹窗
- `⌘M`：切换迷你侧停模式
- `Esc`：关闭当前弹窗 / 专注验收层

## 运行与打包

```bash
# 安装依赖
pnpm install

# 启动桌面端开发模式（热更新）
pnpm tauri dev

# 打包 macOS 原生 .app
pnpm tauri build --bundles app
```

打包产物位于：`src-tauri/target/release/bundle/macos/Agent Teams.app`
