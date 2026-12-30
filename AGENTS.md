# Agent Teams — 架构与工程原则（AGENTS.md）

> 本文档是 **Agent Teams** 仓库的最高工程约束。任何开发、Bug 修复或特性迭代都必须先遵循以下架构原则，**严禁以“打补丁”的方式在症状处叠加特判**。

---

## 1. 核心架构原则（Architectural Invariants）

### 1.1 拒绝打补丁：先修抽象，再修症状
- 遇到展示异常、状态错乱、过滤遗漏时，**先问根因是不是领域模型或抽象层缺失**，禁止在 UI 组件里堆叠多条件启发式猜测（例如禁止用 `status === "stopped" && teamId && !sessionId && !summary` 去猜“待命中”）。
- 禁止用字符串拼接/正则剥壳来回编码结构化语义（例如禁止把 `@member · 标题` 拼进 `title` 再在前端正则去掉，禁止把 `<TEAM_BOARD_UPDATE>` XML 存进 DB 事件再在前端正则解析）。

### 1.2 一等公民状态机（First-Class State Machines）
- 所有核心实体的生命周期必须使用**显式、有限、强语义的状态枚举**，禁止借用/重载其他状态来表达新语义：
  - `TaskStatus`: `queued | running | standby | waiting_input | done | error | stopped | archived`
    - `standby` 专用于“休眠待命、等待 `@mention` 或依赖触发的小队成员”，绝不与用户中止的 `stopped` 混用。
  - `TeamStatus`: `active | paused | completed | disbanded`
    - 小队必须有明确的收敛逻辑：无活跃成员且无未消费 `@mention` 时，**仅当全员成功完成（`done` / `archived`，无 `error` / `stopped` / 未唤醒的 `standby`）**才进入 `completed`；若存在出错、被中止或尚未被唤醒交接的 `standby` 成员，则进入 `paused` 并向总控发 1 条合并阶段汇报；用户或总控在留言板再次 `@mention` 时恢复 `active`。
    - 安全解散契约（`disband_team`）：停止活跃成员、归档非报错成员，**仅自动清理无未合并改动的临时 Worktree**；存在未合并代码改动时保留 Worktree 并提示用户验收。
- 状态迁移必须集中在后端服务层（`services/*`），前后端状态判断优先走共享辅助函数/Selector；**严禁在新增代码中引入裸任务状态字符串**（如散落手写 `status == "running"` / `"done"` / `"standby"` 字面量），所有状态判定与流转必须通过强类型枚举（`TaskStatus`、`TeamStatus`、`WorkflowRunStatus`、`WorkflowStepStatus`）或集中式状态机辅助方法完成。

### 1.3 领域事件与 LLM Prompt 彻底解耦（Events ≠ Prompts）
- 持久化到 SQLite（`task_events` / `team_messages` / `master_messages`）的记录必须始终是**干净的结构化领域事件**（例如 `event_type = "team_handoff"` + 纯净 Markdown 内容）。
- 给模型看的协议包裹（如 `<LIVE_WORKSPACE_STATE>`、`<TEAM_COLLABORATION_CONTEXT>`、`<TEAM_BOARD_UPDATE>`、跨引擎接力上下文）**只能在发送给 CLI 的那一刻动态拼装**，绝不污染持久化的用户指令或事件日志，前端组件也绝不依赖正则去反解析 Prompt 标签。
- 跨引擎接力上下文、团队前言等业务提示词拼装必须留在后端服务层，禁止放在 React 组件里硬拼。

### 1.4 控制面、编排面与协作面物理隔离（Security & Privilege Planes）
- **控制面（User UI Only — 不可逾越红线）**：以下控制面配置与授权**仅允许用户通过 UI 写入**，严禁通过任何 MCP 工具越权修改、覆盖或绕过：
  - 权限模式（`mode` / `default_worker_mode` / `default_mode`，`Auto < Turbo`）与全局默认安全上限；
  - 自治级别与自动调度治理参数（`autonomy_level` / `default_autonomy_level` / `autonomy_override`、`max_auto_verify_retries`、`max_auto_orchestrator_hops`、`auto_settle_stalled_tools`）；
  - 项目确定性验证门禁命令（`verify_command`）、交付策略（`delivery_policy`）、初始化脚本（`init_script`）与外部 IDE/终端命令；
  - Runbook 授权（`runbook` / `runbooks` / `runbook_authorized` / `authorized_by_user`）、审批决定（允许/拒绝/选项提交）与不可逆工作流闸门审批（`workflow_gate`）。
- **编排面（Master MCP `/mcp/{token}`）**：总控只能表达业务意图（如 `native_team: true`、`create_team`、`run_task_verification`、`deliver_task`），**任何携带受保护控制面字段的 MCP 调用必须原子拒绝（拒绝部分写入）**，严禁传 `mode`、提权、修改全局/项目安全策略或代点审批/跳过不可逆闸门。
- **协作面（Worker Team MCP `/mcp/team/{token}/{team_id}/{task_id}`）**：Worker 仅挂载独立受限协作端点（`team_roster`、`team_read`、`team_post`），使用绑定 `(team_id, task_id)` 的 HMAC 凭证，绝对不能暴露任何控制面或总控编排工具。

### 1.5 策略与工具归一化单一真相源与 Fail-Closed 底线（Centralized Policy & Fail-Closed）
- **权限解析 Fail-Closed 铁律**：所有权限模式解析入口（`PermissionMode::parse`、`normalize_mode`、`PermissionPolicy::resolve_dispatch_mode` 及配置读取兜底）在遇到未知、缺失、损坏或非法值时，**必须 Fail-Closed 收紧到 `auto`（`PermissionMode::Auto`）**，**严禁 Fail-Open 默认放宽或提权到 `turbo`（`PermissionMode::Turbo`）**。
- 所有 CLI 引擎（`agy`、`claude`、`codex`）的原始工具调用必须先通过统一的 **`ToolDescriptor` 归一化器**映射到规范名、严格信任分级（`InternalSafe | ReadOnly | WorkspaceWrite | ExternalTool | ShellExec | InteractiveQuestion`）和可读中文标签（未知或缺失元信息的工具同样 Fail-Closed 归为 `ExternalTool`）：
  - `InternalSafe`（仅平台内置 `agent-teams-board`）与 `ReadOnly` 全模式自动放行；
  - `WorkspaceWrite`、`ExternalTool`（第三方外部 MCP）与 `ShellExec` 在 `auto` 模式下若由底层 CLI 升级回调至 Baton 则弹窗审批（其中 `ShellExec` 先经 `guardrails.rs` 危令护栏拦截/强制审批），`turbo` 模式下由 CLI 直接放行；
  - `InteractiveQuestion`（`ask_question` / `AskUserQuestion`）无论任何模式都必须弹窗给用户选择。
- 审批是否自动放行**必须由 `PermissionPolicy` 单一入口判定**，禁止在各个 CLI Runner 或前端时间线里各自写一套 `.contains("team_post")` 字符串特判。

### 1.6 前端单一状态源与 Selector 分层（Single Source of Truth）
- 跨组件共享的领域状态（`projects`、`tasks`、`teams`、`pendingApprovals`、`masterMessages`、`settings`、`health`）统一收口到 `src/store/appStore.ts`（React 19 `useSyncExternalStore` + `shallowEqual`）。
- **独立任务 vs 小队成员**等派生视图必须通过 `appStore` 导出的标准 Selector（如 `selectStandaloneTasks`、`selectActiveTeams`）统一消费，禁止在 `TopBar`、`App`、`WidgetRegistry` 等组件中各自零散写 `tasks.filter(t => !t.teamId)`。
- 面向用户的文案、快捷模板和总控回复**必须使用自然语言**，禁止向终端用户暴露内部 MCP 工具名或 JSON 字段名（如 `create_team`、`native_team: true`）。

### 1.7 CLI 底层协议实机验证原则（Probe First, Never Guess）
- 涉及 `agy`、`claude`、`codex` CLI 参数、JSON-RPC / stream-json 报文格式、MCP 挂载方式或权限/提问协议时，**必须先对本机真实 CLI 二进制做只读探针实测验证**，严禁凭主观推测写协议解析逻辑。
- 单引擎重型多 Agent 编排优先透传官方原生能力（`agy /swarm`、`claude` 原生技能与 Agent Teams、`codex multi_agent_v2`）；Agent Teams 自研编排聚焦跨引擎异构协同与跨仓库联动。

### 1.8 内核与 GUI 壳编译期隔离 + 模块规模控制
- **GUI 可替换性（Cargo Workspace 强隔离）**：全部业务内核位于 `crates/agent-teams-core`（零 `tauri` 依赖，通过 `HostBridge` trait 输出事件与系统通知）；`src-tauri` 仅作薄桌面壳（`TauriHostBridge` + 命令转发），以便未来低成本切换至原生 SwiftUI / GPUI / Iced / Slint 或无头守护进程。
- 保持职责清晰、高内聚低耦合（详见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)）：
  - **禁止继续向 `Orchestrator` 上帝结构体堆砌新的 `impl Orchestrator` 业务逻辑**：所有新增后端服务必须在 `crates/agent-teams-core/src/services/` 下独立成 `struct` 并通过构造函数显式注入所需依赖（如 `Arc<Database>`、`Arc<dyn HostBridge>` 及其他细粒度服务），`orchestrator.rs` 仅作为薄装配与委托门面并持续瘦身。
  - 所有 Worker 统一走双向 `worker/interactive/{mod,agy_acp,claude_stdio,codex_app_server}.rs`，不再保留平行的非交互旧执行器。
  - MCP 路由与工具按安全平面物理分模块（`mcp/{mod,master_tools,team_tools}.rs`）。
  - React 前端遵循严格二分法：后端同步领域状态统一收口到 `src/store/appStore.ts` + `src/hooks/useBackendBridge.ts`，纯界面瞬态留在组件内；单文件超过 ~600 行时按视觉岛屿拆分独立组件，保持 Vite Fast Refresh 兼容。

### 1.9 声明式注册表与单一共享组件（拒绝分支硬编码与双份视图漂移）
- **工具结果与 UI 呈现解耦**：后端 MCP 工具统一返回结构化 `ToolExecResult { text, intent: Query | Mutation, ui_cards, ui_actions, ... }`，由分发层按 `Query / Mutation` 契约统一决定卡片附着与副作用，禁止在各个工具分支里散落硬编码 `orch.record_turn_*`。
- **同类配置/视图只保留一份组件真相源**：弹窗（如 `SettingsModal`）与行内交互卡片（如 `SettingsWidget`）必须复用同一套共享子组件（如 `EngineModelPairSection`，通过 `density` 区分紧凑/完整密度），禁止维护两份手写拷贝导致后续字段漂移。
- **插件式 Widget 注册表**：每种交互卡片独立成文件放在 `src/components/widgets/`，在薄注册表 `WidgetRegistry.tsx` 中声明式注册；新增卡片只需「新建 1 个文件 + 注册 1 行」，不改动已有卡片逻辑。

### 1.10 确定性验证与交付不变量（VerificationReceipt 树哈希绑定不可绕过）
- **`VerificationReceipt` 树哈希绑定不可绕过**：所有合并或交付路径（`deliver_task`、本地合并清理 `MergeAndCleanup`、发布 Ready PR `CreateReadyPr` 及自动交付策略 `LocalMergeAndCleanup` / `CreateReadyPr`）**严禁跳过确定性验证**。
- 交付前必须校验当前工作区持有满足以下全部条件的最新 `VerificationReceipt`：
  1. 所属项目已通过 UI 配置非空 `verify_command`，且与凭证记录的 `command` 一致；
  2. `receipt.passed == true`（退出码为 0 且未超时）；
  3. `receipt.worktree_tree_hash` 与当前磁盘工作区实时计算的 Git 树哈希（包含已跟踪修改与未跟踪新文件）完全一致。
- 一旦代码发生任何后续改动、凭证缺失/失败或 `verify_command` 变更，交付路径必须**拒绝合并/发布并保留 Worktree 现场**（自动交付策略须安全降级为 `KeepWorktreeForReview`），绝不丢失用户改动。
- 上述核心安全与交付底线由自动化契约测试 `crates/agent-teams-core/tests/invariants_test.rs` 持续锁定，任何重构不得削弱或绕过。

### 1.11 平台操作指南同步约定（Baton Guide Sync）
- **文档与实现单一真相同步（硬性约定）**：每次平台新增或变更核心功能、领域概念（如权限档位、自治级别与容错上限、验证门禁、交付策略、工作空间隔离/自动分配、协作小队、长程工作流/Runbook、待办账本、待我处理收件箱与审批/发布闸门）、UI 操作入口或内置 `/` 技能时，**必须同步更新平台操作指南 Skill（`~/.gemini/config/skills/baton-guide/SKILL.md`）**，确保面向用户与总控的指南始终与最新实现保持一致；未同步更新指南的相关功能或 UI 变更不得视为完成。

---

## 2. 产品边界与绝不做清单（Product Boundary & Not-To-Do）

Agent Teams 坚持 **「重内核、极薄界面」的个人多 Agent 总控台（Chief-of-Staff）+ PR-Centric 交付闭环**：一句话派活 → 多引擎并发执行与异构自检 → 扫一眼改动文件范围 → 一键推分支提 PR（去浏览器 PR 页 Review）或本地合入 / 跳外部 IDE 精审。

**明确绝不做（Not-To-Do）**：
- **绝不内置 PTY 终端、代码编辑器或内嵌浏览器**：重度编辑、调试与终端交互一律交还用户本机外部 IDE 与系统终端。
- **绝不做多标签页工作区或左侧文件树**：保持极简单一总控画布，拒绝把产品做成半吊子 IDE 壳。
- **绝不做独立本地 Git / Diff 客户端**：不保留独立项目级 Diff 抽屉、提交历史浏览器或重型双栏 Diff 审阅器；任务抽屉仅提供轻量改动文件清单、按需文件预览与可选原始补丁折叠。
- **绝不做重型 Ticket / 看板系统**：任务与小队状态通过自然语言总控、实时抽屉与极简交互卡片（`tasks` / `projects` / `repos`）呈现。

---

## 3. 安全与数据红线
- 绝不修改 `~/.gemini/config/mcp_config.json`，绝不清空或覆盖 `~/.agent-teams/data.db`。
- 绝不向日志或诊断包输出密钥/Token/敏感凭证；所有 Schema 变更必须走 `crates/agent-teams-core/src/migrations.rs` 的幂等版本迁移（`PRAGMA user_version` + Savepoint）。
- 除非用户明确要求，不要自动 `git push`；推送时注意不要改动全局 `gh` 活跃账号。

---

## 4. 提交前必须通过的验证门禁（Verification Gate）
每次代码变更提交前，必须全部通过且满足静态门禁要求（含 `[workspace.lints]`、`clippy.toml` 与核心不变量契约测试 `crates/agent-teams-core/tests/invariants_test.rs`）：
```bash
pnpm exec tsc --noEmit
pnpm test
node src/i18n/verify.ts
pnpm build
RUSTFLAGS="-D warnings" cargo test --workspace
cargo clippy --workspace
```
