# Agent Teams

**像带一支多引擎 AI 研发团队一样写代码——你只负责拍板，剩下的交给总控大管家。**

> **「重内核、极薄界面」的个人多 Agent 总控台（Chief-of-Staff）+ PR-Centric 交付闭环**
>
> `Tauri v2` · `React 19` · `Rust (axum + rusqlite)` · `SQLite` · 支持 **`agy`** / **`codex`** / **`claude`**

---

## 10 秒看懂：为什么需要 Agent Teams？

同时推进 3 个仓库、开 5 个终端窗口切来切去、手动建 Worktree、盯着每个 CLI 有没有卡死或弹权限确认……多 Agent 并行开发最耗精力的，往往不是写代码，而是**上下文切换与盯盘**。

| 传统多终端并行开发 | 使用 Agent Teams |
|---|---|
| 开一堆 Terminal / IDE 窗口，人肉轮询进度 | **单一总控画布**：一句话派活，后台自动盯盘，只在完工、报错、待审批或超时时弹窗通知 |
| 绑定单一 CLI，遇到瓶颈得手动复制上下文换工具 | **三引擎自由混用（`agy` / `codex` / `claude`）**：按任务指派，卡壳可**中途无损换引擎接力** |
| 写完代码自己审，或手工跨工具贴 Diff 做 Review | **一键组建异构「写 + 审」小队**：实现与审查共享 Worktree，留言板 `@mention` 自动唤醒交接 |
| 同仓库并发改炸主分支，或手工建/删 Worktree | **Git Worktree 零冲突隔离**：并发/脏工作区自动隔离分支，支持 DAG 上下游接力与自动回收 |
| 权限要么全裸奔、要么每步死等；交付还要手敲推分支提 PR | **4 档可控权限 + 实时审批卡片 + 一键推分支提 PR**：扫一眼改动清单，直接去浏览器 Review |

```text
一句话派活 ──▶ 多引擎 Worktree 隔离并行 & 异构自检 ──▶ 抽屉扫一眼改动清单 ──▶ 一键推分支提 PR / 本地合入 / 跳外部 IDE 精审
```

---

## 核心特色

### 1. 三引擎自由混用，各取所长（`agy` / `codex` / `claude`）
- **统一双向交互协议**：内置 `ProviderRegistry` 自动探测本机 `agy`、`codex`、`claude`（支持自定义路径与动态模型/`<model>@<effort>` 推理强度发现）；所有 Worker 均运行在原生双向协议上（`agy acp` / `claude` stream-json stdio / `codex app-server`）。
- **独立选配 + 无缝接力**：总控与子 Agent 独立配置引擎与模型，输入栏内置快捷配置浮窗随时切换；使用 `agy` 总控时启动即预热常驻 ACP 连接实现秒级响应。任务跑偏或遇到瓶颈时，支持**同任务中途一键切换引擎续跑**，自动接力上下文与 Worktree。

### 2. 单引擎原生攻坚 × 跨引擎异构协作小队
Agent Teams 坚持**不重复造轮子**，按任务形态自动走最优编排路径：
- **单引擎复杂深挖 → 透传官方原生多 Agent**：直接启用 `agy /swarm`、`claude` 原生 Agent Teams、`codex multi_agent_v2`，完整保留各家原生能力；任务抽屉自动解锁**「原生 Swarm」子代理视角**，支持查看每个子 Agent 状态并点击下钻轨迹。
- **跨引擎分工 / 交叉评审 / 跨仓库联动 → 自研异构协作小队（Agent Team）**：1~8 人共享隔离留言板（`TeamBoardDrawer`），支持**休眠待命（`standby`）与 `@mention` 自动唤醒**、**同队共享 Worktree**（写-审零搬运）与**互唤轮次熔断**（默认 8 轮，防止死循环）；全员完成后自动收敛并向总控发 1 条聚合汇报，绝不刷屏。

### 3. Git Worktree 零冲突并行 + PR-Centric 交付闭环
- **自动隔离与 DAG 接力**：支持 `auto` / `direct` / `worktree` 策略；`auto` 模式下检测到同仓并发或主工作区有未提交改动，自动在 `~/.agent-teams/worktrees/` 创建隔离工作区与 `agent/<slug>-<short_id>` 分支，并支持 `depends_on` DAG 前置依赖（含环路检测与上游摘要自动交接）。
- **轻量巡检 + 一键提 PR**：任务抽屉聚合「摘要 / 执行时间线 / 原生 Swarm / 改动文件」视图——扫一眼改动文件清单与增删统计，按需点开只读文件预览（支持代码高亮与 Markdown 渲染），确认范围后直接点击 **Create PR**（支持自定义标题与 Draft PR）：自动在 Worktree 内提交并推送特性分支，调用本机 `gh` 创建/复用 GitHub PR（绝不改动全局 `gh` 账号），非 GitHub 或未装 `gh` 时自动生成 GitHub / GitLab / Bitbucket 浏览器 PR 链接；也支持本地安全合并回主分支或一键用外部 IDE / 终端打开。

### 4. 单画布卡片工作台，原生轻快不打扰
- **极简交互界面**：顶部「独立任务雷达 / 协作小队 / 项目」透明胶囊把全局尽收眼底；对话流内置 3 种声明式实时卡片（`tasks` / `projects` / `repos`，其中全局实时卡片在旧消息自动折叠为单行跳转存根，绝不拖慢长对话）与上下文 `<next_actions>` 快捷按钮。
- **贴手桌面细节**：支持 Finder 拖拽文件夹一键接入项目、截图/图片附件透传、宽屏分屏钉住抽屉（`≥ 1180px`）、`⌘M` 一键切换置顶迷你侧停浮窗（`430×780`）、交互式新手指引、中英双语即时切换（`zh-CN` / `en-US`）与原生桌面通知。

### 5. 权限边界清晰，审批始终由你做主
- 统一 4 档权限模型（`plan < accept-edits < auto < turbo`）与 6 级工具信任分级，自动翻译为各 CLI 原生策略。
- **控制权严格归用户 UI**：总控只能表达业务意图（如只读审查），绝不能提权、修改全局上限或代点确认；触发外部工具、命令执行或交互多选提问时，任务暂停并实时弹出审批/选项卡片。

---

## 典型使用场景

在总控输入框直接用自然语言对话，或输入 `/` 选中技能胶囊（Skill Pill）并配合 `@` 引用项目/任务：

### 场景 1：一句话拉起「写 + 审」异构协作小队（`/team`）
> `[/team] @api-server 新增订单异步导出接口并补齐单测，写完后交由异构引擎只读审查`

- 总控自动组建 2 人小队：前排实现成员在隔离 Worktree 开发，后排审查成员（自动优先选用另一家已安装 CLI）设为**只读 + 共享同一 Worktree + 休眠待命**；
- 实现完成后在留言板 `@` 审查者附带改动摘要，审查者自动唤醒并给出审查结论；
- 小队收尾后总控发 1 条聚合汇报，你验收后一键推分支提 PR，解散小队时自动保留有未合并改动的 Worktree 防止丢代码。

### 场景 2：复杂需求交给原生多 Agent 深度攻坚（`/swarm`）
> `[/swarm] @web-app 将鉴权模块迁移至新版 SDK，并行改造路由守卫、请求拦截器与集成测试`

- 自动开启目标引擎的原生多 Agent 编排（`agy /swarm`、`claude` Agent Teams 或 `codex multi_agent_v2`）；
- 打开任务抽屉即可切到**「原生 Swarm」**标签页，一览所有子 Agent 的分工进度，并点击任意子 Agent 下钻查看详细步骤。

### 场景 3：发版前零风险只读排雷 / Code Review（`/audit`）
> `[/audit] @agent-teams 从并发竞态、权限边界和错误恢复三个视角做一次只读体检`

- 强制锁定 `read_only` 红线，**绝不改动任何源码**；
- 支持全面体检、PR/分支 Code Review 与架构方案规划，按 **P0 / P1 / P2** 分级输出带文件路径与行号的可执行建议。

### 场景 4：跨仓库并发 + DAG 上下游自动接力
> `在 @backend-api 给用户信息接口加上 timezone 字段；等它完成后，在 @frontend-web 适配展示并补单测`

- 总控自动建立 `depends_on` DAG 依赖；后端在独立 Worktree 跑完后，系统自动把上游分支、Diff 统计与结论摘要注入前端任务并无缝启动，全程无需守在屏幕前人工转述。

### 场景 5：随时一屏巡检 & 下班一键清理（`/status` & `/clean`）
> `[/status]` —— 直读实时状态快照，1~2 句话总结全局 + 附带实时 `tasks` 交互卡片，待审批/报错项置顶高亮。
>
> `[/clean]` —— 批量归档已完成任务，盘点可安全清理的无未合并改动 Worktree 与已结束小队（存在未合并改动自动保留并提醒验收）。

---

## 内置 `/` 技能与快捷键

所有内置技能统一注册在后端 `SkillRegistry`（聊天记录保持纯净自然语言，执行约束仅在发给总控时动态注入）：

| 技能 | 名称 | 典型用途 |
|---|---|---|
| `/team` | 跨引擎协作小队 | 组建多角色异构团队（默认「开发 + 异构只读审查」闭环，或跨仓库联动） |
| `/swarm` | 原生多 Agent 攻坚 | 透传 `agy /swarm`、`claude` Agent Teams、`codex multi_agent_v2` 深度并行拆解 |
| `/audit` | 只读深度审计 / 评审 | 强制只读红线，多视角安全/并发体检、Code Review 或架构方案设计 |
| `/status` | 全局状态巡检 | 一屏汇总活跃任务、协作小队进度与待审批/验收事项 |
| `/clean` | 归档与清理工作区 | 批量归档已完成任务，安全巡检无改动 Worktree 与已结束小队 |

**常用快捷键**：
- `⌘K` / `Ctrl+K`：聚焦总控输入框
- `⌘M` / `Ctrl+M`：切换置顶迷你侧停模式（`430×780`）
- `Esc`：关闭当前浮层、顶层抽屉或设置弹窗
- 输入 `/` 唤起技能面板，输入 `@` 引用已接入项目或活跃任务

---

## 设计克制：我们坚持「绝不做」什么

为了保持轻快专注的总控体验，Agent Teams 有明确的产品边界（详见 [AGENTS.md](AGENTS.md)）：
- **绝不内置 PTY 终端、代码编辑器或内嵌浏览器**——重度编辑与调试交还你最顺手的外部 IDE 与终端；
- **绝不做多标签页工作区或左侧文件树**——坚持单一总控画布，不做半吊子 IDE 壳；
- **绝不做重型本地 Git / Diff 客户端**——任务抽屉仅保留轻量改动文件清单、按需预览与原始补丁折叠，审阅回归 PR 页面或外部 IDE；
- **绝不做重型 Ticket / 看板系统**——用自然语言对话、实时浮层与极简卡片管理一切。

---

## 权限模型与安全隔离

### 统一工具信任分级矩阵
所有 CLI 引擎的工具调用先经 `ToolDescriptor` 归一化，再由 `PermissionPolicy` 单一入口裁决：

| 信任分级 | 典型工具 | `plan` | `accept-edits` | `auto` | `turbo` |
|---|---|---|---|---|---|
| `InternalSafe` | 仅平台内置小队留言板（`agent-teams-board`） | 自动放行 | 自动放行 | 自动放行 | 自动放行 |
| `ReadOnly` | 本地读文件/搜索（`Read` / `Grep` / `Glob` / `view_file`） | 自动放行 | 自动放行 | 自动放行 | 自动放行 |
| `WorkspaceWrite` | 工作区内代码编辑（`Edit` / `Write` / `replace_file_content`） | 拦截/审批 | 自动放行 | 自动放行 | 自动放行 |
| `ExternalTool` | 一切第三方外部 MCP 工具 | 弹窗审批 | 弹窗审批 | 自动放行 | 自动放行 |
| `ShellExec` | 终端命令（`Bash` / `run_command`） | 弹窗审批 | 弹窗审批 | 自动放行（受护栏约束） | 自动放行 |
| `InteractiveQuestion` | 交互多选提问（`ask_question` / `AskUserQuestion`） | **始终弹窗** | **始终弹窗** | **始终弹窗** | **始终弹窗** |

### 三平面物理隔离与本地数据安全
Rust 后端启动时在 `127.0.0.1:<随机端口>` 拉起内嵌 `axum` Streamable HTTP MCP 服务，并配备 **Loopback `Host` / `Origin` 防护中间件**防御 DNS Rebinding 与 CSRF：
1. **控制面（User UI Only）**：权限模式、全局并发上限、外部 IDE 命令（`ide_command`）及审批/提问裁决仅由用户在 UI 操作。
2. **编排面（`/mcp/{token}`）**：使用独立随机密钥鉴权，向总控暴露 **28** 个结构化编排工具（项目/仓库、任务/DAG、协作小队、Worktree 合并与清理、非权限偏好、模型/遥测/诊断、IDE/终端联动）；统一走 `ToolExecResult`（`Query / Mutation`）决定卡片附着。
3. **协作面（`/mcp/team/{token}/{team_id}/{task_id}`）**：物理隔离在独立模块，仅挂载给小队 Worker，只暴露 `team_roster`、`team_read`、`team_post` **3** 个受限工具；采用按 `(team_signing_secret, team_id, task_id)` 派生的 **per-worker HMAC-SHA256 令牌**与常量时间校验。
4. **零污染本地环境**：数据持久化于 `~/.agent-teams/data.db`（可通过 `AGENT_TEAMS_HOME` 自定义），总控隔离在 `~/.agent-teams/master-workspace/`，绝不篡改各 CLI 全局配置；支持按项目/引擎/模型统计遥测及一键导出自动脱敏诊断包（Markdown + JSON）。

---

## 架构速览与目录结构

后端通过 **Cargo Workspace 编译期隔离**纯 Rust 领域内核（`crates/agent-teams-core`，零 `tauri` 依赖，通过 `HostBridge` trait 解耦）与薄桌面壳（`src-tauri`），便于未来扩展原生 GUI 或无头守护进程；前端通过 `src/store/appStore.ts`（React 19 `useSyncExternalStore`）统一承接实时状态。并发调度默认全局 `4`（范围 `1~16`）、单项目 `2`，后台静默看门狗默认 `8` 分钟（Swarm 等待态放宽 3 倍）并支持重启后中断任务自动巡检收敛。完整状态机与时序图详见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。

```text
agent-teams/
├── Cargo.toml                           # Rust Workspace 根配置
├── package.json                         # React 19 / Vite 6 / Vitest / Tauri CLI
├── docs/ARCHITECTURE.md                 # 系统架构、状态机与时序图全景
├── AGENTS.md                            # 最高架构原则与工程红线
├── crates/agent-teams-core/             # 纯 Rust 领域内核（零 tauri 依赖）
│   └── src/
│       ├── orchestrator.rs / host.rs    # 薄协调门面 & HostBridge 宿主抽象
│       ├── db.rs / migrations.rs        # SQLite 持久化与幂等 PRAGMA user_version 迁移
│       ├── master.rs                    # 总控会话与 AGY ACP 预热
│       ├── dag.rs / scheduler.rs        # DAG 依赖检测 & 优先级并发调度池
│       ├── git.rs / recovery.rs         # Worktree 管理、安全推分支提 PR & 孤儿 GC
│       ├── guardrails.rs / diagnostics.rs # 命令安全护栏 & 脱敏诊断包导出
│       ├── mcp/                         # 内嵌 axum MCP（mod / master_tools / team_tools / result）
│       ├── skills/                      # 内置 `/` 技能注册表（mod / builtin）
│       ├── services/                    # 领域服务（task / team / git / project / settings /
│       │                                # native_swarm / file_preview / report_batch / watchdog / diagnostics）
│       └── worker/                      # 多 CLI 适配、PermissionPolicy & 双向交互池（interactive/*）
├── src-tauri/                           # 薄 Tauri v2 桌面壳（TauriHostBridge + 命令转发）
└── src/                                 # React 19 单画布工作台
    ├── App.tsx / store/appStore.ts / hooks/useBackendBridge.ts
    ├── providers/ / i18n/               # 引擎模型分组 & 中英双语（zh-CN / en-US）
    └── components/                      # TopBar、MasterChat/Composer、TaskArtifactDrawer、
        └── widgets/                     # TaskChangesPanel、CreatePrPopover、NativeSwarmPanel、
                                         # TeamBoardDrawer、FilePreviewDrawer、SettingsModal & 3 插件卡片
```

---

## 快速开始

### 环境要求
- **Node.js 22+** 与 **pnpm**
- **Rust stable** 工具链与 Tauri v2 系统依赖（macOS 需安装 Xcode Command Line Tools）
- 本机至少安装并登录一个受支持的 CLI：`agy`、`claude` 或 `codex`
- （可选）安装并登录 GitHub CLI（`gh`），用于一键自动创建 GitHub PR（未安装时自动降级生成浏览器 PR 链接）

### 本地开发与打包
```bash
# 安装前端依赖
pnpm install

# 启动桌面端开发模式（Vite 热更新 + Rust 后端）
pnpm tauri dev

# 打包 macOS 原生 .app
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
