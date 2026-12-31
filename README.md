# Baton

> **「重内核、极薄界面」的个人多 Agent 总控台（Chief-of-Staff）+ PR-Centric 交付闭环**

Baton 是面向多仓库研发与技术调研的 AI 编程编排桌面工作台（macOS First：Apple Silicon & Intel），基于 **Tauri v2 + React 19 + TypeScript + Tailwind CSS v4 + Rust（`axum` + `rusqlite`）+ SQLite** 构建，统一调度 **Antigravity（`agy`）、OpenAI Codex（`codex`）与 Claude Code（`claude`）** 三家 CLI 引擎。

你只需在一个极简单画布里与「总控大管家」自然语言对话：由它跨仓库（或零仓库通用工作区）派发后台子 Agent、编排 DAG 依赖、组建异构协作小队、按需创建 Git Worktree 隔离并在后台盯进度；你只需在任务完成、报错、待审批/提问或静默超时时介入——扫一眼改动文件清单，**一键推分支提 PR / 推送更新**，或本地合入 / 跳转外部 IDE 精审。

---

## 下载与快速开始（macOS）

### 前置条件
- 本机至少安装并登录一个受支持的 CLI 引擎：`agy`、`claude` 或 `codex`
- （可选）安装并登录 GitHub CLI（`gh`），用于 GitHub 仓库一键自动创建 PR（未安装或使用 GitLab / Bitbucket 时自动降级为浏览器 PR 链接）

### 安装桌面端
1. 前往 [GitHub Releases](https://github.com/sj719045032/agent-teams/releases) 下载对应架构的 `.dmg` 安装包：
   - **Apple Silicon（M1/M2/M3/M4）**：`*_aarch64.dmg`
   - **Intel Mac**：`*_x64.dmg`
2. 拖入 `Applications` 目录启动。
   > **提示（未公证构建首次打开）**：若 macOS 提示“无法验证开发者”或“已损坏”，在终端执行一次以下命令解除隔离属性即可：
   > ```bash
   > xattr -cr "/Applications/Baton.app"
   > ```
3. 应用内置 **自动更新**（基于 Tauri Updater + GitHub Releases 签名校验），并在设置页提供当前版本展示与一键「检查更新」。

---

## 产品定位与边界

- **核心工作流**：一句话派活 → 多引擎并发执行与异构自检 → 轻量改动文件巡检 → 一键推分支提 PR / 本地合入 / 外部 IDE 精审。
- **单引擎深挖 vs 跨引擎协同**：
  - **单引擎复杂任务**：直接透传官方原生多 Agent（`agy /swarm`、`claude` 原生 Agent Teams、`codex multi_agent_v2`），不重复造轮子；
  - **跨引擎分工 / 交叉评审 / 跨仓库联动**：由自研 **Agent Team 协作总线**（隔离留言板 + `@mention` 休眠唤醒 + 共享/隔离 Worktree）承接。
- **有仓库开发 + 无仓库通用调研统一模型**：
  - 绑定本地代码仓的任务自动走 Git Worktree 隔离与 PR 交付闭环；
  - 不涉及特定仓库的技术调研、方案对比或多引擎复核任务（含调研小队），无需提前接入文件夹，系统自动路由到内置通用工作区（`~/.baton/workspace/<任务-短ID>/`），卡片显示柔和的 `通用` 标签，删除任务时自动清理独占子目录。
- **明确绝不做（Not-To-Do）**：
  - 不内置 PTY 终端、代码编辑器或内嵌浏览器（重度编辑与调试交还本机外部 IDE 与系统终端）；
  - 不做多标签页工作区或左侧文件树，保持单一总控画布；
  - 不做独立本地 Git / Diff 客户端或提交历史浏览器（仅在任务抽屉提供轻量改动文件清单、按需只读预览与原始补丁折叠）；
  - 不做重型 Ticket / 看板系统。

---

## 核心功能

### 1. 多 CLI 引擎统一适配（`agy` / `codex` / `claude`）
- **统一注册与探针**：内置 `ProviderRegistry` 自动探测本机 `agy`、`codex`、`claude` 安装状态与版本，支持自定义二进制路径覆盖与动态拉取可用模型（含 `<model>@<effort>` 推理强度选择）。
- **全双向交互协议池**：所有 Worker 统一运行在双向交互协议之上——`agy acp`、`claude` stream-json stdio、`codex app-server`，实时流式输出思考预览与步骤、挂载协作总线并响应权限审批与多选提问。
- **自由指派与无缝换引擎接力**：总控与子 Agent 独立配置引擎与模型（输入栏内置 `EngineConfigPopover` 快捷切换）；`agy` 总控默认优先选用低延迟模型并启动预热常驻 ACP 连接；`/status` 走纯内存零 LLM 极速通道。已有任务支持中途切换引擎续跑（`engine_handoff`），完整延续历史上下文与 Worktree。

### 2. 单画布卡片工作台与长会话管理
- **极简顶栏浮层**：顶栏按执行面与资源面分离提供「独立任务」「协作小队」「工作流（存在工作流时渐进显露，支持多工作流与跨项目展示、步骤下钻与暂停/恢复/取消）」及纯粹资源视图的「已接入项目（支持实时搜索过滤）」浮层胶囊，各领域实体严格隔离展示。
- **结构化交互卡片与快捷动作**：后端在持久化边界（`directives.rs`）单点提取 `<ui_cards>` 与 `<next_actions>` 为 SQLite 一等公民结构化字段，前端零字符串解析：
  - `tasks`（`live-singleton`）：实时任务与小队状态总览，旧消息自动折叠为单行跳转存根避免重复订阅；同任务/同小队多轮对话自动「单活去重」仅在最新消息保留完整实时卡片；
  - `projects`（`live-singleton`）：已接入项目列表与快捷操作；
  - `repos`（`snapshot`）：本地 `.git` 仓库扫描结果（1~3 层深度），支持卡片内一键接入；
  - `sessions`（`snapshot`）：历史归档总控会话卡片，支持一键直接恢复历史对话；
  - 所有交互卡片均支持折叠并按消息维度持久化折叠状态。
- **按真实上下文比例自动压缩 & 历史会话恢复**：基于各 CLI 原生上报的真实 Token / Context Window 占用比例在空闲间隙静默触发三段式结构化压缩，并保留最近热尾上下文；重置/新会话自动静默归档旧会话，随时可按需召回或一键还原。
- **语义化深浅双主题与侧滑抽屉**：支持 **深色 / 浅色 / 跟随系统** 三态切换（顶栏一键循环切换 + 偏好设置，联动 macOS 窗口标题栏与 Mermaid 图表主题）；任务抽屉与团队留言板均支持宽屏分屏钉住（Split-Pin，视口宽度 `≥ 1180px`）、**中间分隔条 60fps 自由拖拽调宽**（双击重置）、**通用图片与文件附件输入**（PNG/JPEG/WebP/GIF、PDF、Office 与文本代码，粘贴 / 拖拽 / 选择）以及**任务执行中排队追加与按住 `⌘`（`⌘+Enter`）一步立即插话**；支持 Finder 拖入目录接入项目、中英双语即时切换（`zh-CN` / `en-US`）及 `⌘M` 置顶迷你侧停模式（`430×780`）。

### 3. 可扩展 `/` 技能系统（SkillRegistry）
后端 `crates/agent-teams-core/src/skills/` 统一管理 **5 个内置旗舰技能 + `~/.baton/skills/` 用户自定义技能**（支持独立设置页「技能」Tab 浏览、刷新与一键打开目录）；输入栏支持 `/` 技能面板与 **Skill Pill** 交互（配合 `@` 结构化引用项目、任务或小队）。聊天记录仅持久化纯净自然语言，`<SKILL_PLAYBOOK>` 执行约束仅在发送给总控 CLI 时动态注入：

| 指令 | 名称 | 作用说明 |
|---|---|---|
| `/team` | 跨引擎协作小队 | 组建多角色协作小队（默认构建「前排实现 + 后排异构只读审查」多轮写-审闭环，或跨仓库/通用调研联动） |
| `/swarm` | 原生多 Agent 攻坚 | 自动开启引擎原生多 Agent 模式（`agy /swarm`、`claude` Agent Teams、`codex multi_agent_v2`）进行深度并行拆解 |
| `/audit` | 只读深度审计 / 评审 | 强制只读红线，支持多视角安全/并发/架构体检、分支 Code Review（P0/P1/P2 分级）或设计方案输出 |
| `/status` | 全局状态巡检 | 零 LLM 快速直读实时工作区快照，秒级汇报活跃任务、小队进度与待审批事项并附带实时 `tasks` 卡片 |
| `/clean` | 归档与清理工作区 | 批量归档已完成任务，盘点并提醒可安全清理的无未合并改动 Worktree 与已结束协作小队 |

### 4. 异构协作小队与原生多 Agent 下钻
- **异构协作小队（Agent Team）**：
  - 同队成员（1~8 人，可混用 `agy` / `codex` / `claude`、跨仓库或无仓库通用目录）共享隔离留言板（`TeamBoardDrawer`，支持发图与 `@mention`）；
  - 支持休眠待命（`standby`）与 `@mention` 自动唤醒、同队共享 Worktree / 工作目录（`share_workdir_with`，适合异构 Code Review 与调研复核闭环）以及最大互唤轮次熔断（默认 8 轮，范围 1~30）；
  - **显式状态机与收敛契约**：`TaskStatus`（`queued | running | standby | waiting_input | done | error | stopped | archived`）与 `TeamStatus`（`active | paused | completed | disbanded`）。无活跃成员且无未消费 `@mention` 时，全员成功完成自动收敛为 `completed`，若存在报错、中止或未唤醒成员则进入 `paused` 并向总控发送 1 条合并阶段汇报；安全解散（`disband_team`）仅自动清理无未合并改动的临时 Worktree。
- **原生 Swarm 子代理视图**：当任务触发引擎原生多 Agent 时，任务抽屉自动出现「原生 Swarm」标签页（`NativeSwarmPanel`），统一归属各引擎子 Agent 状态与步骤并支持点击下钻查看。

### 5. 并发调度、DAG 依赖、异步 Worktree 与崩溃恢复
- **硬件感知并发调度**：默认按本机 CPU 核数与物理内存自动计算推荐并发度（`4~12`，支持一键切换自定义 `1~24`），超出并发上限自动排队并在空闲后拉起；高并发下通过异步非阻塞 `git diff` 结算与 SQLite WAL `synchronous = NORMAL` 保持流畅响应。
- **DAG 依赖编排与前序结论自动透传**：派发任务与创建小队支持 `depends_on` 声明前置依赖（内置 DFS 环路检测）以及 `context_from_task_ids` 显式引用前序任务或小队（支持完整/前缀 ID 与 `team:<team_id>`，Fail-Fast 校验未完成上游）；`TaskContextService` 自动将前序完整产出原子物化为 `~/.baton/task-outputs/` 只读 Markdown 文件，并在子 Agent 冷启动瞬间按预算动态拼装有界 `<UPSTREAM_HANDOFF>` 摘要与只读产物路径，零污染落库指令与事件流。
- **异步 Git Worktree 隔离**：支持 `auto` / `direct` / `worktree` 三种策略；Worktree 创建与 `init_script` 异步非阻塞执行，自动按任务语义生成规范分支名（`feat/`、`fix/`、`docs/`、`refactor/`、`test/`、`chore/`），支持孤儿 Worktree 安全 GC。
- **看门狗、桌面通知与自动恢复**：后台静默超时看门狗（默认 8 分钟，Swarm 等待态放宽 3 倍）主动告警，配合带系统提示音的原生桌面通知与 Dock 提醒；应用重启后自动巡检中断任务/小队并支持一键或自动恢复。

### 6. Plan 只读提权 & PR-Centric 一键交付
- **轻量改动巡检与按需预览**：`TaskChangesPanel` 明确标注相对基准分支（自动探测 `main`/`master`/默认远端分支）、改动文件清单、增删行统计与可选原始补丁折叠；点击任意文件滑出只读 `FilePreviewDrawer`，重度审阅一键跳外部 IDE（默认 `code`，支持 `cursor`、`open -a Cursor` 等，带防 Shell 注入校验）。
- **一键推分支提 PR & 持续推送更新**：针对 Worktree 特性分支支持自定义标题、目标基准分支与 Draft PR；建完 PR 后继续在同一会话微调改动时，支持一键「推送更新到当前分支」并直达已创建的 PR 页面。同时支持本地安全合并 Worktree 回基准分支与一键清理。

### 7. 权限模式、工具信任分级与三平面安全隔离
采用极简统一的 **2 档权限模型（`auto < turbo`）** 与 6 级工具信任分级（`ToolDescriptor` 归一化 + `PermissionPolicy` 单一裁决入口）：`auto` 受控模式下工作区内读写与常规命令由各 CLI 引擎自动放行，越界/高危操作升级回调至 Baton 经 `guardrails.rs` 危令护栏拦截或实时弹窗审批；`turbo` 全放行模式跳过常规权限弹窗。触发审批或提问时通过实时卡片支持「允许本次 / 本任务放行 / 拒绝」及结构化选项回复：

| 工具信任分级 | 典型工具 | `auto`（受控） | `turbo`（全放行） |
|---|---|---|---|
| `InternalSafe` | 仅平台内置小队留言板（`agent-teams-board`） | 自动放行 | 自动放行 |
| `ReadOnly` | 本地读取/搜索与只读探测工具 | 自动放行 | 自动放行 |
| `WorkspaceWrite` | 工作区内编辑（工作区内 CLI 自动放行；越界回调时审批） | 越界回调弹窗审批 | 自动放行 |
| `ExternalTool` | 一切第三方外部 MCP 工具 | 回调弹窗审批 | 自动放行 |
| `ShellExec` | 终端命令（`Bash` / `run_command`；先过 `guardrails.rs` 危令护栏） | 危令拦截 / 升级弹窗审批 | 自动放行 |
| `InteractiveQuestion` | 交互多选提问（`ask_question` / `AskUserQuestion`） | **始终弹窗** | **始终弹窗** |

**三安全平面物理隔离**（内嵌 `axum` Streamable HTTP MCP 服务，监听 `127.0.0.1:<随机端口>`，配备 Loopback `Host` / `Origin` 防护中间件防御 DNS Rebinding 与 CSRF）：
1. **控制面（User UI Only）**：权限模式、全局上限、外部 IDE 命令（`ide_command`）与审批/提问裁决**严格仅由用户在界面控制**。
2. **编排面（`/mcp/{token}`）**：使用独立随机密钥鉴权，向总控暴露结构化编排工具（项目管理、仓库扫描、任务派发/续跑/DAG、协作小队、Worktree 合并与清理、非权限类偏好设置、模型/遥测/诊断及 IDE/终端联动），严禁传 `mode`、提权或代点审批。
3. **协作面（`/mcp/team/{token}/{team_id}/{task_id}`）**：物理隔离在独立模块，仅挂载给小队 Worker，只暴露 `team_roster`、`team_read`、`team_post` **3** 个受限工具；采用按 `(team_signing_secret, team_id, task_id)` 派生的 **per-worker HMAC-SHA256 令牌**与常量时间校验。

### 8. 本地数据、遥测与脱敏诊断
- 所有项目、任务、小队、消息与设置集中持久化在本地 SQLite（`~/.baton/data.db`，可通过 `BATON_HOME` 自定义目录，使用幂等 `PRAGMA user_version` Savepoint 迁移；旧版 `~/.agent-teams` 首次启动时自动无损复制迁移），绝不篡改各 CLI 的全局配置文件。
- 总控运行在独立隔离目录 `~/.baton/master-workspace/`，严格禁止直接读写业务源码。
- 设置弹窗整合「引擎与模型 / 技能 / 偏好与更新 / 诊断与统计」标签页，提供按项目/引擎/模型维度的运行次数、成功率、Token 与耗时统计，以及一键导出自动脱敏诊断包（Markdown + JSON）。

---

## 架构与目录结构

后端采用 **Cargo Workspace 编译期强隔离**：核心引擎 `crates/agent-teams-core` **零 `tauri` 依赖**，通过 `HostBridge` trait 输出事件与桌面通知；`src-tauri` 仅作极薄桌面壳，以便未来低成本对接原生 GUI 或无头守护进程。前端采用 `src/store/appStore.ts`（React 19 `useSyncExternalStore`）+ `src/hooks/useBackendBridge.ts` 集中管理后端同步状态。完整架构图与状态机详见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) 与 [AGENTS.md](AGENTS.md)。

```text
agent-teams/
├── Cargo.toml                           # Rust Workspace 根配置
├── package.json                         # React 19 / Vite 6 / Vitest / Tauri CLI
├── LICENSE                              # MIT License
├── docs/ARCHITECTURE.md                 # 系统架构、状态机与时序图全景
├── AGENTS.md                            # 最高架构原则与工程红线
├── crates/agent-teams-core/             # 纯 Rust 领域内核（零 tauri 依赖）
│   └── src/
│       ├── orchestrator.rs              # 薄协调门面
│       ├── host.rs                      # HostBridge trait（解耦宿主壳）
│       ├── directives.rs                # 总控 <ui_cards>/<next_actions> 单点解析器
│       ├── db.rs / migrations.rs        # SQLite 持久化与幂等 Schema 迁移（v1~v24）
│       ├── master.rs                    # 总控会话管理、压缩与 AGY ACP 预热
│       ├── dag.rs / scheduler.rs        # DAG 依赖检测与优先级并发调度池
│       ├── git.rs / recovery.rs         # Worktree 管理、PR 推送与孤儿 GC
│       ├── guardrails.rs / diagnostics.rs # 命令安全护栏与脱敏诊断包
│       ├── mcp/                         # 内嵌 axum MCP Server（三平面物理隔离）
│       │   ├── mod.rs                   # 路由、HMAC-SHA256 绑定与 Loopback 防护
│       │   ├── master_tools.rs          # 编排面总控工具集
│       │   ├── team_tools.rs            # 协作面 3 个受限留言板工具
│       │   └── result.rs                # ToolExecResult（Query/Mutation 卡片契约）
│       ├── skills/                      # 内置 + 自定义 `/` 技能注册表与 Playbook 注入
│       │   ├── mod.rs / loader.rs       # SkillRegistry、自定义目录扫描与解析器
│       │   └── builtin.rs               # 5 个内置旗舰技能定义
│       ├── services/                    # 领域服务层（task/task_context/team/git/project/settings/
│       │                                # native_swarm/file_preview/report_batch/watchdog/diagnostics）
│       └── worker/                      # 多 CLI 引擎适配与统一权限中心
│           ├── registry.rs / provider.rs / {agy,claude,codex}_provider.rs
│           ├── permission.rs / approval.rs  # ToolDescriptor、PermissionPolicy、只读 Shell 分类与审批代理
│           └── interactive/             # 双向交互执行池（agy_acp / claude_stdio / codex_app_server）
├── src-tauri/                           # 薄 Tauri v2 桌面壳
│   ├── tauri.conf.json                  # 窗口、CSP、Updater 与打包配置
│   └── src/lib.rs                       # TauriHostBridge 与 1:1 命令转发
└── src/                                 # React 19 单画布工作台
    ├── App.tsx                          # 布局壳与抽屉/弹窗瞬态管理
    ├── store/appStore.ts                # 单一领域状态源与标准 Selector
    ├── hooks/useBackendBridge.ts        # 实时事件桥接
    ├── providers/                       # 前端引擎元数据与模型/推理强度分组
    ├── theme/                           # 深色 / 浅色 / 跟随系统语义主题状态机
    ├── i18n/                            # 中英文双语（zh-CN / en-US）与校验脚本
    └── components/
        ├── TopBar.tsx / MasterChat.tsx / MasterComposer.tsx / EngineConfigPopover.tsx
        ├── TaskArtifactDrawer.tsx / TaskChangesPanel.tsx / CreatePrPopover.tsx
        ├── TeamBoardDrawer.tsx / NativeSwarmPanel.tsx / FilePreviewDrawer.tsx
        ├── ApprovalBanner.tsx / SettingsModal.tsx / UpdateBadge.tsx / settings/ / onboarding/
        └── widgets/                     # 声明式插件卡片（WidgetRegistry + Tasks/Projects/Repos/Sessions）
└── website/                             # Baton 官方展示站（Vite + React）
```

---

## 快捷键

- `⌘K`（Windows/Linux：`Ctrl+K`）：聚焦总控大管家输入框
- `⌘M`（Windows/Linux：`Ctrl+M`）：切换置顶迷你侧停模式（`430×780`）
- `Esc`：关闭当前浮层、顶层抽屉或设置弹窗
- 输入 `/`：唤起技能面板（选择后转为 Skill Pill）；输入 `@`：快速引用已接入项目、活跃任务或协作小队

---

## 本地开发、验证与打包

### 开发前置条件
- **Node.js 22+** 与 **pnpm**
- **Rust stable** 工具链与 Tauri v2 系统依赖（macOS 需安装 Xcode Command Line Tools）

### 开发与一键脚本

#### 1. 日常开发
```bash
# 安装前端依赖
pnpm install

# 启动桌面端开发模式（Vite 热更新 + Rust 后端）
pnpm tauri dev

# 一键运行完整提交前验证门禁（tsc + vitest + i18n + build + cargo test + clippy）
pnpm run verify
```

#### 2. 本机测试构建并重启 App（`scripts/local-app.mjs`）
串联 **前后端测试/类型检查门禁 → 本地无签名构建 `.app` → 完整性校验（`plutil` + 可执行文件）→ 优雅退出旧进程并原子替换 `/Applications/Baton.app`（失败自动回滚）→ `xattr -cr` 解除隔离 → 优雅重启 App**：
```bash
# 一键完成：完整门禁 → 本地打包 → 替换安装 /Applications/Baton.app → 优雅重启
pnpm run app:local

# 试跑（校验配置与产物路径并打印完整执行计划，不停止/不修改已安装 App）
pnpm run app:local:dry-run

# 跳过测试门禁，快速本地构建并替换重启（适合高频微调）
pnpm run app:local:fast

# 常用扩展参数示例：仅安装不重启 / 指定安装路径 / 复用已有产物
pnpm run app:local -- --no-restart
pnpm run app:local -- --skip-build --install-path "/Applications/Baton.app"
```

#### 3. 一键线上发版（`scripts/release-local.mjs`）
串联 **四处版本号一致性与分支校验 → 完整门禁校验 → 使用 `sj719045032`（或仓库 owner）独立 `gh` 凭据推送 `main` 与 `vX.Y.Z` Tag（子进程 `GH_TOKEN` + 隔离 Git `credential.helper`，绝不切换全局活跃 `gh` 账号）→ 签名构建（`~/.tauri/agent-teams.key`）并生成 `latest.json` → 发布 GitHub Release**：
```bash
# 一键线上发版（本机架构）：门禁 → 推 main → 打/推 tag → 签名构建 → 发布 Latest Release
pnpm run release:publish

# 双架构线上发版（Apple Silicon + Intel，自动补装缺失 Rust target）
pnpm run release:publish:all

# 线上发版全链路计划试跑（零构建、零推送、零 GitHub 副作用）
pnpm run release:publish:dry-run

# 仅执行本地签名构建与 GitHub Release（不推 main，保留原有入口）
pnpm run release:local -- --create-tag
pnpm run release:local:all -- --install-targets --create-tag
pnpm run release:local:dry-run

# 仅本地打包 macOS 原生 .app 与 .dmg（不安装、不签名）
pnpm run tauri:build:local
```

打包产物位于：`target/[<target>/]release/bundle/macos/Baton.app`、`target/[<target>/]release/bundle/dmg/`，本地发布暂存清单位于 `target/release-staging/<tag>/`。

> **发布 CI 说明**：`.github/workflows/release.yml` 已调整为仅手动触发（`workflow_dispatch`）的兜底通道，推送 `v*` tag 不再自动拉起 GitHub Actions macOS 构建，避免云端 runner 排队卡死；日常发版统一走本地 `pnpm run release:publish`（或 `pnpm run release:local`）。

### 提交前验证门禁
```bash
pnpm run verify
# 等价于：
pnpm exec tsc --noEmit
pnpm test
node src/i18n/verify.ts
pnpm build
RUSTFLAGS="-D warnings" cargo test --workspace
cargo clippy --workspace
```

---

## License

[MIT](./LICENSE)
