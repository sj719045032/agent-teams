# Agent Teams

> **「重内核、极薄界面」的个人多 Agent 总控台（Chief-of-Staff）+ PR-Centric 交付闭环**

Agent Teams 是面向多仓库开发的 AI 编程编排桌面工作台，基于 **Tauri v2 + React 19 + TypeScript + Tailwind CSS v4 + Rust（`axum` + `rusqlite`）+ SQLite** 构建，统一调度 **Antigravity（`agy`）、OpenAI Codex（`codex`）与 Claude Code（`claude`）** 三家 CLI 引擎。

你只需在一个极简单画布里与「总控大管家」自然语言对话：由它跨仓库派发后台子 Agent、编排 DAG 依赖、组建异构协作小队、按需创建 Git Worktree 隔离并在后台盯进度；你只需在任务完成、报错、待审批/提问或静默超时时介入——扫一眼改动文件清单，**一键推分支提 PR**（在浏览器 PR 页 Review），或本地合并 / 跳转外部 IDE 精审。

---

## 产品定位与边界

- **核心工作流**：一句话派活 → 多引擎并发执行与异构自检 → 轻量改动文件巡检 → 一键推分支提 PR / 本地合入 / 外部 IDE 精审。
- **单引擎深挖 vs 跨引擎协同**：
  - **单引擎复杂任务**：直接透传官方原生多 Agent（`agy /swarm`、`claude` 原生 Agent Teams、`codex multi_agent_v2`），不重复造轮子；
  - **跨引擎分工 / 交叉评审 / 跨仓库联动**：由自研 **Agent Team 协作总线**（隔离留言板 + `@mention` 休眠唤醒 + 共享/隔离 Worktree）承接。
- **明确绝不做（Not-To-Do）**：
  - 不内置 PTY 终端、代码编辑器或内嵌浏览器（重度编辑与调试交还本机外部 IDE 与系统终端）；
  - 不做多标签页工作区或左侧文件树，保持单一总控画布；
  - 不做独立本地 Git / Diff 客户端或提交历史浏览器（仅在任务抽屉提供轻量改动文件清单、按需只读预览与原始补丁折叠）；
  - 不做重型 Ticket / 看板系统。

---

## 核心功能

### 1. 多 CLI 引擎统一适配（`agy` / `codex` / `claude`）
- **统一注册与探针**：内置 `ProviderRegistry` 自动探测本机 `agy`、`codex`、`claude` 安装状态与版本，支持自定义二进制路径覆盖与动态拉取可用模型（含 `<model>@<effort>` 推理强度选择）。
- **全双向交互协议池**：所有 Worker 统一运行在双向交互协议之上——`agy acp`、`claude` stream-json stdio、`codex app-server`，实时流式输出步骤、挂载协作总线并响应权限审批与多选提问。
- **自由指派与无缝换引擎接力**：总控与子 Agent 可独立配置引擎与模型（输入栏内置 `EngineConfigPopover` 快捷切换）；使用 `agy` 总控时启动即预热常驻 ACP 连接。对已有任务支持中途一键切换引擎续跑（`engine_handoff`），保留同一任务历史与 Worktree 连续性。

### 2. 单画布卡片工作台
- **极简顶栏透明浮层**：顶栏提供「独立任务雷达」「协作小队」「已接入项目」浮层胶囊，独立任务（含原生 Swarm）与异构小队成员严格隔离展示。
- **声明式实时交互卡片（`<ui_cards>`）**：内置 3 种插件化行内卡片与上下文 `<next_actions>` 快捷动作：
  - `tasks`（`live-singleton`）：实时任务与小队状态总览，旧消息自动折叠为单行跳转存根避免重复订阅；
  - `projects`（`live-singleton`）：已接入项目列表与快捷操作；
  - `repos`（`snapshot`）：本地 `.git` 仓库扫描结果（1~3 层深度），支持卡片内一键接入。
- **侧滑抽屉与灵活窗口形态**：统一侧滑抽屉支持宽屏分屏钉住（Split-Pin，视口宽度 `≥ 1180px`）与堆叠返回；支持 Finder 拖入目录接入项目、图片附件（粘贴截图 / 拖拽 / 选择）透传、交互式新手指引、中英双语即时切换（`zh-CN` / `en-US`）及 `⌘M` 置顶迷你侧停模式（`430×780`）。

### 3. 内置 `/` 技能系统（SkillRegistry）
后端 `crates/agent-teams-core/src/skills/` 作为单一真相源维护 5 个内置旗舰技能；前端输入栏支持 `/` 技能面板与 **Skill Pill** 交互（配合 `@` 快速引用项目或活跃任务）。聊天记录仅持久化纯净自然语言，`<SKILL_PLAYBOOK>` 执行约束仅在发送给总控 CLI 时动态注入：

| 指令 | 名称 | 作用说明 |
|---|---|---|
| `/team` | 跨引擎协作小队 | 调用小队编排能力组建多角色团队（默认构建「前排实现 + 后排异构只读审查」写-审闭环，或跨仓库联动） |
| `/swarm` | 原生多 Agent 攻坚 | 自动开启引擎原生多 Agent 模式（`agy /swarm`、`claude` Agent Teams、`codex multi_agent_v2`）进行深度并行拆解 |
| `/audit` | 只读深度审计 / 评审 | 强制只读红线，支持多视角安全/并发/架构体检、分支 Code Review（P0/P1/P2 分级）或设计方案输出 |
| `/status` | 全局状态巡检 | 直读实时工作区快照，极简汇报活跃任务、小队进度与待审批/验收事项，并附带实时 `tasks` 卡片 |
| `/clean` | 归档与清理工作区 | 批量归档已完成任务，盘点并提醒可安全清理的无未合并改动 Worktree 与已结束协作小队 |

### 4. 异构协作小队与原生多 Agent 下钻
- **异构协作小队（Agent Team）**：
  - 同队成员（1~8 人，可混用 `agy` / `codex` / `claude` 与跨仓库）共享隔离留言板（`TeamBoardDrawer`）；
  - 支持休眠待命（`standby`）与 `@mention` 自动唤醒、同队共享 Worktree（`share_workdir_with`，适合异构 Code Review）以及最大互唤轮次熔断（默认 8 轮，范围 1~30）；
  - **显式状态机与收敛契约**：`TaskStatus`（`queued | running | standby | waiting_input | done | error | stopped | archived`）与 `TeamStatus`（`active | paused | completed | disbanded`）。无活跃成员且无未消费 `@mention` 时，全员成功完成自动收敛为 `completed`，若存在报错、中止或未唤醒成员则进入 `paused` 并向总控发送 1 条合并阶段汇报；安全解散（`disband_team`）仅自动清理无未合并改动的临时 Worktree，有代码改动时保留并提示验收。
- **原生 Swarm 子代理视图**：当任务触发引擎原生多 Agent 时，任务抽屉自动出现「原生 Swarm」标签页（`NativeSwarmPanel`），统一归属各引擎子 Agent 状态与步骤并支持点击下钻查看。

### 5. 任务调度池、DAG 依赖与 Worktree 隔离
- **优先级并发调度**：支持全局并发上限（默认 `4`，范围 `1~16`）与单项目并发上限（默认 `2`），自动排队与槽位晋升。
- **DAG 依赖编排**：派发任务支持 `depends_on` 声明前置依赖并内置 DFS 环路检测；上游全部完成后自动注入 `<UPSTREAM_HANDOFF>`（分支、Diff 统计与摘要）接力启动下游，并自动识别上游失败阻塞。
- **Git Worktree 隔离与恢复**：支持 `auto` / `direct` / `worktree` 三种策略；`auto` 模式下同项目并发或主工作区有未提交改动时，自动在 `~/.agent-teams/worktrees/` 创建独立 Worktree 与 `agent/<slug>-<short_id>` 分支，支持经安全护栏校验的项目级 `init_script` 与孤儿 Worktree 自动 GC。
- **看门狗与崩溃收敛**：后台静默超时看门狗（默认 8 分钟，Swarm 等待态自动放宽 3 倍）主动告警并弹出原生桌面通知；应用重启后自动巡检并收敛中断任务。

### 6. PR-Centric 轻量验收与一键交付
- **任务抽屉（`TaskArtifactDrawer`）**：聚合「摘要 / 执行时间线 / 原生 Swarm（按需）/ 改动文件」视图，支持追问续跑、归档与外部 IDE / 系统终端联动。
- **轻量改动巡检与按需预览**：`TaskChangesPanel` 展示改动文件清单、增删行统计、状态徽章与可选原始补丁折叠；点击任意文件可按需滑出只读 `FilePreviewDrawer`（代码高亮 / Markdown 渲染），重度审阅一键跳外部 IDE（默认 `code`，支持 `cursor`、`open -a Cursor` 等，带防 Shell 注入校验）。
- **一键推分支提 PR（`CreatePrPopover`）**：针对 Worktree 特性分支支持自定义标题与 Draft PR——仅在该 Worktree 内自动暂存提交、推送至 `origin`（安全护栏严格禁止推送 `main`/`master`/基线分支与 `--force`），通过本机 `gh` 创建或复用 GitHub PR（绝不改动全局 `gh` 账号），若无 `gh` 或使用 GitLab / Bitbucket 则自动降级生成浏览器 PR 创建链接。同时支持本地安全合并 Worktree 回主分支（项目级 Git 锁 + 冲突自动中止保护）与一键清理。

### 7. 权限模式、工具信任分级与三平面安全隔离
采用统一的 4 档权限模型（`plan < accept-edits < auto < turbo`）与 6 级工具信任分级（`ToolDescriptor` 归一化 + `PermissionPolicy` 单一裁决入口），自动映射到各 CLI 原生权限参数；触发拦截或提问时任务进入 `waiting_input`，通过实时审批/选项卡片支持「允许本次 / 本任务放行 / 拒绝」及结构化选项回复：

| 工具信任分级 | 典型工具 | `plan` | `accept-edits` | `auto` | `turbo` |
|---|---|---|---|---|---|
| `InternalSafe` | 仅平台内置小队留言板（`agent-teams-board`） | 自动放行 | 自动放行 | 自动放行 | 自动放行 |
| `ReadOnly` | 本地读取/搜索（`Read` / `Grep` / `Glob` / `view_file`） | 自动放行 | 自动放行 | 自动放行 | 自动放行 |
| `WorkspaceWrite` | 工作区内编辑（`Edit` / `Write` / `replace_file_content`） | 拦截/审批 | 自动放行 | 自动放行 | 自动放行 |
| `ExternalTool` | 一切第三方外部 MCP 工具 | 弹窗审批 | 弹窗审批 | 自动放行 | 自动放行 |
| `ShellExec` | 终端命令（`Bash` / `run_command`） | 弹窗审批 | 弹窗审批 | 自动放行（受护栏约束） | 自动放行 |
| `InteractiveQuestion` | 交互多选提问（`ask_question` / `AskUserQuestion`） | **始终弹窗** | **始终弹窗** | **始终弹窗** | **始终弹窗** |

**三安全平面物理隔离**（内嵌 `axum` Streamable HTTP MCP 服务，监听 `127.0.0.1:<随机端口>`，配备 Loopback `Host` / `Origin` 防护中间件防御 DNS Rebinding 与 CSRF）：
1. **控制面（User UI Only）**：权限模式、全局上限、外部 IDE 命令（`ide_command`）与审批/提问裁决**严格仅由用户在界面控制**。
2. **编排面（`/mcp/{token}`）**：使用独立随机密钥鉴权，向总控暴露 **28** 个结构化编排工具（项目管理、仓库扫描、任务派发/续跑/DAG、协作小队、Worktree 合并与清理、非权限类偏好设置、模型/遥测/诊断及 IDE/终端联动），严禁传 `mode`、提权或代点审批；统一通过 `ToolExecResult`（`Query / Mutation`）决定卡片附着。
3. **协作面（`/mcp/team/{token}/{team_id}/{task_id}`）**：物理隔离在独立模块，仅挂载给小队 Worker，只暴露 `team_roster`、`team_read`、`team_post` **3** 个受限工具；采用按 `(team_signing_secret, team_id, task_id)` 派生的 **per-worker HMAC-SHA256 令牌**与常量时间校验，防止跨成员/跨平面越权。

### 8. 本地数据、遥测与脱敏诊断
- 所有项目、任务、小队、消息与设置集中持久化在本地 SQLite（`~/.agent-teams/data.db`，可通过 `AGENT_TEAMS_HOME` 自定义目录，使用幂等 `PRAGMA user_version` 迁移），绝不篡改各 CLI 的全局配置文件。
- 总控运行在独立隔离目录 `~/.agent-teams/master-workspace/`，严格禁止直接读写业务源码。
- 设置弹窗整合「引擎与模型 / 偏好设置 / 诊断与统计」三标签页，提供按项目/引擎/模型维度的运行次数、成功率、Token 与耗时统计，以及一键导出自动脱敏诊断包（Markdown + JSON）。

---

## 架构与目录结构

后端采用 **Cargo Workspace 编译期强隔离**：核心引擎 `crates/agent-teams-core` **零 `tauri` 依赖**，通过 `HostBridge` trait 输出事件与桌面通知；`src-tauri` 仅作为极薄桌面壳，以便未来低成本对接原生 GUI 或无头守护进程。前端采用 `src/store/appStore.ts`（React 19 `useSyncExternalStore`）+ `src/hooks/useBackendBridge.ts` 集中管理后端同步状态。完整架构图与状态机详见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) 与 [AGENTS.md](AGENTS.md)。

```text
agent-teams/
├── Cargo.toml                           # Rust Workspace 根配置
├── package.json                         # React 19 / Vite 6 / Vitest / Tauri CLI
├── docs/ARCHITECTURE.md                 # 系统架构、状态机与时序图全景
├── AGENTS.md                            # 最高架构原则与工程红线
├── crates/agent-teams-core/             # 纯 Rust 领域内核（零 tauri 依赖）
│   └── src/
│       ├── orchestrator.rs              # 薄协调门面
│       ├── host.rs                      # HostBridge trait（解耦宿主壳）
│       ├── db.rs / migrations.rs        # SQLite 持久化与幂等 Schema 迁移
│       ├── master.rs                    # 总控会话管理与 AGY ACP 预热
│       ├── dag.rs / scheduler.rs        # DAG 依赖检测与优先级并发调度池
│       ├── git.rs / recovery.rs         # Worktree 管理、PR 推送与孤儿 GC
│       ├── guardrails.rs / diagnostics.rs # 命令安全护栏与脱敏诊断包
│       ├── mcp/                         # 内嵌 axum MCP Server（三平面物理隔离）
│       │   ├── mod.rs                   # 路由、HMAC-SHA256 绑定与 Loopback 防护
│       │   ├── master_tools.rs          # 编排面 28 个总控工具
│       │   ├── team_tools.rs            # 协作面 3 个受限留言板工具
│       │   └── result.rs                # ToolExecResult（Query/Mutation 卡片契约）
│       ├── skills/                      # 内置 `/` 技能注册表与 Playbook 注入
│       │   ├── mod.rs                   # SkillRegistry 与解析器
│       │   └── builtin.rs               # 5 个内置旗舰技能定义
│       ├── services/                    # 领域服务层（task/team/git/project/settings/
│       │                                # native_swarm/file_preview/report_batch/watchdog/diagnostics）
│       └── worker/                      # 多 CLI 引擎适配与统一权限中心
│           ├── registry.rs / provider.rs / {agy,claude,codex}_provider.rs
│           ├── permission.rs / approval.rs  # ToolDescriptor、PermissionPolicy 与审批代理
│           └── interactive/             # 双向交互执行池（agy_acp / claude_stdio / codex_app_server）
├── src-tauri/                           # 薄 Tauri v2 桌面壳
│   ├── tauri.conf.json                  # 窗口、CSP 与打包配置
│   └── src/lib.rs                       # TauriHostBridge 与 1:1 命令转发
└── src/                                 # React 19 单画布工作台
    ├── App.tsx                          # 布局壳与抽屉/弹窗瞬态管理
    ├── store/appStore.ts                # 单一领域状态源与标准 Selector
    ├── hooks/useBackendBridge.ts        # 实时事件桥接
    ├── providers/                       # 前端引擎元数据与模型/推理强度分组
    ├── i18n/                            # 中英文双语（zh-CN / en-US）与校验脚本
    └── components/
        ├── TopBar.tsx / MasterChat.tsx / MasterComposer.tsx / EngineConfigPopover.tsx
        ├── TaskArtifactDrawer.tsx / TaskChangesPanel.tsx / CreatePrPopover.tsx
        ├── TeamBoardDrawer.tsx / NativeSwarmPanel.tsx / FilePreviewDrawer.tsx
        ├── ApprovalBanner.tsx / SettingsModal.tsx / settings/ / onboarding/
        └── widgets/                     # 声明式插件卡片（WidgetRegistry + Tasks/Projects/Repos）
```

---

## 快捷键

- `⌘K`（Windows/Linux：`Ctrl+K`）：聚焦总控大管家输入框
- `⌘M`（Windows/Linux：`Ctrl+M`）：切换置顶迷你侧停模式（`430×780`）
- `Esc`：关闭当前浮层、顶层抽屉或设置弹窗
- 输入 `/`：唤起内置技能面板（选择后转为 Skill Pill）；输入 `@`：快速引用已接入项目或活跃任务

---

## 本地启动、验证与构建

### 前置条件
- **Node.js 22+** 与 **pnpm**
- **Rust stable** 工具链与 Tauri v2 系统依赖（macOS 需安装 Xcode Command Line Tools）
- 本机至少安装并登录一个受支持的 CLI 引擎：`agy`、`claude` 或 `codex`
- （可选）本机安装并登录 GitHub CLI（`gh`），用于 GitHub 仓库一键自动创建 PR（未安装时自动降级为浏览器 PR 链接）

### 开发与打包
```bash
# 1. 安装前端依赖
pnpm install

# 2. 启动桌面端开发模式（Vite 热更新 + Rust 后端）
pnpm tauri dev

# 3. 打包 macOS 原生 .app
pnpm tauri build --bundles app
```

打包产物位于：`target/release/bundle/macos/Agent Teams.app`

### 提交前验证门禁
```bash
pnpm exec tsc --noEmit
pnpm test
node src/i18n/verify.ts
pnpm build
RUSTFLAGS="-D warnings" cargo test --workspace
```
