# Agent Teams

面向多仓库开发的 AI 编程任务编排桌面工作台，提供统一的总控对话入口（基于 **Tauri v2 + React 19 + Rust + SQLite + `@git-diff-view/react` + 多 CLI 引擎（`agy` / `codex` / `claude`）**）。

解决多项目、多会话并行开发时的上下文切换痛点：**你只需与一个“总控大管家”对话，由它跨仓库调度后台子 Agent、编排 DAG 依赖、组建异构协作小队、自动创建 Git Worktree 隔离并后台盯进度，只在任务完成、报错、待审批/提问或静默超时时主动汇报并弹出原生桌面通知。**

## 核心功能

- **多 CLI 引擎自由指派（`agy` / `codex` / `claude`）**：
  - 内置 `ProviderRegistry` 统一适配 Antigravity（`agy`）、OpenAI Codex（`codex`）与 Claude Code（`claude`），自动探测本机 CLI 安装状态与版本（支持自定义二进制路径覆盖）；
  - 所有 Worker 统一通过双向交互协议运行（`agy acp` / `claude` stream-json stdio / `codex app-server`）；总控与子 Agent 可独立选配引擎，既支持每次派发自由指派，也支持对已有任务中途无缝切换引擎交接（`engine_handoff`）。
- **任务编排与后台执行**：
  - 总控统一派发并调度后台 Worker 池，支持全局并发上限（默认 4，范围 1~16）与每项目并发限制的优先级队列；
  - 支持单引擎重型任务透传原生多 Agent（`agy /swarm`、`claude` 原生 Agent Teams、`codex multi_agent_v2`），以及跨引擎/跨仓库**异构协作小队**（独立留言板、`@mention` 自动休眠唤醒、共享/隔离 Worktree、互唤轮次熔断与自动收敛合并汇报）；
  - 支持子 Agent 实时流式输出与执行时间线、图片附件（粘贴截图 / 拖入图片 / 文件选取）透传、静默超时看门狗（默认 8 分钟）以及应用重启后中断任务自动巡检收敛。
- **DAG 依赖编排**：
  - 派发任务支持通过 `depends_on` 声明前置依赖，内置 DFS 环路检测；
  - 下游任务自动排队，待所有前置任务完成后自动接力执行，并将上游分支、Diff 统计与结果摘要以 `<UPSTREAM_HANDOFF>` 结构化注入下游上下文，同时自动识别上游失败/中止阻塞。
- **Worktree 隔离**：
  - 支持 `auto` / `direct` / `worktree` 三种工作区策略；在 `auto` 模式下，同项目存在并发任务或主工作区有未提交改动时，自动在 `~/.agent-teams/worktrees/` 创建独立 Git Worktree 与 `agent/<slug>-<short_id>` 分支；
  - 支持项目级 `init_script`（经命令安全护栏校验并带 60 秒超时保护）、小队成员按需共享同一 Worktree（`share_workdir_with`）以及孤儿 Worktree 自动回收（GC）。
- **权限模式（`turbo` / `auto` / `accept-edits` / `plan`）**：
  - 统一的 4 档权限模型（`plan < accept-edits < auto < turbo`）与 6 级工具信任分级（`InternalSafe` / `ReadOnly` / `WorkspaceWrite` / `ExternalTool` / `ShellExec` / `InteractiveQuestion`），由 `PermissionPolicy` 单一入口判定并自动映射到各 CLI 原生权限参数；
  - 权限模式与审批裁决严格由用户在界面控制（总控仅可降级为只读规划，不可提权、不可修改全局权限策略或代点审批）；子 Agent 触发权限拦截或交互式提问进入 `waiting_input` 时，通过实时审批/选项卡片支持「允许本次 / 本任务放行 / 拒绝」及结构化选项回复。
- **全局偏好与模型配置**：
  - 所有配置集中持久化在本地 SQLite（`~/.agent-teams/data.db`），既可在设置弹窗（引擎与模型 / 偏好设置 / 诊断与统计）调整，也可通过总控对话修改非权限类偏好；
  - 支持动态拉取/发现各 CLI 可用模型与 `<model>@<effort>` 推理强度选择，内置中英文双语切换（`zh-CN` / `en-US`）、运行遥测统计（运行次数、成功率、Token、平均耗时）及一键导出脱敏诊断包（Markdown + JSON）。
- **项目接入与扫描**：
  - 支持按指定目录扫描本地 `.git` 仓库（1~3 层深度，自动跳过隐藏目录与系统目录）并在对话卡片中一键接入；
  - 支持直接从 Finder 拖入目录、系统文件夹选择器或总控对话管理项目（极简模型：名称、本地路径与可选备注）。
- **Diff 查看与 Git 历史**：
  - 毫秒级直出项目工作区改动、最新提交（`HEAD`）或任意指定 commit 的双栏/单栏 Diff，以及仓库分支、未提交文件数与近期提交历史，**全程不启动子 Agent**；
  - 内置 `@git-diff-view/react` 语法高亮、行内词级对比、自动换行与提交快速切换；单任务验收抽屉整合「摘要 / 执行时间线 / 代码 Diff」三视图。
- **合并 / 清理 Worktree**：
  - 支持将 Worktree 隔离任务的改动安全合并回主分支（项目级 Git 锁保护、主仓状态校验、遇冲突自动中止并报告冲突文件列表）；
  - 支持一键清理隔离 Worktree 目录与临时 `agent/*` 分支；协作小队安全解散时仅自动清理无未合并改动的临时 Worktree，存在未合并改动时自动保留并提示验收。
- **任务归档与续跑**：
  - 支持随时中止运行中任务、对暂停或报错任务一键续跑（支持同任务切换引擎接力，会话损坏时自动降级重建上下文续跑），以及向子 Agent 追问与补充要求；
  - 支持单条归档、一键批量归档已完成任务、取消归档与永久删除（连带清理关联 Worktree）。
- **桌面通知**：
  - 任务完成、执行失败、等待权限审批/提问或超过静默阈值卡住时，主动推送原生桌面通知（可在全局偏好中开关）。
- **IDE / 终端联动**：
  - 支持在顶部浮层、交互卡片、验收抽屉或总控对话中一键用外部 IDE（默认 `code`，支持 `cursor`、`open -a Cursor` 等，内置防 Shell 注入校验）或系统终端打开任意项目及 Worktree 工作区。

## 项目特色

- **极薄调度层**：
  - 总控运行在隔离目录 `~/.agent-teams/master-workspace/`，严格禁止直接读写业务源码，也绝不为查看 Diff 或 Git 历史启动子 Agent；
  - 每轮自动注入 `<LIVE_WORKSPACE_STATE>` 实时快照减少冗余调用；使用 `agy` 总控时启动即预热 `agy acp` 常驻长连接实现零冷启动，支持多总控会话与随时重置对话上下文而不丢失 SQLite 全局任务进度。
- **多引擎混用**：
  - 通过统一的 `AgentCliProvider` 抽象、工具归一化器（`ToolDescriptor`）与双向交互执行池，在同一工作台内自由混用 `agy`、`codex`、`claude`——单引擎深挖透传原生多 Agent，跨引擎分工由异构小队协作总线承接，单任务亦可中途无缝换引擎接力。
- **桌面原生体验（Tauri v2 + React 19 + Rust + SQLite）**：
  - Cargo Workspace 编译期隔离纯 Rust 领域内核（`crates/agent-teams-core`，零 `tauri` 依赖）与 `src-tauri` 薄桌面壳（详见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)）；
  - 本地 SQLite 持久化、React 19 + `useSyncExternalStore` 集中状态管理、懒加载 Mermaid 图表与原生代码 Diff 渲染；支持 Finder 拖拽文件夹与图片附件、顶部独立任务与小队透明浮层、堆叠抽屉与宽屏分屏钉住（Split-Pin）、交互式新手指引以及 `⌘M` 一键切换置顶迷你侧停模式（430×780）。
- **内嵌 `axum` MCP 服务**：
  - Rust 后端启动时自动在本地随机端口拉起基于 `axum` 的 Streamable HTTP MCP Server，按安全平面物理隔离并采用随机 UUID Token 鉴权与 `0600` 配置文件隔离：
    - **编排面**（`127.0.0.1:<port>/mcp/<token>`）：向总控暴露 30 个结构化编排工具，覆盖项目扫描与管理、任务派发与续跑、DAG 编排、协作小队管理、Git 历史与直出 Diff、Worktree 合并与清理、全局设置、遥测诊断及 IDE/终端联动；
    - **协作面**（`127.0.0.1:<port>/mcp/team/<token>/<team_id>/<task_id>`）：仅挂载给小队 Worker，只暴露 `team_roster`、`team_read`、`team_post` 3 个受限留言板工具。
- **实时交互卡片与快捷动作**：
  - 单一总控对话画布结合声明式插件化 `<ui_cards>` 实时交互卡片（任务列表、项目列表、全局配置、Diff 摘要、仓库扫描、Git 提交记录）与上下文 `<next_actions>` 快捷动作按钮；
  - 输入栏内置 `/` 斜杠指令面板（`/add`、`/config`、`/status`、`/diff`、`/team`、`/swarm`、`/fix`、`/plan`、`/review`、`/merge`、`/clean`、`/guide`）与 `@` 项目/活跃任务自动补全。

## 快捷键

- `⌘K`：聚焦总控大管家输入框
- `⌘M`：切换迷你侧停模式（置顶 430×780 浮窗）
- `Esc`：关闭当前浮层 / 抽屉 / 设置弹窗
- 输入 `/` 唤起快捷指令面板，输入 `@` 快速引用已接入项目或活跃任务

## 运行与打包

```bash
# 安装依赖
pnpm install

# 启动桌面端开发模式（热更新）
pnpm tauri dev

# 打包 macOS 原生 .app
pnpm tauri build --bundles app
```

打包产物位于：`target/release/bundle/macos/Agent Teams.app`
