# Agent Teams 架构设计与工程全景（ARCHITECTURE.md）

> 本文档是 **Agent Teams** 的权威系统架构参考，与根目录 [AGENTS.md](../AGENTS.md) 共同约束所有特性迭代与重构。
> 核心理念：**纯 Rust 领域内核与 GUI 壳编译期彻底解耦**，使未来可低成本替换或并存多种前端（当前 Tauri v2 + React 19、未来原生 SwiftUI / GPUI / Iced / Slint 或无头 CLI/守护进程）。

---

## 1. 产品定位与编排路由全景

Agent Teams 的核心价值在于**跨引擎、跨仓库的统一编排与协作总线**，而非重复造单一引擎内部的多 Agent 轮子：

- **单引擎重型深挖** → 透传各家官方原生多 Agent（`agy /swarm`、`claude` 原生 Agent Teams、`codex multi_agent_v2`），完整保留官方上下文压缩、子代理调度与技能生态；在顶栏归属「独立任务」。
- **跨引擎异构协同 / 跨仓库联动** → 由 Agent Teams 自研 **Team 协作总线**承接（独立留言板 + `@mention` 自动唤醒 + 共享/隔离 Worktree + 互唤轮次熔断）；在顶栏归属「小队」，点击任一成员可打开通用 `TaskArtifactDrawer` 查看执行轨迹与 Diff。

```mermaid
flowchart TD
    User["用户自然语言指令 / 快捷命令"] --> Master["总控大管家 (Master Orchestrator)"]
    Master --> Route{"任务形态判断"}

    Route -->|"单仓库单一目标"| Solo["独立任务 (Standalone Task, team_id = NULL)"]
    Route -->|"单引擎复杂并行深挖"| Native["原生多 Agent 透传 (native_team = true, team_id = NULL)"]
    Route -->|"跨引擎分工 / 交叉评审 / 跨仓库"| Team["异构协作小队 (Team + 留言板, team_id != NULL)"]

    Native --> AgySwarm["AGY: /swarm 或 /teamwork"]
    Native --> ClaudeTeam["Claude: Agent Teams + Task 工具"]
    Native --> CodexMulti["Codex: multi_agent_v2"]

    Team --> Bus["协作总线 /mcp/team/{token}/{team_id}/{task_id}"]
    Bus --> M1["成员 A (例如 AGY 编写)"]
    Bus --> M2["成员 B (例如 Claude 评审)"]
    Bus --> M3["成员 C (例如 Codex 验收)"]
```

---

## 2. Cargo Workspace 分层与三平面物理隔离

为保证未来随时可切换原生 GUI，后端采用 **Cargo Workspace 编译期硬隔离**：
- `crates/agent-teams-core`：**零 `tauri` 依赖**，封装全部领域模型、服务层、SQLite、Git Worktree、双平面 MCP Server、三家 CLI 双向协议运行池及 `HostBridge` 宿主抽象。
- `src-tauri`：**纯 Tauri v2 桌面壳**，仅保留 `TauriHostBridge`（实现 `emit_event` 与 `notify`）和 1:1 转发到 `agent_teams_core::Orchestrator` 的薄命令层。

```mermaid
flowchart TB
    subgraph GuiShell["GUI 壳层 (可替换: 当前 src-tauri + React 19, 未来 SwiftUI / GPUI / Slint / CLI)"]
        UI["React 19 单画布工作台"]
        Bridge["hooks/useBackendBridge.ts"]
        Store["store/appStore.ts (唯一领域状态真相源)"]
        TauriShell["src-tauri (TauriHostBridge + Thin Commands)"]
        UI <--> Store
        Bridge --> Store
        TauriShell <-->|"IPC Commands / Events"| Bridge
    end

    subgraph CoreCrate["crates/agent-teams-core (纯 Rust 内核, 零 Tauri 依赖)"]
        HostTrait["HostBridge Trait (emit_event / notify)"]
        Facade["Orchestrator 薄协调门面"]
        subgraph Services["领域服务层 services/*"]
            TaskSvc["TaskService + ReportBatch + Watchdog"]
            TaskCtxSvc["TaskContextService (前序产物物化 + UPSTREAM_HANDOFF)"]
            TeamSvc["TeamService (生命周期 + 安全解散)"]
            MasterSvc["MasterService"]
            GitSvc["GitService"]
            ProjSvc["ProjectService"]
            SettingsSvc["SettingsService"]
        end
        subgraph PolicyLayer["统一权限与工具归一化中心"]
            ToolNorm["ToolDescriptor::normalize"]
            PermPolicy["PermissionPolicy::requires_interactive_approval"]
            Broker["ApprovalBroker (实时挂起/放行/提问)"]
            ToolNorm --> PermPolicy --> Broker
        end
        subgraph McpLayer["mcp/ (模块级物理隔离)"]
            MasterMCP["mcp/master_tools.rs (/mcp/{token})"]
            TeamMCP["mcp/team_tools.rs (/mcp/team/{token}/{team_id}/{task_id})"]
        end
        subgraph WorkerLayer["worker/interactive/ (统一双向协议池)"]
            AgyACP["agy_acp.rs"]
            ClaudeStdio["claude_stdio.rs"]
            CodexApp["codex_app_server.rs"]
        end
        Facade --> Services
        Facade --> HostTrait
        TaskSvc --> WorkerLayer
        WorkerLayer --> ToolNorm
        MasterMCP --> Facade
        TeamMCP --> TeamSvc
    end

    subgraph Infra["本地持久化与执行沙箱"]
        SQLite["SQLite (~/.agent-teams/data.db, PRAGMA user_version)"]
        Worktree["Git Worktree 隔离工作区"]
    end

    TauriShell -->|"implements HostBridge"| HostTrait
    TauriShell --> Facade
    Services --> SQLite
    GitSvc --> Worktree
```

### 三平面权限红线
1. **控制面（User UI Only）**：权限模式（`Auto < Turbo`）、全局上限、审批放行/拒绝、选项回答**仅由用户在 UI 操作**。
2. **编排面（Master MCP `/mcp/{token}`）**：总控只能表达业务意图（`native_team`、`create_team`），**禁止传 `mode`、禁止提权、禁止代点审批**。
3. **协作面（Worker Team MCP `/mcp/team/{token}/{team_id}/{task_id}`）**：物理隔离在 `mcp/team_tools.rs`，仅暴露 `team_roster`、`team_read`、`team_post`，完全不暴露项目管理或派单工具。

### 工具信任分级矩阵（`ToolTrustTier`）

| 信任分级 | 典型工具 | `auto`（受控） | `turbo`（全放行） |
|---|---|---|---|
| `InternalSafe` | 平台内置小队留言板（`team_roster` / `team_read` / `team_post`） | 自动放行 | 自动放行 |
| `ReadOnly` | 本地读文件/搜索（`Read` / `Grep` / `Glob` / `view_file`） | 自动放行 | 自动放行 |
| `WorkspaceWrite` | 工作区内代码编辑（工作区内 CLI 自动放行；越界回调时审批） | 越界回调弹窗审批 | 自动放行 |
| `ExternalTool` | 一切第三方外部 MCP 工具 | 回调弹窗审批 | 自动放行 |
| `ShellExec` | 终端命令（`Bash` / `run_command`；先经 `guardrails.rs` 危令护栏） | 危令拦截 / 升级弹窗审批 | 自动放行 |
| `InteractiveQuestion` | 交互多选提问（`ask_question` / `AskUserQuestion`） | **始终弹窗** | **始终弹窗** |

---

## 3. 核心领域模型与范围边界（ER 图）

`Task` 实体通过 `team_id` 明确划分两个互不污染的作用域，并与顶栏执行面/资源面一一对应：
- `team_id IS NULL` → **独立任务（Standalone Task，含原生 Swarm）**，由顶栏「任务」胶囊与 `selectStandaloneTasks` 管理；
- `team_id IS NOT NULL` → **异构小队成员（Team Member）**，由顶栏「小队」胶囊、`TeamBoardDrawer` 与 `selectActiveTeams` 管理，点选成员复用通用 `TaskArtifactDrawer`；
- `WorkflowRun` → **多阶段长程工作流**，由顶栏渐进显露的独立「工作流」胶囊（`TopBarWorkflowsPopover`）与内联 `WorkflowWidget` 复用单一共享组件 `WorkflowRunCard` 管理，点击步骤直接下钻关联任务或小队，不再寄生在纯资源视图的「项目」胶囊与项目卡片中。

```mermaid
erDiagram
    PROJECT ||--o{ TASK : "owns"
    MASTER_SESSION ||--o{ MASTER_MESSAGE : "contains"
    TEAM ||--o{ TASK : "has_members"
    TEAM ||--o{ TEAM_MESSAGE : "records_board"
    TASK ||--o{ TASK_EVENT : "emits_clean_events"
    TASK ||--o{ AUDIT_LOG : "records_decisions"
    TASK ||--o{ TELEMETRY_RUN : "tracks_usage"

    PROJECT {
        string id PK
        string name
        string root_path
    }

    TEAM {
        string id PK
        string title
        string goal
        string status "active | paused | completed | disbanded"
        int max_handoff_rounds
        int handoff_rounds_used
    }

    TASK {
        string id PK
        string project_id FK
        string team_id FK "NULL = 独立任务, NOT NULL = 小队成员"
        string member_name "小队内唯一别名"
        string status "queued | standby | running | waiting_input | done | error | stopped | archived"
        string provider "agy | claude | codex"
        string mode "auto | turbo"
        int last_read_team_seq
    }

    TEAM_MESSAGE {
        int seq PK
        string team_id FK
        string sender "member_name | user | master | system"
        string mentions_json
        string content "纯净 Markdown"
        string artifact_summary
    }

    TASK_EVENT {
        int id PK
        string task_id FK
        string event_type "user_input | team_handoff | engine_handoff | assistant_delta | tool_call | system"
        string content "纯净业务正文 (严禁落库 Prompt XML)"
        string metadata_json
    }
```

---

## 4. 一等公民状态机与收尾契约

### 4.1 `TaskStatus` 状态机

```mermaid
stateDiagram-v2
    [*] --> queued : 派发任务 (并发池满)
    [*] --> running : 立即启动
    [*] --> standby : 小队休眠待命或等待前置依赖

    queued --> running : 调度器分配槽位
    standby --> running : 收到 @mention 唤醒 / 依赖就绪 / 手动触发

    running --> waiting_input : 触发交互审批 / 多选提问
    waiting_input --> running : 用户放行或提交选项

    running --> done : CLI 正常完成本轮任务
    running --> error : 执行报错或进程异常退出
    running --> stopped : 用户主动停止

    done --> running : 用户追问 / 小队后续 @mention 唤醒
    error --> running : 同引擎或换引擎续跑 (TaskService.resume_task)
    stopped --> running : 用户续跑

    done --> archived : 归档
    error --> archived : 归档
    stopped --> archived : 归档
    archived --> done : 取消归档
```

### 4.2 `TeamStatus` 状态机与安全解散契约

```mermaid
stateDiagram-v2
    [*] --> active : create_team 创建小队

    active --> active : 成员互 @ 唤醒 (handoff_rounds_used <= max_handoff_rounds)
    active --> paused : 达到互唤轮次熔断 / 全部静止但存在 error、stopped 或未唤醒 standby 成员
    active --> completed : 无活跃成员且无未消费 @mention, 全员成功完成 (done / archived)

    paused --> active : 用户或总控在留言板再次 @成员 (重置互唤轮次)
    completed --> active : 用户或总控在留言板再次 @成员 (重置互唤轮次)

    active --> disbanded : disband_team 安全解散
    paused --> disbanded : disband_team 安全解散
    completed --> disbanded : disband_team 安全解散
    disbanded --> [*]
```

**小队自动收敛与合并汇报规则**：
- 每当任意成员进入终态（`done / error / stopped`）时，调用 `TeamService::reconcile_team_lifecycle(team_id)`：
  - 若仍有成员处于 `running / queued / waiting_input`，保持 `active`；
  - 若全部静止且无未消费 `@mention`：仅当全员成功完成（`done / archived`）→ 置为 `completed`；若存在 `error` / `stopped` / 尚未被唤醒交接的 `standby` 成员 → 置为 `paused` 并写明暂停原因；
  - 状态发生收敛时，向总控会话发送 **1 条聚合阶段汇报**（汇总各成员状态与最新留言结论），不再逐成员刷屏。

**安全解散（`disband_team`）Git 契约**：
1. 停止所有仍在运行的成员；
2. 对未报错成员归档（`error` 成员保留以便回查）；
3. 检查每个独立 Worktree：**仅自动清理无未合并改动的干净临时 Worktree**；若存在未合并代码改动，**严格保留 Worktree** 并在留言板系统消息及返回值中明确提示用户先验收/合并。

---

## 5. Events ≠ Prompts 与无缝接力时序

数据库只持久化**纯净领域事件**（`team_handoff`、`engine_handoff`），给模型看的协议标签（`<TEAM_BOARD_UPDATE>`、`<TEAM_COLLABORATION_CONTEXT>`、`<RESUME_HANDOFF_CONTEXT>`、`<UPSTREAM_HANDOFF>`）**仅在发送到 CLI 进程的那一刻动态组装**，前端零 XML 正则剥壳。其中前序任务/小队结论由 `TaskContextService` 原子物化为 `~/.baton/task-outputs/` 下的只读 Markdown 产物，下游冷启动时按总字符预算（注水分配 + 标题大纲/首尾智能摘录）动态拼装 `<UPSTREAM_HANDOFF>` 并自动挂载只读目录权限。

```mermaid
sequenceDiagram
    participant AGY as "AGY Worker (成员 A)"
    participant TeamMCP as "mcp/team_tools"
    participant TeamSvc as "TeamService"
    participant DB as "SQLite"
    participant TaskSvc as "TaskService"
    participant Claude as "Claude Worker (成员 B)"
    participant Policy as "ToolDescriptor + PermissionPolicy"
    participant Host as "HostBridge (Tauri / Native GUI)"

    AGY->>TeamMCP: team_post("@reviewer-claude 请核对改动")
    TeamMCP->>TeamSvc: post_team_message()
    TeamSvc->>DB: 写入纯净 team_messages
    TeamSvc-->>Host: emit teams-updated

    TeamSvc->>TaskSvc: wake_task_for_team_handoff(claude_task, msg)
    TaskSvc->>DB: 写入 task_events (event_type="team_handoff", 纯净内容)
    TaskSvc-->>Host: emit task-event (UI 直接渲染交接卡片)

    Note over TaskSvc,Claude: 动态拼装 <TEAM_BOARD_UPDATE> (不落库)
    TaskSvc->>Claude: 写入 CLI stdin

    Claude->>Policy: 请求调用 mcp__agent-teams-board__team_read
    Policy->>Policy: normalize() -> InternalSafe
    Policy-->>Claude: 自动放行

    Claude->>Policy: 请求调用 外部 MCP 或 Bash
    Policy->>Policy: normalize() -> ExternalTool / ShellExec
    alt 策略要求审批
        Policy-->>Host: emit approval-requested
        Host-->>Policy: 用户允许/拒绝
    end
    Policy-->>Claude: 返回裁决

    Claude-->>TaskSvc: 本轮完成 -> status = done
    TaskSvc->>TeamSvc: reconcile_team_lifecycle() -> completed + 总控合并汇报
    TeamSvc-->>Host: emit teams-updated & master-message
```

### 换引擎续跑（`TaskService::resume_task`）语义
- 留在**同一个 `Task`** 内无缝接力，保持任务历史与 Worktree 连续性；
- DB 写入一条干净的 `engine_handoff` 领域事件（记录 `fromProvider → toProvider` 与用户续跑说明）；
- 仅在发给新 CLI 时由后端动态拼装 `<RESUME_HANDOFF_CONTEXT>`（原始目标 + 上一任摘要/报错 + 当前 Worktree Git Diff 统计），前端不拼接任何 Prompt。

---

## 6. 前端架构：严格二分法状态流

```mermaid
flowchart TB
    BackendEvents["Host 实时事件流 (task / team / master / approval)"] --> Bridge["hooks/useBackendBridge.ts"]
    Bridge --> Store["store/appStore.ts (全部后端同步领域状态)"]

    Store --> Sel["Canonical Selectors"]
    Sel --> S1["selectStandaloneTasks (teamId == null)"]
    Sel --> S2["selectActiveTeams / selectTeamMembers"]
    Sel --> S3["selectPendingApprovals"]
    Sel --> S4["selectMasterRuntime (busy / stream / trace)"]

    subgraph Shell["App.tsx (纯布局壳 + 本地抽屉/弹窗瞬态)"]
        TopBar["TopBar (独立任务胶囊 + 小队胶囊)"]
        subgraph ChatIsland["components/MasterChat/"]
            MsgList["MasterMessageList.tsx"]
            MsgRow["MasterMessageRow.tsx"]
            Composer["MasterComposer.tsx"]
            Utils["masterChatUtils.ts (纯函数)"]
        end
        Drawers["TaskArtifactDrawer / TeamBoardDrawer / SettingsModal"]
    end

    S1 --> TopBar
    S2 --> TopBar
    S2 --> Drawers
    S3 --> Composer
    S4 --> ChatIsland
```

- **后端同步的领域状态**（`projects`、`tasks`、`teams`、`pendingApprovals`、`masterMessages`、`masterBusy/Stream/Trace`、`taskStreams`、`settings`、`health`）全部收口到 `src/store/appStore.ts` + `src/hooks/useBackendBridge.ts`。
- **纯界面瞬态**（当前打开的抽屉/弹窗 ID、输入框草稿、滚动锁定）留在对应组件或 `App.tsx` 壳内，避免全局 Store 污染。

---

## 7. 本机测试构建与线上发版链路（Tauri v2 macOS）

### 7.1 本机测试构建并重启 App（`scripts/local-app.mjs`）
- 入口命令：`pnpm run app:local`（快速跳过门禁：`pnpm run app:local:fast`；计划试跑：`pnpm run app:local:dry-run`）。
- 执行阶段：完整验证门禁（`scripts/lib/workflow-utils.mjs`）→ 本地无签名构建 macOS `.app` → `plutil -lint` 与可执行文件校验 → 通过 AppleScript 优雅退出运行中的 `com.tinystone.baton`（超时降级 `SIGTERM`/`SIGKILL`）→ 暂存拷贝 + 失败自动回滚的原子替换 `/Applications/Baton.app` + `xattr -cr` → `open -a` 重启并确认进程就绪。

### 7.2 线上发版与自动更新链路（`scripts/release-local.mjs`）
默认发布链路采用**本地构建并发布**（`scripts/release-local.mjs` / `pnpm run release:publish`），`.github/workflows/release.yml` 仅保留为 `workflow_dispatch` 手动触发的云端兜底通道（已移除 `push: tags: v*` 自动触发，避免 GitHub Actions macOS runner 资源排队卡死）。

标准线上发版流程：
1. 生成或准备签名密钥对：`pnpm tauri signer generate -w ~/.tauri/agent-teams.key`（公钥配置于 `src-tauri/tauri.conf.json` 的 `plugins.updater.pubkey`）
2. 同步四处版本号：`package.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml`、`crates/agent-teams-core/Cargo.toml`
3. 一键线上发版（门禁 → 推送 `main` → 打并推 Tag → 签名构建与 `latest.json` → 发布 GitHub Release）：
   - 本机架构一键发版：`pnpm run release:publish`
   - 双架构交叉发版（Apple Silicon + Intel）：`pnpm run release:publish:all`
   - 全链路计划试跑（零构建、零 Git/GitHub 副作用）：`pnpm run release:publish:dry-run`
   - 仅本地构建与产物暂存预览（不推送、不上传 GitHub）：`pnpm run release:local:dry-run`
4. 凭据隔离保证：脚本自动解析仓库 owner（如 `sj719045032`）对应的 `gh` 凭据并通过子进程 `GH_TOKEN` + 清除继承 `credential.helper` + 内存态 SSH→HTTPS 映射执行 `git push` 与 `gh release`，**绝不切换全局活跃 `gh` 账号或修改 `~/.gitconfig`**。
